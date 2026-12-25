//! The sidebar's own order of projects and sessions, kept by the core.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::Duration;

use feresa_core::store::Store;
use feresa_core::store::migrations::MIGRATIONS;
use feresa_core::store::threads::{self, ThreadChange};
use feresa_core::{CoreConfig, RunningCore, StartError, Stop, base_router, start};
use feresa_protocol::*;
use futures_util::{SinkExt, StreamExt};
use rusqlite::Connection;
use serde_json::Value;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

const TIMEOUT: Duration = Duration::from_secs(60);

async fn start_in(dir: &Path) -> RunningCore {
    match start(CoreConfig::new(dir.to_path_buf(), true), base_router()).await {
        Ok(running) => running,
        Err(StartError::AlreadyRunning) => panic!("a core is already running in {}", dir.display()),
        Err(StartError::Other(err)) => panic!("the core failed to start: {err:#}"),
    }
}

struct Client {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
    events: VecDeque<(String, Value)>,
}

impl Client {
    async fn connect(running: &RunningCore) -> Client {
        let mut request = format!("ws://127.0.0.1:{}/", running.port)
            .into_client_request()
            .unwrap();
        request.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_str(&format!("feresa.v1, feresa.token.{}", running.token)).unwrap(),
        );
        let (ws, _) = tokio::time::timeout(TIMEOUT, connect_async(request))
            .await
            .expect("the handshake timed out")
            .unwrap();
        let mut client = Client {
            ws,
            next_id: 1,
            events: VecDeque::new(),
        };
        client
            .call::<Hello>(HelloParams {
                protocol_version: PROTOCOL_VERSION,
                client: "order tests".into(),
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
                .expect("reading a frame failed");
            if let Message::Text(text) = message {
                return serde_json::from_str(&text).unwrap();
            }
        }
    }

    /// Every event of kind `E` that arrived with the replies so far, in order; drops the others.
    fn take<E: EventKind>(&mut self) -> Vec<E::Data> {
        self.events
            .drain(..)
            .filter(|(name, _)| name == E::NAME)
            .map(|(_, data)| serde_json::from_value(data).unwrap())
            .collect()
    }

    async fn add_project(&mut self, parent: &Path, name: &str) -> Project {
        let folder = parent.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        self.call::<ProjectAdd>(ProjectAddParams {
            path: folder.to_str().unwrap().into(),
        })
        .await
        .unwrap()
    }

    async fn new_session(&mut self, project: &Project, title: &str) -> Session {
        self.call::<SessionCreate>(SessionCreateParams {
            project_id: project.id.clone(),
            title: Some(title.into()),
            worktree: false,
            from: None,
            more_issues: Vec::new(),
        })
        .await
        .unwrap()
    }

    async fn session_titles(&mut self, project: Option<&Project>) -> Vec<String> {
        self.call::<SessionList>(SessionListParams {
            project_id: project.map(|p| p.id.clone()),
        })
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.title)
        .collect()
    }

    async fn project_names(&mut self) -> Vec<String> {
        self.call::<ProjectList>(ProjectListParams {})
            .await
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect()
    }
}

fn ids(sessions: &[&Session]) -> Vec<SessionId> {
    sessions.iter().map(|s| s.id.clone()).collect()
}

