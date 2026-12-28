//! Draft issues as the core keeps them: made by Claude through `draft.create`, edited, discarded
//! and posted, each change broadcast as `draft.changed`.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feresa_core::store::items::{self, Row};
use feresa_core::store::projects::{self, NewProject};
use feresa_core::store::sessions::{self, Place};
use feresa_core::store::threads;
use feresa_core::{Core, CoreConfig, RunningCore, Stop, base_router, drafts, start};
use feresa_protocol::*;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

const TIMEOUT: Duration = Duration::from_secs(60);

async fn start_in(dir: &Path) -> RunningCore {
    start(CoreConfig::new(dir.to_path_buf(), true), base_router())
        .await
        .unwrap()
}

/// A project with a GitHub remote, a session in it and a Claude chat in that.
async fn seed(core: &Core, name: &str) -> (ProjectId, ThreadId) {
    let name = name.to_owned();
    core.store
        .call(move |db| {
            let path = format!(r"C:\nowhere\{name}");
            let project = projects::insert(
                db,
                NewProject {
                    name: name.clone(),
                    path_key: path.to_lowercase(),
                    path,
                    is_git: true,
                    github: Some(GithubRepo {
                        owner: "owner".into(),
                        repo: name,
                    }),
                },
            )?
            .unwrap();
            let session =
                sessions::create(db, &project.id, None, Place::Folder { branch: None })?.unwrap();
            let thread = threads::create(db, &session.id, AgentKind::Claude)?
                .unwrap()
                .thread;
            Ok((project.id, thread.id))
        })
        .await
        .unwrap()
}

fn new_draft(thread_id: &ThreadId, title: &str) -> DraftCreateParams {
    DraftCreateParams {
        thread_id: thread_id.clone(),
        title: title.into(),
        body: format!("Body of {title}."),
        labels: vec!["bug".into(), "priority: high".into()],
        assignees: vec!["octocat".into()],
    }
}

fn no_edit(draft_id: &str) -> DraftUpdateParams {
    DraftUpdateParams {
        draft_id: draft_id.into(),
        title: None,
        body: None,
        labels: None,
        assignees: None,
    }
}

fn link(number: u32, title: &str) -> GithubLink {
    GithubLink {
        kind: GithubKind::Issue,
        number,
        title: title.into(),
        url: format!("https://github.com/owner/app/issues/{number}"),
        state: None,
        head: None,
    }
}

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Client {
    ws: Ws,
    next_id: u64,
    events: VecDeque<(String, Value)>,
}

impl Client {
    async fn connect(running: &RunningCore) -> Client {
        let mut request = format!("ws://127.0.0.1:{}/", running.port)
            .into_client_request()
            .unwrap();
        let protocols = format!("feresa.v1, feresa.token.{}", running.token);
        request.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_str(&protocols).unwrap(),
        );
        let (ws, _) = connect_async(request).await.unwrap();
        let mut client = Client {
            ws,
            next_id: 1,
            events: VecDeque::new(),
        };
        client
            .call::<Hello>(HelloParams {
                protocol_version: PROTOCOL_VERSION,
                client: "draft tests".into(),
            })
            .await
            .unwrap();
        client
    }

    async fn call<M: Method>(&mut self, params: M::Params) -> Result<M::Result, RpcError> {
        let id = self.next_id;
        self.next_id += 1;
        let frame = ClientFrame::Request {
            id,
            once: None,
            method: M::NAME.into(),
            params: serde_json::to_value(params).unwrap(),
        };
        self.ws
            .send(Message::text(serde_json::to_string(&frame).unwrap()))
            .await
            .unwrap();
        loop {
            match self.read_frame().await {
                ServerFrame::Result { id: got, result } if got == id => {
                    return Ok(serde_json::from_value(result).unwrap());
                }
                ServerFrame::Error { id: got, error } if got == id => return Err(error),
                ServerFrame::Event { event, data } => self.events.push_back((event, data)),
                other => panic!("unexpected frame {other:?}"),
            }
        }
    }

    async fn read_frame(&mut self) -> ServerFrame {
        loop {
            let message = tokio::time::timeout(TIMEOUT, self.ws.next())
                .await
                .expect("timed out waiting for a frame")
                .expect("the connection closed")
                .unwrap();
            if let Message::Text(text) = message {
                return serde_json::from_str(&text).unwrap();
            }
        }
    }

    /// The next `draft.changed`, skipping other events.
    async fn draft_changed(&mut self) -> IssueDraft {
        loop {
            let (event, data) = match self.events.pop_front() {
                Some(event) => event,
                None => match self.read_frame().await {
                    ServerFrame::Event { event, data } => (event, data),
                    other => panic!("unexpected frame {other:?}"),
                },
            };
            if event == OnDraftChanged::NAME {
                return serde_json::from_value(data).unwrap();
            }
        }
    }
}

