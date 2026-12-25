//! One core taking over from another as an update does it: real programs on one data folder, the
//! next one warm beside the running one, and the one before going on when the next one fails.

#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use feresa_core::DB_FILE;
use feresa_core::instance::{INSTANCE_FILE, InstanceFile};
use feresa_core::next::{NEXT_FILE, NextFile};
use feresa_protocol::*;
use feresa_testing::{TempDir, look_again, until};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

/// The core in a folder without the helper, which would start another core for each one that ends
/// here.
fn program_alone(data: &Path) -> PathBuf {
    let built = Path::new(env!("CARGO_BIN_EXE_feresa-core"));
    let folder = data.join("programs");
    let own = folder.join(built.file_name().unwrap());
    if !own.is_file() {
        fs::create_dir_all(&folder).unwrap();
        fs::hard_link(built, &own)
            .or_else(|_| fs::copy(built, &own).map(|_| ()))
            .unwrap();
    }
    own
}

/// A core this test started, ended with it.
struct Program(Child);

impl Program {
    fn start(data: &Path, next: bool, fault: &str) -> Program {
        let mut command = Command::new(program_alone(data));
        command
            .arg("--dev")
            .arg("--data-dir")
            .arg(data)
            .env("FERESA_BACKUP_DIR", data.join("backups"))
            .env("FERESA_PHONE_NET", "off")
            .env("FERESA_LINK_LOOPBACK", "1")
            .env("FERESA_NEXT_FAULT", fault)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if next {
            command.arg("--next");
        }
        Program(command.spawn().unwrap())
    }

    fn pid(&self) -> u32 {
        self.0.id()
    }