#[tokio::test]
async fn new_sessions_and_projects_come_first() {
    let dir = feresa_testing::tempdir().unwrap();
    let folders = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path()).await;
    let mut client = Client::connect(&running).await;

    let older = client.add_project(folders.path(), "older").await;
    let newer = client.add_project(folders.path(), "newer").await;
    assert!(newer.position < older.position);
    assert_eq!(client.project_names().await, ["newer", "older"]);

    let first = client.new_session(&older, "first").await;
    let second = client.new_session(&older, "second").await;
    assert!(second.position < first.position);
    assert_eq!(
        client.session_titles(Some(&older)).await,
        ["second", "first"]
    );
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn the_order_set_by_dragging_survives_a_restart() {
    let dir = feresa_testing::tempdir().unwrap();
    let folders = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path()).await;
    let mut window = Client::connect(&running).await;
    let mut other = Client::connect(&running).await;

    let app = window.add_project(folders.path(), "app").await;
    let tools = window.add_project(folders.path(), "tools").await;
    let a = window.new_session(&app, "a").await;
    let b = window.new_session(&app, "b").await;
    let c = window.new_session(&app, "c").await;
    window.new_session(&tools, "elsewhere").await;
    assert_eq!(window.session_titles(Some(&app)).await, ["c", "b", "a"]);
    other.project_names().await;
    other.take::<OnSessionChanged>();

    window
        .call::<SessionReorder>(SessionReorderParams {
            session_ids: ids(&[&a, &c, &b]),
        })
        .await
        .unwrap();
    assert_eq!(window.session_titles(Some(&app)).await, ["a", "c", "b"]);
    // Every window hears of each session that moved, with its new place.
    other.project_names().await;
    let moved = other.take::<OnSessionChanged>();
    let listed = window
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    assert!(!moved.is_empty());
    for session in &moved {
        assert_eq!(Some(session), listed.iter().find(|s| s.id == session.id));
    }
    // The rest keep their places around the ones that moved.
    assert_eq!(
        listed.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(),
        ["elsewhere", "a", "c", "b"]
    );

    window
        .call::<ProjectReorder>(ProjectReorderParams {
            project_ids: vec![app.id.clone(), tools.id.clone()],
        })
        .await
        .unwrap();
    other.project_names().await;
    let mut projects: Vec<(String, i64)> = other
        .take::<OnProjectChanged>()
        .into_iter()
        .map(|p| (p.name, p.position))
        .collect();
    projects.sort();
    // The two swap the positions they held.
    assert_eq!(
        projects,
        [
            ("app".to_owned(), tools.position),
            ("tools".to_owned(), app.position)
        ]
    );
    running.stop(Stop::Quit).await;

    let running = start_in(dir.path()).await;
    let mut window = Client::connect(&running).await;
    assert_eq!(window.project_names().await, ["app", "tools"]);
    assert_eq!(window.session_titles(Some(&app)).await, ["a", "c", "b"]);
    assert_eq!(window.session_titles(Some(&tools)).await, ["elsewhere"]);

    // A session made after the reorder still comes first.
    window.new_session(&app, "d").await;
    assert_eq!(
        window.session_titles(Some(&app)).await,
        ["d", "a", "c", "b"]
    );
    running.stop(Stop::Quit).await;
}

/// A drag hands the moved sessions the positions they already hold, so the rest keep theirs and
/// only the sessions that moved are sent.
#[tokio::test]
async fn a_reorder_touches_only_the_sessions_that_moved() {
    let dir = feresa_testing::tempdir().unwrap();
    let folders = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path()).await;
    let mut window = Client::connect(&running).await;
    let mut other = Client::connect(&running).await;

    let app = window.add_project(folders.path(), "app").await;
    let a = window.new_session(&app, "a").await;
    let b = window.new_session(&app, "b").await;
    let c = window.new_session(&app, "c").await;
    let d = window.new_session(&app, "d").await;
    other.project_names().await;
    other.take::<OnSessionChanged>();

    window
        .call::<SessionReorder>(SessionReorderParams {
            session_ids: ids(&[&b, &c]),
        })
        .await
        .unwrap();
    assert_eq!(
        window.session_titles(Some(&app)).await,
        ["d", "b", "c", "a"]
    );
    other.project_names().await;
    let mut moved: Vec<(String, i64)> = other
        .take::<OnSessionChanged>()
        .into_iter()
        .map(|s| (s.title, s.position))
        .collect();
    moved.sort();
    assert_eq!(
        moved,
        [("b".to_owned(), c.position), ("c".to_owned(), b.position)]
    );
    let listed = window
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    let at = |title: &str| listed.iter().find(|s| s.title == title).unwrap().position;
    assert_eq!((at("a"), at("d")), (a.position, d.position));

    // Asking for the order they already have changes nothing.
    window
        .call::<SessionReorder>(SessionReorderParams {
            session_ids: ids(&[&d, &b, &c, &a]),
        })
        .await
        .unwrap();
    other.project_names().await;
    assert!(other.take::<OnSessionChanged>().is_empty());
    running.stop(Stop::Quit).await;
}