/// What a fake `create_issue` was asked to post.
#[derive(Debug, Clone, PartialEq)]
struct Asked {
    project: ProjectId,
    title: String,
    body: String,
    labels: Vec<String>,
    assignees: Vec<String>,
}

fn asked(project: &Project, draft: &IssueDraft) -> Asked {
    Asked {
        project: project.id.clone(),
        title: draft.title.clone(),
        body: draft.body.clone(),
        labels: draft.labels.clone(),
        assignees: draft.assignees.clone(),
    }
}

#[tokio::test]
async fn drafts_survive_a_reopen() {
    let dir = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path()).await;
    let (_, thread) = seed(&running.core, "app").await;
    let mut client = Client::connect(&running).await;
    let made = client
        .call::<DraftCreate>(new_draft(&thread, "[BUG] Crash on save"))
        .await
        .unwrap();
    running.stop(Stop::Quit).await;

    let running = start_in(dir.path()).await;
    let mut client2 = Client::connect(&running).await;
    let got = client2
        .call::<DraftGet>(DraftIdParams {
            draft_id: made.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(got, made);
    drop(client);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn update_changes_only_given_fields() {
    let dir = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path()).await;
    let (_, thread) = seed(&running.core, "app").await;
    let mut client = Client::connect(&running).await;
    let made = client
        .call::<DraftCreate>(new_draft(&thread, "[BUG] Crash on save"))
        .await
        .unwrap();
    assert_eq!(client.draft_changed().await, made);

    let retitled = client
        .call::<DraftUpdate>(DraftUpdateParams {
            title: Some("[DESIGN] Crash on save".into()),
            ..no_edit(&made.id)
        })
        .await
        .unwrap();
    assert_eq!(retitled.labels, ["design", "priority: high"]);
    assert_eq!(client.draft_changed().await, retitled);

    let changed = client
        .call::<DraftUpdate>(DraftUpdateParams {
            title: Some("  Crash when saving  ".into()),
            ..no_edit(&made.id)
        })
        .await
        .unwrap();
    assert_eq!(changed.title, "Crash when saving");
    assert_eq!(
        (&changed.body, &changed.labels, &changed.assignees),
        (&made.body, &retitled.labels, &made.assignees)
    );
    assert_eq!(client.draft_changed().await, changed);

    let changed = client
        .call::<DraftUpdate>(DraftUpdateParams {
            labels: Some(vec![]),
            body: Some("New body.".into()),
            ..no_edit(&made.id)
        })
        .await
        .unwrap();
    assert_eq!(changed.title, "Crash when saving");
    assert_eq!(changed.body, "New body.");
    assert!(changed.labels.is_empty());
    assert_eq!(changed.assignees, made.assignees);
    assert_eq!(changed.state, DraftState::Draft);

    let empty = client
        .call::<DraftUpdate>(DraftUpdateParams {
            title: Some("   ".into()),
            ..no_edit(&made.id)
        })
        .await
        .unwrap_err();
    assert_eq!(empty.code, ErrorCode::BadRequest);
    let gone = client
        .call::<DraftUpdate>(DraftUpdateParams {
            title: Some("Hello".into()),
            ..no_edit("d-nosuch")
        })
        .await
        .unwrap_err();
    assert_eq!(gone.code, ErrorCode::NotFound);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn post_issue_posts_the_edited_version() {
    let dir = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path()).await;
    let (project, thread) = seed(&running.core, "app").await;
    let mut client = Client::connect(&running).await;
    let made = client
        .call::<DraftCreate>(new_draft(&thread, "[BUG] Crash on save"))
        .await
        .unwrap();
    client
        .call::<DraftUpdate>(DraftUpdateParams {
            title: Some("Crash when saving".into()),
            body: Some("Edited by the owner.".into()),
            ..no_edit(&made.id)
        })
        .await
        .unwrap();
    client.draft_changed().await;
    client.draft_changed().await;

    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = calls.clone();
    let posted = drafts::post(
        &running.core,
        made.id.clone(),
        |project, draft| async move {
            recorded.lock().unwrap().push(asked(&project, &draft));
            Ok(link(61, &draft.title))
        },
    )
    .await
    .unwrap();

    assert_eq!(
        *calls.lock().unwrap(),
        [Asked {
            project,
            title: "Crash when saving".into(),
            body: "Edited by the owner.".into(),
            labels: vec!["bug".into(), "priority: high".into()],
            assignees: vec!["octocat".into()],
        }]
    );
    assert_eq!(posted.state, DraftState::Posted);
    assert_eq!(posted.posted, Some(link(61, "Crash when saving")));
    assert_eq!(client.draft_changed().await, posted);
    let got = client
        .call::<DraftGet>(DraftIdParams {
            draft_id: made.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(got, posted);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn post_twice_is_conflict() {
    let dir = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path()).await;
    let (_, thread) = seed(&running.core, "app").await;
    let made = drafts::create(&running.core, new_draft(&thread, "Once"))
        .await
        .unwrap();
    let calls = Arc::new(Mutex::new(0));
    let post = || {
        let calls = calls.clone();
        move |_: Project, draft: IssueDraft| async move {
            *calls.lock().unwrap() += 1;
            Ok(link(7, &draft.title))
        }
    };
    drafts::post(&running.core, made.id.clone(), post())
        .await
        .unwrap();
    let again = drafts::post(&running.core, made.id.clone(), post())
        .await
        .unwrap_err();
    assert_eq!(again.code, ErrorCode::Conflict);
    assert_eq!(*calls.lock().unwrap(), 1);

    // An edit after posting would leave the card showing what GitHub does not have.
    let edit = drafts::update(
        &running.core,
        DraftUpdateParams {
            title: Some("Later".into()),
            ..no_edit(&made.id)
        },
    )
    .await
    .unwrap_err();
    assert_eq!(edit.code, ErrorCode::Conflict);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn discard_then_post_is_conflict() {
    let dir = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path()).await;
    let (_, thread) = seed(&running.core, "app").await;
    let mut client = Client::connect(&running).await;
    let made = client
        .call::<DraftCreate>(new_draft(&thread, "[BUG] Not wanted"))
        .await
        .unwrap();
    client.draft_changed().await;
    let discarded = client
        .call::<DraftDiscard>(DraftIdParams {
            draft_id: made.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(discarded.state, DraftState::Discarded);
    assert_eq!(client.draft_changed().await, discarded);

    let called = Arc::new(Mutex::new(false));
    let flag = called.clone();
    let post = drafts::post(&running.core, made.id.clone(), |_, draft| async move {
        *flag.lock().unwrap() = true;
        Ok(link(8, &draft.title))
    })
    .await
    .unwrap_err();
    assert_eq!(post.code, ErrorCode::Conflict);
    assert!(!*called.lock().unwrap());
    let again = client
        .call::<DraftDiscard>(DraftIdParams {
            draft_id: made.id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(again.code, ErrorCode::Conflict);
    let posted_over_the_socket = client
        .call::<DraftPost>(DraftIdParams {
            draft_id: made.id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(posted_over_the_socket.code, ErrorCode::Conflict);
    running.stop(Stop::Quit).await;
}

/// While GitHub is still answering, nothing else may change the draft, so what is posted is
/// what the card shows and nothing is posted twice.
#[tokio::test]
async fn a_draft_being_posted_cannot_change() {
    let dir = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path()).await;
    let (_, thread) = seed(&running.core, "app").await;
    let made = drafts::create(&running.core, new_draft(&thread, "Slow"))
        .await
        .unwrap();
    let (asked_tx, asked_rx) = oneshot::channel();
    let (answer_tx, answer_rx) = oneshot::channel::<()>();
    let core = running.core.clone();
    let id = made.id.clone();
    let first = tokio::spawn(async move {
        drafts::post(&core, id, |_, draft| async move {
            asked_tx.send(()).unwrap();
            answer_rx.await.unwrap();
            Ok(link(9, &draft.title))
        })
        .await
    });
    asked_rx.await.unwrap();

    let posted_twice = Arc::new(Mutex::new(false));
    let flag = posted_twice.clone();
    let second = drafts::post(&running.core, made.id.clone(), |_, draft| async move {
        *flag.lock().unwrap() = true;
        Ok(link(9, &draft.title))
    })
    .await
    .unwrap_err();
    assert_eq!(second.code, ErrorCode::Conflict);
    assert!(!*posted_twice.lock().unwrap());
    let discard = drafts::discard(&running.core, made.id.clone())
        .await
        .unwrap_err();
    assert_eq!(discard.code, ErrorCode::Conflict);
    let edit = drafts::update(
        &running.core,
        DraftUpdateParams {
            body: Some("Too late".into()),
            ..no_edit(&made.id)
        },
    )
    .await
    .unwrap_err();
    assert_eq!(edit.code, ErrorCode::Conflict);

    answer_tx.send(()).unwrap();
    let posted = first.await.unwrap().unwrap();
    assert_eq!(posted.state, DraftState::Posted);
    assert_eq!(posted.body, made.body);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_failed_post_leaves_the_draft() {
    let dir = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path()).await;
    let (_, thread) = seed(&running.core, "app").await;
    let made = drafts::create(&running.core, new_draft(&thread, "Try again"))
        .await
        .unwrap();
    let failed = drafts::post(&running.core, made.id.clone(), |_, _| async {
        Err(RpcError {
            code: ErrorCode::GithubUnavailable,
            message: "gh is signed out.".into(),
        })
    })
    .await
    .unwrap_err();
    assert_eq!(failed.code, ErrorCode::GithubUnavailable);
    assert_eq!(failed.message, "gh is signed out.");
    let kept = drafts::get(&running.core, made.id.clone()).await.unwrap();
    assert_eq!(kept, made);

    let posted = drafts::post(&running.core, made.id.clone(), |_, draft| async move {
        Ok(link(10, &draft.title))
    })
    .await
    .unwrap();
    assert_eq!(posted.state, DraftState::Posted);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn list_has_open_drafts_oldest_first() {
    let dir = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path()).await;
    let (project, thread) = seed(&running.core, "app").await;
    let (_, elsewhere) = seed(&running.core, "other").await;
    let core = &running.core;
    let mut made = Vec::new();
    for title in ["First", "Second", "Third", "Fourth"] {
        made.push(
            drafts::create(core, new_draft(&thread, title))
                .await
                .unwrap(),
        );
    }
    drafts::create(core, new_draft(&elsewhere, "Other project"))
        .await
        .unwrap();
    drafts::discard(core, made[1].id.clone()).await.unwrap();
    drafts::post(core, made[2].id.clone(), |_, draft| async move {
        Ok(link(3, &draft.title))
    })
    .await
    .unwrap();

    let mut client = Client::connect(&running).await;
    let listed = client
        .call::<DraftList>(GithubProjectParams {
            project_id: project,
        })
        .await
        .unwrap();
    let titles: Vec<&str> = listed.iter().map(|draft| draft.title.as_str()).collect();
    assert_eq!(titles, ["First", "Fourth"]);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn draft_belongs_to_the_threads_project() {
    let dir = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path()).await;
    seed(&running.core, "app").await;
    let (project, thread) = seed(&running.core, "other").await;
    let mut client = Client::connect(&running).await;
    let made = client
        .call::<DraftCreate>(new_draft(&thread, "[BUG] Where am I"))
        .await
        .unwrap();
    assert_eq!(made.project_id, project);
    assert_eq!(made.thread_id, Some(thread.clone()));
    assert_eq!(made.state, DraftState::Draft);
    assert_eq!(made.posted, None);
    let id = made.id.strip_prefix("d-").unwrap();
    assert!(
        id.len() == 6
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b)),
        "{}",
        made.id
    );

    let unknown = client
        .call::<DraftCreate>(new_draft(&ThreadId("no-such-chat".into()), "[BUG] Lost"))
        .await
        .unwrap_err();
    assert_eq!(unknown.code, ErrorCode::NotFound);
    let untitled = client
        .call::<DraftCreate>(new_draft(&thread, " "))
        .await
        .unwrap_err();
    assert_eq!(untitled.code, ErrorCode::BadRequest);
    running.stop(Stop::Quit).await;
}

/// Saves these as the whole of a chat that is not open.
async fn save_items(core: &Core, thread: &ThreadId, items: Vec<Item>) {
    let thread = thread.clone();
    core.store
        .call(move |db| {
            let rows: Vec<Row> = (0..)
                .zip(&items)
                .map(|(pos, item)| Row {
                    item_id: item.id.0.clone(),
                    pos,
                    json: serde_json::to_string(item).unwrap(),
                })
                .collect();
            let meta = serde_json::to_string(&ThreadMeta::default())?;
            items::save(db, &thread, 1, &meta, &rows, &[], None)
        })
        .await
        .unwrap();
}

fn item(id: &str, body: ItemBody) -> Item {
    Item {
        id: ItemId(id.into()),
        turn_id: None,
        parent_id: None,
        at_ms: 1,
        body,
    }
}

fn card(id: &str, draft_id: Option<&str>) -> Item {
    item(
        id,
        ItemBody::IssueDraft {
            draft_id: draft_id.map(Into::into),
            title: id.into(),
            status: StepStatus::Done,
        },
    )
}

#[tokio::test]
async fn a_chats_cards_are_those_not_decided_on() {
    let dir = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path()).await;
    let core = &running.core;
    let (_, thread) = seed(core, "app").await;
    let mut made = Vec::new();
    for title in ["Open", "Discarded", "Posted", "Open too", "Rewound"] {
        made.push(
            drafts::create(core, new_draft(&thread, title))
                .await
                .unwrap()
                .id,
        );
    }
    let said = ItemBody::AssistantText {
        text: "Drafted them.".into(),
        streaming: false,
    };
    // The last draft's card is not in the chat any more.
    let items = vec![
        card("open", Some(&made[0])),
        card("discarded", Some(&made[1])),
        card("posted", Some(&made[2])),
        item("said", said),
        card("open-too", Some(&made[3])),
        card("failed", None),
        card("unknown", Some("d-aaaaaa")),
    ];
    save_items(core, &thread, items).await;

    let mut client = Client::connect(&running).await;
    let asked = || ThreadCardsParams {
        thread_id: thread.clone(),
    };
    let ids = |cards: Vec<Item>| -> Vec<String> { cards.into_iter().map(|it| it.id.0).collect() };
    let before = client.call::<ThreadCards>(asked()).await.unwrap();
    assert_eq!(ids(before), ["open", "discarded", "posted", "open-too"]);

    drafts::discard(core, made[1].clone()).await.unwrap();
    drafts::post(core, made[2].clone(), |_, draft| async move {
        Ok(link(3, &draft.title))
    })
    .await
    .unwrap();
    let after = client.call::<ThreadCards>(asked()).await.unwrap();
    assert_eq!(ids(after), ["open", "open-too"]);
    running.stop(Stop::Quit).await;
}