    fn runs(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn read<T: serde::de::DeserializeOwned>(data: &Path, name: &str) -> Option<T> {
    serde_json::from_slice(&fs::read(data.join(name)).ok()?).ok()
}

async fn core_of(data: &Path, pid: u32) -> InstanceFile {
    let mut found = None;
    until("the core to say where it is", || {
        found = read::<InstanceFile>(data, INSTANCE_FILE).filter(|it| it.pid == pid);
        found.is_some()
    })
    .await;
    found.unwrap()
}

async fn next_of(data: &Path, pid: u32) -> NextFile {
    let mut found = None;
    until("the next core to be ready", || {
        found = read::<NextFile>(data, NEXT_FILE).filter(|it| it.pid == pid);
        found.is_some()
    })
    .await;
    found.unwrap()
}

struct Client {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    asked: u64,
}

impl Client {
    async fn connect(port: u16, token: &str) -> Client {
        let mut request = format!("ws://127.0.0.1:{port}/")
            .into_client_request()
            .unwrap();
        let protocols = HeaderValue::from_str(&format!("feresa.v1, feresa.token.{token}")).unwrap();
        request
            .headers_mut()
            .insert("Sec-WebSocket-Protocol", protocols);
        let (ws, _) = connect_async(request).await.unwrap();
        let mut client = Client { ws, asked: 0 };
        let hello = json!({ "protocol_version": PROTOCOL_VERSION, "client": "test" });
        client.ask("hello", hello).await.unwrap();
        client
    }

    async fn ask(&mut self, method: &str, params: Value) -> Result<Value, Value> {
        self.asked += 1;
        let frame = json!({ "id": self.asked, "method": method, "params": params });
        self.ws
            .send(Message::text(frame.to_string()))
            .await
            .unwrap();
        loop {
            let Message::Text(text) = self.ws.next().await.unwrap().unwrap() else {
                continue;
            };
            let frame: Value = serde_json::from_str(&text).unwrap();
            if frame.get("id") == Some(&json!(self.asked)) {
                return match frame.get("error") {
                    Some(error) => Err(error.clone()),
                    None => Ok(frame["result"].clone()),
                };
            }
        }
    }

    async fn projects(&mut self) -> Vec<String> {
        let all = self.ask("project.list", json!({})).await.unwrap();
        let name = |project: &Value| project["name"].as_str().unwrap().to_owned();
        all.as_array().unwrap().iter().map(name).collect()
    }
}

/// A running core with one project.
struct Lab {
    dir: TempDir,
    old: Program,
    client: Client,
}

impl Lab {
    async fn new() -> Lab {
        let dir = feresa_testing::tempdir().unwrap();
        let old = Program::start(dir.path(), false, "");
        let at = core_of(dir.path(), old.pid()).await;
        let mut client = Client::connect(at.port, &at.token).await;
        let app = dir.path().join("app");
        fs::create_dir_all(&app).unwrap();
        client
            .ask("project.add", json!({ "path": app }))
            .await
            .unwrap();
        Lab { dir, old, client }
    }

    fn data(&self) -> &Path {
        self.dir.path()
    }

    async fn hand_over(&mut self, next: u32) {
        let asked = self.client.ask("core.handover", json!({ "next": next }));
        asked.await.unwrap();
    }
}

#[tokio::test]
async fn the_next_core_answers_whoever_connected_before_its_turn() {
    let mut lab = Lab::new().await;
    let mut next = Program::start(lab.data(), true, "");
    let ready = next_of(lab.data(), next.pid()).await;
    assert_eq!(ready.differs, None);

    let mut early = tokio::spawn(async move { Client::connect(ready.port, &ready.token).await });
    assert_eq!(lab.client.projects().await, ["app"]);
    assert!(futures_util::poll!(&mut early).is_pending());

    let asked = Instant::now();
    lab.hand_over(next.pid()).await;
    let mut client = early.await.unwrap();
    assert_eq!(client.projects().await, ["app"]);
    println!("switched in {} ms", asked.elapsed().as_millis());
    core_of(lab.data(), next.pid()).await;

    // The one before stays as a spare, and goes with a core that is stopped on purpose.
    assert!(lab.old.runs());
    client.ask("core.shutdown", json!({})).await.unwrap();
    until("both cores to end", || !next.runs() && !lab.old.runs()).await;
    assert!(!lab.data().join(INSTANCE_FILE).exists());
}

#[tokio::test]
async fn the_core_before_goes_on_when_the_next_one_crashes() {
    let mut lab = Lab::new().await;
    let mut next = Program::start(lab.data(), true, "");
    let ready = next_of(lab.data(), next.pid()).await;
    lab.hand_over(next.pid()).await;
    let mut client = Client::connect(ready.port, &ready.token).await;
    let added = lab.data().join("added");
    fs::create_dir_all(&added).unwrap();
    client
        .ask("project.add", json!({ "path": added }))
        .await
        .unwrap();
    next.0.kill().unwrap();
    until("the next core to be gone", || !next.runs()).await;

    let old = lab.old.pid();
    let at = core_of(lab.data(), old).await;
    let mut at = Some(at);
    while !at.as_ref().is_some_and(|at| at.went_back) {
        look_again().await;
        at = read(lab.data(), INSTANCE_FILE);
    }
    let at = at.unwrap();
    assert_eq!(at.pid, old);
    let mut client = Client::connect(at.port, &at.token).await;
    let mut projects = client.projects().await;
    projects.sort();
    assert_eq!(projects, ["added", "app"]);
    let folder = lab.data().join("after");
    fs::create_dir_all(&folder).unwrap();
    client
        .ask("project.add", json!({ "path": folder }))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_next_core_that_does_not_get_its_turn_takes_nothing() {
    let mut lab = Lab::new().await;
    let mut next = Program::start(lab.data(), true, "differs");
    assert!(next_of(lab.data(), next.pid()).await.differs.is_some());
    assert_eq!(lab.client.projects().await, ["app"]);
    lab.client.ask("core.shutdown", json!({})).await.unwrap();
    until("both cores to end", || !next.runs() && !lab.old.runs()).await;
    assert!(!lab.data().join(INSTANCE_FILE).exists());
}

#[tokio::test]
async fn a_core_that_reads_the_data_otherwise_says_so() {
    let mut lab = Lab::new().await;
    // What the running core holds in the database and what it answers are then two things.
    let list = lab.client.ask("project.list", json!({})).await.unwrap();
    let id = list[0]["id"].as_str().unwrap().to_owned();
    let mut session = json!({ "project_id": id, "worktree": false });
    session = lab.client.ask("session.create", session).await.unwrap();
    let chat = json!({ "session_id": session["id"], "agent": "claude" });
    let chat = lab.client.ask("thread.create", chat).await.unwrap();
    let mut next = Program::start(lab.data(), true, "");
    assert_eq!(next_of(lab.data(), next.pid()).await.differs, None);
    drop(next);

    let opened = json!({ "thread_id": chat["id"] });
    lab.client.ask("thread.open", opened).await.unwrap();
    let db = rusqlite::Connection::open(lab.data().join(DB_FILE)).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute(
        "INSERT INTO items (thread_id, item_id, pos, json) SELECT ?1, 'i-1', 0, ?2",
        rusqlite::params![chat["id"].as_str().unwrap(), "{}"],
    )
    .unwrap();
    next = Program::start(lab.data(), true, "");
    until("the next core to give up", || !next.runs()).await;
    assert!(!lab.data().join(NEXT_FILE).exists());
    assert!(lab.old.runs());
}

#[tokio::test]
async fn a_core_hands_over_to_nothing_but_a_core() {
    let mut lab = Lab::new().await;
    let refused = lab
        .client
        .ask("core.handover", json!({ "next": std::process::id() }))
        .await;
    assert_eq!(refused.unwrap_err()["code"], "bad_request");
    assert_eq!(lab.client.projects().await, ["app"]);
}