impl Client {
    async fn pin(&mut self, session: &Session, pinned: bool) -> Session {
        self.call::<SessionUpdate>(SessionUpdateParams {
            session_id: session.id.clone(),
            title: None,
            pinned: Some(pinned),
            archived: None,
        })
        .await
        .unwrap()
    }

    /// The pinned, in the Pinned list's own order.
    async fn pinned_titles(&mut self) -> Vec<String> {
        let mut pinned: Vec<Session> = self
            .call::<SessionList>(SessionListParams { project_id: None })
            .await
            .unwrap()
            .into_iter()
            .filter(|s| s.pinned)
            .collect();
        pinned.sort_by_key(|s| (s.pinned_position.unwrap(), s.id.0.clone()));
        pinned.into_iter().map(|s| s.title).collect()
    }
}

/// The Pinned list keeps an order of its own: a session pinned last comes first there, dragging
/// it among the pinned never moves it in its project, and unpinned it is back where it was.
#[tokio::test]
async fn the_pinned_keep_an_order_of_their_own() {
    let dir = feresa_testing::tempdir().unwrap();
    let folders = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path()).await;
    let mut window = Client::connect(&running).await;
    let mut other = Client::connect(&running).await;

    let app = window.add_project(folders.path(), "app").await;
    let tools = window.add_project(folders.path(), "tools").await;
    let a1 = window.new_session(&app, "a1").await;
    window.new_session(&app, "a2").await;
    let a3 = window.new_session(&app, "a3").await;
    let t1 = window.new_session(&tools, "t1").await;
    let pinned = window.pin(&a1, true).await;
    assert_eq!(pinned.position, a1.position, "pinning keeps its place");
    window.pin(&t1, true).await;
    assert_eq!(window.pinned_titles().await, ["t1", "a1"]);
    let everywhere = window.session_titles(None).await;
    assert_eq!(everywhere, ["t1", "a3", "a2", "a1"]);
    other.project_names().await;
    other.take::<OnSessionChanged>();

    window
        .call::<SessionReorder>(SessionReorderParams {
            session_ids: ids(&[&a1, &t1]),
        })
        .await
        .unwrap();
    assert_eq!(window.pinned_titles().await, ["a1", "t1"]);
    assert_eq!(window.session_titles(None).await, everywhere);
    other.project_names().await;
    let mut moved: Vec<String> = other
        .take::<OnSessionChanged>()
        .into_iter()
        .map(|s| s.title)
        .collect();
    moved.sort();
    assert_eq!(moved, ["a1", "t1"]);

    // Pinned now, it goes first in Pinned; unpinned, it is back in its project's own place.
    window.pin(&a3, true).await;
    assert_eq!(window.pinned_titles().await, ["a3", "a1", "t1"]);
    assert_eq!(window.pin(&a1, false).await.pinned_position, None);
    assert_eq!(window.pinned_titles().await, ["a3", "t1"]);
    assert_eq!(window.session_titles(Some(&app)).await, ["a3", "a2", "a1"]);

    // The two lists are ordered apart.
    let mixed = window
        .call::<SessionReorder>(SessionReorderParams {
            session_ids: ids(&[&a1, &a3]),
        })
        .await
        .unwrap_err();
    assert_eq!(mixed.code, ErrorCode::BadRequest);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_folded_project_stays_folded_after_a_restart() {
    let dir = feresa_testing::tempdir().unwrap();
    let folders = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path()).await;
    let mut window = Client::connect(&running).await;
    let mut other = Client::connect(&running).await;

    let app = window.add_project(folders.path(), "app").await;
    assert!(!app.collapsed);
    let folded = window
        .call::<ProjectUpdate>(ProjectUpdateParams {
            project_id: app.id.clone(),
            collapsed: Some(true),
        })
        .await
        .unwrap();
    assert!(folded.collapsed);
    assert_eq!(folded.position, app.position);
    other.project_names().await;
    assert_eq!(other.take::<OnProjectChanged>().last(), Some(&folded));

    let unchanged = window
        .call::<ProjectUpdate>(ProjectUpdateParams {
            project_id: app.id.clone(),
            collapsed: None,
        })
        .await
        .unwrap();
    assert_eq!(unchanged, folded, "an empty update changes nothing");
    let missing = window
        .call::<ProjectUpdate>(ProjectUpdateParams {
            project_id: ProjectId("gone".into()),
            collapsed: Some(true),
        })
        .await
        .unwrap_err();
    assert_eq!(missing.code, ErrorCode::NotFound);
    running.stop(Stop::Quit).await;

    let running = start_in(dir.path()).await;
    let mut window = Client::connect(&running).await;
    let projects = window
        .call::<ProjectList>(ProjectListParams {})
        .await
        .unwrap();
    assert_eq!(projects, std::slice::from_ref(&folded));
    let opened = window
        .call::<ProjectUpdate>(ProjectUpdateParams {
            project_id: app.id.clone(),
            collapsed: Some(false),
        })
        .await
        .unwrap();
    assert!(!opened.collapsed);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_reorder_names_each_id_once_and_skips_ids_that_are_gone() {
    let dir = feresa_testing::tempdir().unwrap();
    let folders = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path()).await;
    let mut client = Client::connect(&running).await;

    let app = client.add_project(folders.path(), "app").await;
    let a = client.new_session(&app, "a").await;
    let b = client.new_session(&app, "b").await;

    let twice = client
        .call::<SessionReorder>(SessionReorderParams {
            session_ids: ids(&[&a, &b, &a]),
        })
        .await
        .unwrap_err();
    assert_eq!(twice.code, ErrorCode::BadRequest);
    let twice = client
        .call::<ProjectReorder>(ProjectReorderParams {
            project_ids: vec![app.id.clone(), app.id.clone()],
        })
        .await
        .unwrap_err();
    assert_eq!(twice.code, ErrorCode::BadRequest);
    assert_eq!(client.session_titles(Some(&app)).await, ["b", "a"]);

    client
        .call::<SessionReorder>(SessionReorderParams {
            session_ids: vec![a.id.clone(), SessionId("gone".into()), b.id.clone()],
        })
        .await
        .unwrap();
    assert_eq!(client.session_titles(Some(&app)).await, ["a", "b"]);
    running.stop(Stop::Quit).await;
}

