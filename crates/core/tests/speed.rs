//! How long the core keeps the window waiting with years of chats in it, over a real core.
//! `cargo test --release -p feresa-core --test speed -- --ignored --nocapture`

use std::path::Path;
use std::time::{Duration, Instant};

use feresa_core::{CoreConfig, DB_FILE, RunningCore, Stop, base_router, start};
use feresa_protocol::*;
use futures_util::{SinkExt, StreamExt};
use rusqlite::{Connection, params};
use serde_json::json;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

const SESSIONS: usize = 60;
const ITEMS: usize = 2_000;
/// The first session's chat, one that ran for weeks.
const LONG: usize = 20_000;
const FOLDERS: usize = 200;
const FILES: usize = 100;
/// What the window asks for as it opens a chat.
const TAIL: u32 = 300;

struct Client {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
}

impl Client {
    async fn connect(core: &RunningCore) -> Client {
        let mut request = format!("ws://127.0.0.1:{}/", core.port)
            .into_client_request()
            .unwrap();
        request.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_str(&format!("feresa.v1, feresa.token.{}", core.token)).unwrap(),
        );
        let (ws, _) = connect_async(request).await.unwrap();
        let mut client = Client { ws, next_id: 1 };
        let hello = HelloParams {
            protocol_version: PROTOCOL_VERSION,
            client: "speed tests".into(),
        };
        client.call::<Hello>(hello).await;
        client
    }

    /// The answer as it came, unread, since reading it is the window's own work.
    async fn raw<M: Method>(&mut self, params: M::Params) -> String {
        let id = self.next_id;
        self.next_id += 1;
        let frame = ClientFrame::Request {
            id,
            once: None,
            method: M::NAME.into(),
            params: serde_json::to_value(params).unwrap(),
        };
        let text = serde_json::to_string(&frame).unwrap();
        self.ws.send(Message::text(text)).await.unwrap();
        loop {
            if let Message::Text(text) = self.ws.next().await.unwrap().unwrap()
                && !text.starts_with(r#"{"event""#)
            {
                return text.to_string();
            }
        }
    }

    async fn call<M: Method>(&mut self, params: M::Params) -> M::Result {
        match serde_json::from_str(&self.raw::<M>(params).await).unwrap() {
            ServerFrame::Result { result, .. } => serde_json::from_value(result).unwrap(),
            other => panic!("{other:?}"),
        }
    }

    async fn timed<M: Method>(&mut self, params: M::Params) -> Duration {
        let asked = Instant::now();
        let answer = self.raw::<M>(params).await;
        let took = asked.elapsed();
        assert!(!answer.contains(r#""error":{"#), "{answer}");
        took
    }
}

fn item(at: usize) -> Item {
    let body = match at % 10 {
        0 => {
            json!({"type": "user_message", "text": "Go on.", "images": [], "mentions": [], "queued": false})
        }
        1 => {
            json!({"type": "assistant_text", "text": "What the check found, in words. ".repeat(20), "streaming": false})
        }
        2 => json!({"type": "todo", "entries": []}),
        _ => json!({
            "type": "tool_step", "kind": "command", "title": "Run the tests", "status": "done",
            "input": {"command": "cargo test --workspace", "description": "Run the tests"},
            "result": {"type": "command", "output": "test result: ok. 12 passed\n".repeat(100), "truncated": false},
        }),
    };
    let item = json!({"id": format!("item-{at}"), "at_ms": at, "body": body});
    serde_json::from_value(item).unwrap()
}

fn fill(db_path: &Path, chats: &[ThreadId]) {
    let mut db = Connection::open(db_path).unwrap();
    let rows: Vec<String> = (0..LONG)
        .map(|at| serde_json::to_string(&item(at)).unwrap())
        .collect();
    let meta = serde_json::to_string(&ThreadMeta::default()).unwrap();
    let tx = db.transaction().unwrap();
    for (n, chat) in chats.iter().enumerate() {
        let count = if n == 0 { LONG } else { ITEMS };
        let mut insert = tx
            .prepare_cached(
                "INSERT INTO items (thread_id, item_id, pos, json) VALUES (?1, ?2, ?3, ?4)",
            )
            .unwrap();
        for (at, json) in rows.iter().take(count).enumerate() {
            let id = format!("item-{at}");
            insert
                .execute(params![chat.0, id, at as i64, json])
                .unwrap();
        }
        tx.execute(
            "INSERT OR REPLACE INTO thread_state (thread_id, seq, meta_json) VALUES (?1, ?2, ?3)",
            params![chat.0, count as i64, meta],
        )
        .unwrap();
    }
    tx.commit().unwrap();
}

fn say(what: &str, mut took: Vec<Duration>) {
    took.sort();
    let (median, worst) = (took[took.len() / 2], took[took.len() - 1]);
    println!("{what:<46} median {median:>9.2?}   worst {worst:>9.2?}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement: other tests beside it would count too"]
async fn what_the_window_waits_for() {
    let dir = feresa_testing::tempdir().unwrap();
    let backups = feresa_testing::tempdir().unwrap();
    let folder = feresa_testing::tempdir().unwrap();
    for n in 0..FOLDERS {
        let inside = folder.path().join(format!("part-{n}"));
        std::fs::create_dir(&inside).unwrap();
        for file in 0..FILES {
            std::fs::write(inside.join(format!("module_{file}.rs")), "").unwrap();
        }
    }
    let config = || {
        let mut config = CoreConfig::new(dir.path().to_path_buf(), true);
        config.backup_dir = Some(backups.path().to_path_buf());
        config
    };
    let core = start(config(), base_router()).await.unwrap();
    let mut client = Client::connect(&core).await;
    let path = folder.path().to_str().unwrap().into();
    let project = client.call::<ProjectAdd>(ProjectAddParams { path }).await;
    let (mut sessions, mut chats) = (Vec::new(), Vec::new());
    for _ in 0..SESSIONS {
        let session = client
            .call::<SessionCreate>(SessionCreateParams {
                project_id: project.id.clone(),
                title: None,
                worktree: false,
                from: None,
                more_issues: Vec::new(),
            })
            .await;
        let chat = ThreadCreateParams {
            session_id: session.id.clone(),
            agent: AgentKind::Claude,
        };
        chats.push(client.call::<ThreadCreate>(chat).await.id);
        sessions.push(session.id);
    }
    core.stop(Stop::Quit).await;
    fill(&dir.path().join(DB_FILE), &chats);
    let size = std::fs::metadata(dir.path().join(DB_FILE)).unwrap().len();
    println!("a database of {} MB", size >> 20);

    let (mut starts, mut stops) = (Vec::new(), Vec::new());
    for _ in 0..3 {
        let began = Instant::now();
        let core = start(config(), base_router()).await.unwrap();
        Client::connect(&core).await;
        starts.push(began.elapsed());
        let began = Instant::now();
        core.stop(Stop::Quit).await;
        stops.push(began.elapsed());
    }
    say("start until the window is let in", starts);
    say("stop", stops);

    let core = start(config(), base_router()).await.unwrap();
    let mut client = Client::connect(&core).await;
    // Whatever the start left to do in the background is not what is measured below.
    core.core.store.back_up().await;
    let open = |chat: &ThreadId| ThreadOpenParams {
        thread_id: chat.clone(),
        tail: Some(TAIL),
    };
    say(
        "open a chat of 20,000 items",
        vec![client.timed::<ThreadOpen>(open(&chats[0])).await],
    );
    let mut again = Vec::new();
    for _ in 0..10 {
        again.push(client.timed::<ThreadOpen>(open(&chats[0])).await);
    }
    say("open it again", again);
    let mut first = Vec::new();
    for chat in &chats[1..] {
        first.push(client.timed::<ThreadOpen>(open(chat)).await);
    }
    say("open a chat of 2,000 items", first);

    let mut lists = Vec::new();
    for _ in 0..50 {
        let all = SessionListParams { project_id: None };
        lists.push(client.timed::<SessionList>(all).await);
    }
    say("list the sessions", lists);

    // A change, so that there is something to back up.
    let title = ThreadRenameParams {
        thread_id: chats[1].clone(),
        title: "Renamed".into(),
    };
    client.call::<ThreadRename>(title).await;
    let copied = {
        let core = core.core.clone();
        tokio::spawn(async move { core.store.back_up().await })
    };
    let mut during = Vec::new();
    while !copied.is_finished() {
        let all = SessionListParams { project_id: None };
        during.push(client.timed::<SessionList>(all).await);
    }
    assert!(copied.await.unwrap().is_some(), "no backup was made");
    say("list the sessions during a backup", during);

    let mut keys = Vec::new();
    for query in [
        "m", "mo", "mod", "modu", "modul", "module", "module_", "module_9",
    ] {
        let search = FileSearchParams {
            session_id: sessions[0].clone(),
            query: query.into(),
            limit: 20,
            works_in: false,
        };
        keys.push(client.timed::<FileSearch>(search).await);
    }
    println!("each key: {keys:.1?}");
    say("a key in the file picker, 20,000 files", keys);
    core.stop(Stop::Quit).await;
}