/// A database as the build before the sidebar kept its own order wrote it: schema 5, with sessions
/// shown by their latest activity and projects oldest first.
fn schema_5_database(path: &PathBuf) {
    let db = Connection::open(path).unwrap();
    for (index, script) in MIGRATIONS[..5].iter().enumerate() {
        db.execute_batch(script).unwrap();
        db.pragma_update(None, "user_version", index as i64 + 1)
            .unwrap();
    }
    db.execute_batch(
        "INSERT INTO projects VALUES ('young', 'young', 'C:\\young', 'c:\\young', 0, NULL, NULL, 30);
         INSERT INTO projects VALUES ('old', 'old', 'C:\\old', 'c:\\old', 0, NULL, NULL, 10);
         INSERT INTO projects VALUES ('middle', 'middle', 'C:\\middle', 'c:\\middle', 0, NULL, NULL, 20);
         INSERT INTO sessions (id, project_id, title, workdir, created_ms, updated_ms)
             VALUES ('quiet', 'old', 'quiet', 'C:\\old', 0, 100),
                    ('busy', 'old', 'busy', 'C:\\old', 0, 300),
                    ('other', 'young', 'other', 'C:\\young', 0, 200),
                    ('tie-a', 'young', 'tie-a', 'C:\\young', 0, 50),
                    ('tie-b', 'young', 'tie-b', 'C:\\young', 0, 50);",
    )
    .unwrap();
}

#[tokio::test]
async fn migrations_keep_the_order_the_sidebar_showed() {
    let dir = feresa_testing::tempdir().unwrap();
    let path = dir.path().join("feresa.db");
    schema_5_database(&path);
    Connection::open(&path)
        .unwrap()
        .execute_batch("UPDATE sessions SET pinned = 1 WHERE id IN ('quiet', 'other')")
        .unwrap();
    let store = Store::open(&path, None).unwrap();
    let (version, projects, sessions, folded, pinned_apart) = store
        .call(|db| {
            let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
            let pinned_apart: Vec<(String, i64)> = db
                .prepare(
                    "SELECT id, pinned_position FROM sessions
                     WHERE pinned_position IS NOT NULL ORDER BY pinned_position",
                )?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let folded: i64 =
                db.query_row("SELECT count(*) FROM projects WHERE collapsed", [], |row| {
                    row.get(0)
                })?;
            let order = |table: &str| -> rusqlite::Result<Vec<(String, i64)>> {
                db.prepare(&format!(
                    "SELECT id, position FROM {table} ORDER BY position"
                ))?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect()
            };
            Ok((
                version,
                order("projects")?,
                order("sessions")?,
                folded,
                pinned_apart,
            ))
        })
        .await
        .unwrap();
    assert_eq!(version, MIGRATIONS.len() as i64);
    assert_eq!(folded, 0, "every project starts unfolded");
    let pairs = |list: &[(&str, i64)]| {
        list.iter()
            .map(|(id, at)| ((*id).to_owned(), *at))
            .collect::<Vec<_>>()
    };
    assert_eq!(projects, pairs(&[("old", 0), ("middle", 1), ("young", 2)]));
    // A tie in activity goes by id, newest id first, as the old list had it.
    assert_eq!(
        sessions,
        pairs(&[
            ("busy", 0),
            ("other", 1),
            ("quiet", 2),
            ("tie-b", 3),
            ("tie-a", 4)
        ])
    );
    // The Pinned list starts in the order it showed.
    assert_eq!(pinned_apart, pairs(&[("other", 1), ("quiet", 2)]));
}

/// The threads of a project's three sessions, listed `c`, `b`, `a`.
async fn three_chats(dir: &Path) -> (Store, [ThreadId; 3]) {
    let folders = feresa_testing::tempdir().unwrap();
    let running = start_in(dir).await;
    let mut client = Client::connect(&running).await;
    let app = client.add_project(folders.path(), "app").await;
    let mut chats = Vec::new();
    for title in ["a", "b", "c"] {
        let session = client.new_session(&app, title).await;
        chats.push(
            client
                .call::<ThreadCreate>(ThreadCreateParams {
                    session_id: session.id,
                    agent: AgentKind::Claude,
                })
                .await
                .unwrap()
                .id,
        );
    }
    running.stop(Stop::Quit).await;
    let store = Store::open(&dir.join("feresa.db"), None).unwrap();
    (store, chats.try_into().unwrap())
}

async fn titles(store: &Store) -> Vec<String> {
    let sessions = store
        .call(|db| feresa_core::store::sessions::list(db, None))
        .await
        .unwrap();
    sessions.into_iter().map(|s| s.title).collect()
}

async fn status(store: &Store, id: &ThreadId, status: ThreadStatus) -> ThreadChange {
    let id = id.clone();
    store
        .call(move |db| threads::set_status(db, &id, status))
        .await
        .unwrap()
        .unwrap()
}

async fn unread(store: &Store, id: &ThreadId, unread: bool) -> ThreadChange {
    let id = id.clone();
    store
        .call(move |db| threads::set_unread(db, &id, unread))
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn a_session_goes_first_when_its_group_changes_and_only_then() {
    let dir = feresa_testing::tempdir().unwrap();
    let (store, [a, b, _]) = three_chats(dir.path()).await;
    assert_eq!(titles(&store).await, ["c", "b", "a"]);

    let started = status(&store, &a, ThreadStatus::Starting).await;
    assert_eq!(titles(&store).await, ["a", "c", "b"]);
    status(&store, &b, ThreadStatus::Starting).await;
    assert_eq!(titles(&store).await, ["b", "a", "c"]);
    let place = started.session.unwrap().position;

    // Working and waiting on the owner are both active, and so is an alert about either.
    status(&store, &a, ThreadStatus::Running).await;
    status(&store, &a, ThreadStatus::NeedsApproval).await;
    unread(&store, &a, true).await;
    unread(&store, &a, false).await;
    let running = status(&store, &a, ThreadStatus::Running).await;
    assert_eq!(running.session.unwrap().position, place);
    assert_eq!(titles(&store).await, ["b", "a", "c"]);

    // Finished, then seen: each is a group of its own, and the change carries the new place.
    unread(&store, &a, true).await;
    let finished = status(&store, &a, ThreadStatus::Idle).await;
    assert!(finished.session.unwrap().position < place);
    assert_eq!(titles(&store).await, ["a", "b", "c"]);
    unread(&store, &b, true).await;
    status(&store, &b, ThreadStatus::Failed).await;
    assert_eq!(titles(&store).await, ["b", "a", "c"]);
    unread(&store, &a, false).await;
    assert_eq!(titles(&store).await, ["a", "b", "c"]);

    // A failure already seen rests with the idle ones, so going idle leaves it in place.
    unread(&store, &b, false).await;
    assert_eq!(titles(&store).await, ["b", "a", "c"]);
    unread(&store, &a, true).await;
    status(&store, &b, ThreadStatus::Idle).await;
    assert_eq!(titles(&store).await, ["a", "b", "c"]);
}

/// The agent goes idle for a moment before it starts on a queued message.
#[tokio::test]
async fn a_session_between_two_turns_keeps_its_place() {
    let dir = feresa_testing::tempdir().unwrap();
    let (store, [a, b, _]) = three_chats(dir.path()).await;
    status(&store, &a, ThreadStatus::Running).await;
    status(&store, &b, ThreadStatus::Running).await;

    unread(&store, &a, true).await;
    status(&store, &a, ThreadStatus::Idle).await;
    assert_eq!(titles(&store).await, ["a", "b", "c"]);
    status(&store, &a, ThreadStatus::Running).await;
    assert_eq!(titles(&store).await, ["b", "a", "c"]);

    // A new turn after a rest starts at the top.
    status(&store, &a, ThreadStatus::Idle).await;
    feresa_testing::pause(
        Duration::from_millis(2_100),
        "longer than a chat keeps its place after a turn",
    )
    .await;
    status(&store, &a, ThreadStatus::Running).await;
    assert_eq!(titles(&store).await, ["a", "b", "c"]);
}

#[tokio::test]
async fn background_agents_keep_a_session_active() {
    let dir = feresa_testing::tempdir().unwrap();
    let (store, [a, b, _]) = three_chats(dir.path()).await;
    let background = async |id: &ThreadId, agents: u32| {
        let id = id.clone();
        store
            .call(move |db| threads::set_background(db, &id, agents))
            .await
            .unwrap();
    };

    status(&store, &a, ThreadStatus::Running).await;
    status(&store, &b, ThreadStatus::Running).await;
    background(&a, 1).await;
    status(&store, &a, ThreadStatus::Idle).await;
    assert_eq!(titles(&store).await, ["b", "a", "c"]);
    background(&a, 0).await;
    assert_eq!(titles(&store).await, ["a", "b", "c"]);
}
