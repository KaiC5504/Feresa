//! Terminals over a real core and socket, running the real shell.

#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use feresa_agents::host::{LocalHost, ProcessHost};
use feresa_core::{CoreConfig, RunningCore, StartError, Stop, base_router, start};
use feresa_protocol::*;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

/// A shell loads the owner's profile, which can take a few seconds.
const TIMEOUT: Duration = Duration::from_secs(120);

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct TestCore {
    dir: feresa_testing::TempDir,
    running: RunningCore,
}

impl TestCore {
    async fn start() -> Self {
        TestCore::start_in(feresa_testing::tempdir().unwrap()).await
    }

    async fn start_in(dir: feresa_testing::TempDir) -> Self {
        let running = match start(
            CoreConfig::new(dir.path().to_path_buf(), true),
            base_router(),
        )
        .await
        {
            Ok(running) => running,
            Err(StartError::AlreadyRunning) => panic!("a core is already running"),
            Err(StartError::Other(err)) => panic!("the core failed to start: {err:#}"),
        };
        TestCore { dir, running }
    }

    /// A core whose shells run in `host`, which outlives it as the helper would.
    async fn start_on(dir: feresa_testing::TempDir, host: &Arc<LocalHost>) -> Self {
        let mut config = CoreConfig::new(dir.path().to_path_buf(), true);
        config.host = Some(host.clone());
        let running = start(config, base_router()).await.unwrap();
        TestCore { dir, running }
    }

    /// Stops the core the way an update does, leaving its shells running in `host`.
    async fn hand_over(self) -> feresa_testing::TempDir {
        self.running.stop(Stop::Handover).await;
        self.dir
    }

    async fn client(&self) -> Client {
        let mut request = format!("ws://127.0.0.1:{}/", self.running.port)
            .into_client_request()
            .unwrap();
        request.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_str(&format!("feresa.v1, feresa.token.{}", self.running.token))
                .unwrap(),
        );
        let (ws, _) = connect_async(request).await.unwrap();
        let mut client = Client {
            ws,
            next_id: 1,
            output: HashMap::new(),
            output_events: HashMap::new(),
            changed: Vec::new(),
            removed: Vec::new(),
        };
        client
            .call::<Hello>(HelloParams {
                protocol_version: PROTOCOL_VERSION,
                client: "terminal tests".into(),
            })
            .await
            .unwrap();
        client
    }

    async fn stop(self) -> feresa_testing::TempDir {
        self.running.stop(Stop::Quit).await;
        self.dir
    }
}

struct Client {
    ws: Ws,
    next_id: u64,
    output: HashMap<TerminalId, String>,
    /// When each `terminal.output` arrived.
    output_events: HashMap<TerminalId, Vec<Instant>>,
    changed: Vec<Terminal>,
    removed: Vec<TerminalId>,
}

impl Client {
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
            match self.read_frame(TIMEOUT).await.expect("no reply in time") {
                ServerFrame::Result { id: got, result } if got == id => {
                    return Ok(serde_json::from_value(result).unwrap());
                }
                ServerFrame::Error { id: got, error } if got == id => return Err(error),
                ServerFrame::Event { event, data } => self.record(&event, data),
                other => panic!("unexpected frame {other:?}"),
            }
        }
    }

    async fn read_frame(&mut self, within: Duration) -> Option<ServerFrame> {
        loop {
            let message = match tokio::time::timeout(within, self.ws.next()).await {
                Ok(message) => message
                    .expect("the connection closed")
                    .expect("reading a frame failed"),
                Err(_) => return None,
            };
            match message {
                Message::Text(text) => return Some(serde_json::from_str(&text).unwrap()),
                Message::Ping(_) | Message::Pong(_) => {}
                other => panic!("unexpected message {other:?}"),
            }
        }
    }

    fn record(&mut self, event: &str, data: Value) {
        match event {
            "terminal.output" => {
                let output: TerminalOutput = serde_json::from_value(data).unwrap();
                self.output_events
                    .entry(output.terminal_id.clone())
                    .or_default()
                    .push(Instant::now());
                self.output
                    .entry(output.terminal_id)
                    .or_default()
                    .push_str(&output.data);
            }
            "terminal.changed" => self.changed.push(serde_json::from_value(data).unwrap()),
            "terminal.removed" => {
                let removed: TerminalRemoved = serde_json::from_value(data).unwrap();
                self.removed.push(removed.terminal_id);
            }
            _ => {}
        }
    }

    /// Reads events until `done` holds.
    async fn wait_until(&mut self, what: &str, mut done: impl FnMut(&Client) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        while !done(self) {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.read_frame(left).await {
                Some(ServerFrame::Event { event, data }) => self.record(&event, data),
                Some(other) => panic!("unexpected frame {other:?}"),
                None => panic!(
                    "timed out waiting for {what}; the output so far: {:#?}; what changed: {:#?}",
                    self.output, self.changed
                ),
            }
        }
    }

    /// Reads whatever arrives for `quiet`.
    async fn drain(&mut self, quiet: Duration) {
        while let Some(frame) = self.read_frame(quiet).await {
            if let ServerFrame::Event { event, data } = frame {
                self.record(&event, data);
            }
        }
    }

    async fn wait_for_text(&mut self, id: &TerminalId, text: &str) {
        let what = format!("{text:?} in the output");
        self.wait_until(&what, |client| client.screen(id).contains(text))
            .await;
    }

    async fn wait_for_status(&mut self, id: &TerminalId, status: TerminalStatus) -> Terminal {
        self.wait_until(&format!("{status:?}"), |client| {
            client
                .changed
                .iter()
                .any(|t| &t.id == id && t.status == status)
        })
        .await;
        let terminal = self
            .changed
            .iter()
            .rev()
            .find(|t| &t.id == id && t.status == status)
            .unwrap()
            .clone();
        self.changed.clear();
        terminal
    }

    fn raw(&self, id: &TerminalId) -> &str {
        self.output.get(id).map_or("", String::as_str)
    }

    /// The output with escape sequences taken out.
    fn screen(&self, id: &TerminalId) -> String {
        plain(self.output.get(id).map_or("", String::as_str))
    }

    async fn session(&mut self, folder: &Path) -> Session {
        let project = self
            .call::<ProjectAdd>(ProjectAddParams {
                path: folder.to_str().unwrap().into(),
            })
            .await
            .unwrap();
        self.call::<SessionCreate>(SessionCreateParams {
            project_id: project.id,
            title: None,
            worktree: false,
            from: None,
            more_issues: Vec::new(),
        })
        .await
        .unwrap()
    }

    async fn create(&mut self, session: &Session) -> Terminal {
        self.call::<TerminalCreate>(TerminalCreateParams {
            session_id: session.id.clone(),
            host: None,
            run: None,
        })
        .await
        .unwrap()
    }

    async fn run(&mut self, session: &Session, file: &str) -> Result<Terminal, RpcError> {
        self.call::<TerminalCreate>(TerminalCreateParams {
            session_id: session.id.clone(),
            host: None,
            run: Some(file.into()),
        })
        .await
    }

    /// Attaches and makes the terminal wide, so long lines are not wrapped.
    async fn attach(&mut self, id: &TerminalId) -> TerminalAttach {
        let attach = self
            .call::<AttachTerminal>(TerminalAttachParams {
                terminal_id: id.clone(),
            })
            .await
            .unwrap();
        self.call::<TerminalResize>(TerminalResizeParams {
            terminal_id: id.clone(),
            cols: 250,
            rows: 40,
        })
        .await
        .unwrap();
        attach
    }

    async fn type_line(&mut self, id: &TerminalId, line: &str) {
        self.call::<TerminalInput>(TerminalInputParams {
            terminal_id: id.clone(),
            data: format!("{line}\r"),
        })
        .await
        .unwrap();
    }

    async fn close(&mut self, id: &TerminalId) {
        self.call::<TerminalClose>(TerminalCloseParams {
            terminal_id: id.clone(),
        })
        .await
        .unwrap();
    }
}

/// Text without CSI and OSC sequences. Every wait runs it over the whole output again, so it
/// copies the text between them in one go.
fn plain(raw: &str) -> String {
    let mut text = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find('\x1b') {
        text.push_str(&rest[..at]);
        rest = after_sequence(&rest[at + 1..]);
    }
    text.push_str(rest);
    text
}

/// What follows the escape sequence whose escape character stood right before `rest`.
fn after_sequence(rest: &str) -> &str {
    let mut chars = rest.chars();
    match chars.next() {
        Some('[') => {
            chars.find(|c| ('\x40'..='\x7e').contains(c));
        }
        Some(']') => {
            while let Some(c) = chars.next() {
                if c == '\x07' {
                    break;
                }
                if c == '\x1b'
                    && let Some(after) = chars.as_str().strip_prefix('\\')
                {
                    return after;
                }
            }
        }
        _ => {}
    }
    chars.as_str()
}

fn make_dir(parent: &Path, name: &str) -> PathBuf {
    let dir = parent.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dunce::canonicalize(dir).unwrap()
}

/// The first number printed right after `label`; the typed command shows the label too.
fn number_after(screen: &str, label: &str) -> Option<u32> {
    screen.split(label).skip(1).find_map(|rest| {
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().ok()
    })
}

/// Whether a process with this id is running, asked of `tasklist`.
fn running(pid: u32) -> bool {
    let output = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).contains(&format!("\"{pid}\""))
}

#[tokio::test]
async fn a_terminal_runs_a_command_in_the_session_folder() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let folder = make_dir(folders.path(), "work here");
    let mut client = core.client().await;
    let session = client.session(&folder).await;

    let terminal = client.create(&session).await;
    assert_eq!(terminal.title, "Terminal");
    assert_eq!(terminal.session_id, session.id);
    assert_eq!(terminal.status, TerminalStatus::Running);
    let shell = terminal.shell.to_lowercase();
    assert!(
        shell.ends_with("pwsh.exe") || shell.ends_with("powershell.exe"),
        "{shell}"
    );

    client.attach(&terminal.id).await;
    client.type_line(&terminal.id, "echo feresa-ok").await;
    client
        .wait_until("feresa-ok printed", |client| {
            client
                .screen(&terminal.id)
                .lines()
                .any(|line| line.trim() == "feresa-ok")
        })
        .await;
    client
        .type_line(&terminal.id, "'cwd=' + (Get-Location).Path")
        .await;
    client
        .wait_for_text(&terminal.id, &format!("cwd={}", folder.display()))
        .await;
    // Or what the tests type comes up in the shells of whoever runs them.
    client
        .type_line(
            &terminal.id,
            "'saves=' + (Get-PSReadLineOption).HistorySaveStyle",
        )
        .await;
    client
        .wait_for_text(&terminal.id, "saves=SaveNothing")
        .await;

    let second = client.create(&session).await;
    assert_eq!(second.title, "Terminal 2");
    let listed = client
        .call::<TerminalList>(TerminalListParams {
            session_id: session.id.clone(),
        })
        .await
        .unwrap();
    let titles: Vec<_> = listed.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, ["Terminal", "Terminal 2"]);
    core.stop().await;
}

#[tokio::test]
async fn a_file_runs_once_from_its_own_folder() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let folder = make_dir(folders.path(), "work");
    let own = make_dir(&folder, "a (1) & b's [id]");
    std::fs::write(own.join("beside.txt"), "read-from-beside").unwrap();
    std::fs::write(own.join("it\u{2019}s it.cmd"), "@type beside.txt\r\n").unwrap();
    std::fs::write(own.join("it.ps1"), "Get-Content beside.txt").unwrap();
    std::fs::copy(r"C:\Windows\System32\whoami.exe", own.join("who.exe")).unwrap();
    let mut client = core.client().await;
    let session = client.session(&folder).await;

    let cmd = client
        .run(&session, "a (1) & b's [id]/it\u{2019}s it.cmd")
        .await
        .unwrap();
    assert_eq!(cmd.title, "it\u{2019}s it.cmd");
    client.attach(&cmd.id).await;
    client.wait_for_text(&cmd.id, "read-from-beside").await;
    client
        .type_line(&cmd.id, "'cwd=' + (Get-Location).Path")
        .await;
    client
        .wait_for_text(&cmd.id, &format!("cwd={}", own.display()))
        .await;

    // The shell after it is an ordinary one of this session.
    client.type_line(&cmd.id, "exit").await;
    client
        .wait_for_status(&cmd.id, TerminalStatus::Exited)
        .await;
    client.output.clear();
    client
        .type_line(&cmd.id, "'again=' + (Get-Location).Path + ';'")
        .await;
    client
        .wait_for_text(&cmd.id, &format!("again={};", folder.display()))
        .await;
    assert!(!client.screen(&cmd.id).contains("read-from-beside"));

    let exe = client
        .run(&session, "a (1) & b's [id]/who.exe")
        .await
        .unwrap();
    client.attach(&exe.id).await;
    let me = std::env::var("USERNAME").unwrap().to_lowercase();
    client.wait_for_text(&exe.id, &format!("\\{me}")).await;
    let twice = client
        .run(&session, "a (1) & b's [id]/who.exe")
        .await
        .unwrap();
    assert_eq!(twice.title, "who.exe 2");

    // Windows PowerShell may refuse scripts altogether, which it says itself.
    if cmd.shell.to_lowercase().ends_with("pwsh.exe") {
        let ps1 = client
            .run(&session, "a (1) & b's [id]/it.ps1")
            .await
            .unwrap();
        client.attach(&ps1.id).await;
        client.wait_for_text(&ps1.id, "read-from-beside").await;
    }
    core.stop().await;
}

#[tokio::test]
async fn a_folder_on_a_server_is_where_a_shell_and_a_file_start() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let folder = make_dir(folders.path(), "it's (1) & work");
    std::fs::write(folder.join("beside.txt"), "read-from-beside").unwrap();
    std::fs::write(folder.join("a & b.cmd"), "@type beside.txt\r\n@exit").unwrap();
    std::fs::write(folder.join("it.ps1"), "Get-Content beside.txt").unwrap();
    let local = folder.display().to_string();
    // Windows shares every drive with this PC's own administrators.
    let shared = PathBuf::from(format!(r"\\localhost\{}${}", &local[..1], &local[2..]));
    let mut client = core.client().await;
    let session = client.session(&shared).await;

    let ordinary = client.create(&session).await;
    client.attach(&ordinary.id).await;
    client
        .type_line(
            &ordinary.id,
            "Get-Content beside.txt; 'cwd=' + (Get-Location).ProviderPath + ';'",
        )
        .await;
    client
        .wait_for_text(&ordinary.id, &format!("cwd={};", shared.display()))
        .await;
    assert!(client.screen(&ordinary.id).contains("read-from-beside"));

    let cmd = client.run(&session, "a & b.cmd").await.unwrap();
    client.attach(&cmd.id).await;
    client.wait_for_text(&cmd.id, "read-from-beside").await;
    client
        .type_line(&cmd.id, "'cwd=' + (Get-Location).ProviderPath + ';'")
        .await;
    client
        .wait_for_text(&cmd.id, &format!("cwd={};", shared.display()))
        .await;

    // Windows PowerShell may refuse scripts altogether, which it says itself.
    if cmd.shell.to_lowercase().ends_with("pwsh.exe") {
        let ps1 = client.run(&session, "it.ps1").await.unwrap();
        client.attach(&ps1.id).await;
        client.wait_for_text(&ps1.id, "read-from-beside").await;
    }
    core.stop().await;
}

#[tokio::test]
async fn a_script_runs_from_a_folder_too_long_for_a_program() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let folder = make_dir(folders.path(), "work");
    let part = "long".repeat(20);
    let long = format!("{part}/{part}/{part}/{part}");
    let own = make_dir(&folder, &long);
    std::fs::write(own.join("beside.txt"), "read-from-beside").unwrap();
    std::fs::write(own.join("it.ps1"), "Get-Content beside.txt").unwrap();
    std::fs::write(own.join("it.cmd"), "@type beside.txt").unwrap();
    let mut client = core.client().await;
    let session = client.session(&folder).await;

    let refused = client
        .run(&session, &format!("{long}/it.cmd"))
        .await
        .unwrap_err();
    assert!(
        refused.message.contains("nothing over 259"),
        "{}",
        refused.message
    );

    let ps1 = client
        .run(&session, &format!("{long}/it.ps1"))
        .await
        .unwrap();
    client.attach(&ps1.id).await;
    // Windows PowerShell may refuse scripts altogether, which it says itself.
    if ps1.shell.to_lowercase().ends_with("pwsh.exe") {
        client.wait_for_text(&ps1.id, "read-from-beside").await;
    }
    core.stop().await;
}

#[tokio::test]
async fn what_cannot_be_run_is_refused_without_a_terminal() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let folder = make_dir(folders.path(), "work");
    std::fs::write(folder.join("notes.txt"), "text").unwrap();
    std::fs::write(folders.path().join("outside.cmd"), "@echo out").unwrap();
    make_dir(&folder, "folder.exe");
    let mut client = core.client().await;
    let session = client.session(&folder).await;

    for (path, why) in [
        ("gone.cmd", "no longer there"),
        ("folder.exe", "no longer there"),
        ("notes.txt", "Only .cmd"),
        ("../outside.cmd", "not in this session's folder"),
    ] {
        let refused = client.run(&session, path).await.unwrap_err();
        assert!(refused.message.contains(why), "{path}: {}", refused.message);
    }
    let listed = client
        .call::<TerminalList>(TerminalListParams {
            session_id: session.id.clone(),
        })
        .await
        .unwrap();
    assert!(listed.is_empty());
    core.stop().await;
}

#[tokio::test]
async fn ctrl_c_stops_what_runs_even_when_the_core_ignores_it() {
    // The desktop starts the core in a new process group, which makes it ignore Ctrl+C.
    // SAFETY: with no handler this only sets this process's ignore flag.
    unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 1) };
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let session = client.session(&make_dir(folders.path(), "interrupt")).await;
    let terminal = client.create(&session).await;
    client.attach(&terminal.id).await;
    client.type_line(&terminal.id, "'ready' + '-now'").await;
    client.wait_for_text(&terminal.id, "ready-now").await;

    client
        .type_line(
            &terminal.id,
            "1..100000 | ForEach-Object { \"tick $_\"; Start-Sleep -Milliseconds 50 }",
        )
        .await;
    client
        .wait_until("the loop running", |client| {
            number_after(&client.screen(&terminal.id), "tick ").is_some()
        })
        .await;
    client
        .call::<TerminalInput>(TerminalInputParams {
            terminal_id: terminal.id.clone(),
            data: "".into(),
        })
        .await
        .unwrap();
    client.drain(Duration::from_millis(1500)).await;
    client.type_line(&terminal.id, "'after' + '-stop'").await;
    // A loop that ignored Ctrl+C prints on, and its output keeps the wait from ever timing out.
    tokio::time::timeout(TIMEOUT, client.wait_for_text(&terminal.id, "after-stop"))
        .await
        .expect("the loop stopped and the prompt came back");
    core.stop().await;
}

#[tokio::test]
async fn output_is_coalesced_under_a_flood() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let session = client.session(&make_dir(folders.path(), "flood")).await;
    let terminal = client.create(&session).await;
    client.attach(&terminal.id).await;
    client.type_line(&terminal.id, "'ready' + '-now'").await;
    client.wait_for_text(&terminal.id, "ready-now").await;
    client.drain(Duration::from_millis(300)).await;

    let before = client.output_events.get(&terminal.id).map_or(0, Vec::len);
    let started = Instant::now();
    client
        .type_line(
            &terminal.id,
            "1..20000 | ForEach-Object { \"line $_\" }; 'flood' + '-done'",
        )
        .await;
    client.wait_for_text(&terminal.id, "flood-done").await;
    let seconds = started.elapsed().as_secs_f64();
    let events = client.output_events[&terminal.id].len() - before;
    assert!(
        (events as f64) / seconds.max(1.0) < 300.0,
        "{events} output events in {seconds:.2} s"
    );
    let screen = client.screen(&terminal.id);
    let lines: HashSet<&str> = screen.lines().map(str::trim).collect();
    let missing: Vec<u32> = (1..=20_000)
        .filter(|n| !lines.contains(format!("line {n}").as_str()))
        .collect();
    assert!(missing.is_empty(), "missing lines: {missing:?}");
    core.stop().await;
}

#[tokio::test]
async fn a_split_utf8_character_arrives_whole() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let session = client.session(&make_dir(folders.path(), "utf8")).await;
    let terminal = client.create(&session).await;
    client.attach(&terminal.id).await;
    // Enough three- and four-byte characters that reads end inside one of them.
    client
        .type_line(
            &terminal.id,
            "1..400 | ForEach-Object { [string]::new([char]0x4E2D, 20) + [char]::ConvertFromUtf32(0x1F600) + 'é' }; 'utf8' + '-done'",
        )
        .await;
    client.wait_for_text(&terminal.id, "utf8-done").await;
    let screen = client.screen(&terminal.id);
    assert!(!screen.contains('\u{FFFD}'), "a character was cut");
    let whole = format!("{}😀é", "中".repeat(20));
    let lines = screen.lines().filter(|line| line.trim() == whole).count();
    assert_eq!(lines, 400);
    core.stop().await;
}

#[tokio::test]
async fn closing_a_terminal_kills_what_it_started() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let session = client.session(&make_dir(folders.path(), "ping")).await;
    let terminal = client.create(&session).await;
    client.attach(&terminal.id).await;
    client
        .type_line(
            &terminal.id,
            "$p = Start-Process ping -ArgumentList '-t','127.0.0.1' -NoNewWindow -PassThru; 'ping-pid=' + $p.Id",
        )
        .await;
    client
        .wait_until("the ping's pid", |client| {
            number_after(&client.screen(&terminal.id), "ping-pid=").is_some()
        })
        .await;
    let pid = number_after(&client.screen(&terminal.id), "ping-pid=").unwrap();
    assert!(running(pid));

    client.close(&terminal.id).await;
    let closed = Instant::now();
    while running(pid) {
        assert!(closed.elapsed() < TIMEOUT, "the ping outlived its terminal");
        feresa_testing::look_again().await;
    }
    client
        .wait_until("terminal.removed", |client| {
            client.removed.contains(&terminal.id)
        })
        .await;
    let listed = client
        .call::<TerminalList>(TerminalListParams {
            session_id: session.id.clone(),
        })
        .await
        .unwrap();
    assert!(listed.is_empty());
    let log = core
        .dir
        .path()
        .join("terminals")
        .join(format!("{}.log", terminal.id.0));
    assert!(!log.exists());
    core.stop().await;
}

#[tokio::test]
async fn a_terminal_comes_back_after_a_restart_with_its_scrollback() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let session = client.session(&make_dir(folders.path(), "keep")).await;
    let terminal = client.create(&session).await;
    client.attach(&terminal.id).await;
    client
        .type_line(&terminal.id, "'before' + '-restart'")
        .await;
    client.wait_for_text(&terminal.id, "before-restart").await;
    drop(client);
    let dir = core.stop().await;
    let log = dir
        .path()
        .join("terminals")
        .join(format!("{}.log", terminal.id.0));
    assert!(log.exists());

    let core = TestCore::start_in(dir).await;
    let mut client = core.client().await;
    let listed = client
        .call::<TerminalList>(TerminalListParams {
            session_id: session.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, terminal.id);
    assert_eq!(listed[0].title, "Terminal");
    assert_eq!(listed[0].status, TerminalStatus::Exited);

    let attach = client.attach(&terminal.id).await;
    assert!(plain(&attach.scrollback).contains("before-restart"));
    assert_eq!(attach.terminal.status, TerminalStatus::Running);
    client.type_line(&terminal.id, "'after' + '-restart'").await;
    client.wait_for_text(&terminal.id, "after-restart").await;
    core.stop().await;
}

#[tokio::test]
async fn typing_into_an_exited_terminal_starts_a_fresh_shell() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let session = client.session(&make_dir(folders.path(), "again")).await;
    let terminal = client.create(&session).await;
    client.attach(&terminal.id).await;
    client.type_line(&terminal.id, "exit 3").await;
    let exited = client
        .wait_for_status(&terminal.id, TerminalStatus::Exited)
        .await;
    assert_eq!(exited.exit_code, Some(3));

    client.type_line(&terminal.id, "'fresh' + '-shell'").await;
    let running = client
        .wait_for_status(&terminal.id, TerminalStatus::Running)
        .await;
    assert_eq!(running.exit_code, None);
    client.wait_for_text(&terminal.id, "fresh-shell").await;
    core.stop().await;
}

#[tokio::test]
async fn only_attached_connections_get_output() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut attached = core.client().await;
    let mut other = core.client().await;
    let session = attached
        .session(&make_dir(folders.path(), "attached"))
        .await;
    let terminal = attached.create(&session).await;
    attached.attach(&terminal.id).await;
    attached.type_line(&terminal.id, "'first' + '-line'").await;
    attached.wait_for_text(&terminal.id, "first-line").await;

    other.drain(Duration::from_millis(300)).await;
    assert!(other.output.is_empty(), "{:?}", other.output);
    assert!(other.changed.iter().any(|t| t.id == terminal.id));

    attached
        .call::<TerminalDetach>(TerminalDetachParams {
            terminal_id: terminal.id.clone(),
        })
        .await
        .unwrap();
    attached.drain(Duration::from_millis(300)).await;
    let seen = attached.output[&terminal.id].len();
    attached.type_line(&terminal.id, "'second' + '-line'").await;
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let attach = other.attach(&terminal.id).await;
        if plain(&attach.scrollback).contains("second-line") {
            break;
        }
        assert!(Instant::now() < deadline, "{:?}", attach.scrollback);
        feresa_testing::look_again().await;
    }
    attached.drain(Duration::from_millis(300)).await;
    assert_eq!(attached.output[&terminal.id].len(), seen);
    core.stop().await;
}

/// Starts a ping from the terminal's shell and returns its process id.
async fn start_ping(client: &mut Client, id: &TerminalId) -> u32 {
    client
        .type_line(
            id,
            "$p = Start-Process ping -ArgumentList '-t','127.0.0.1' -NoNewWindow -PassThru; 'ping-pid=' + $p.Id",
        )
        .await;
    client
        .wait_until("the ping's pid", |client| {
            number_after(&client.screen(id), "ping-pid=").is_some()
        })
        .await;
    let pid = number_after(&client.screen(id), "ping-pid=").unwrap();
    assert!(running(pid));
    pid
}

#[tokio::test]
async fn removing_a_project_closes_its_terminals() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let session = client.session(&make_dir(folders.path(), "project")).await;
    let terminal = client.create(&session).await;
    client.attach(&terminal.id).await;
    let pid = start_ping(&mut client, &terminal.id).await;

    client
        .call::<ProjectRemove>(ProjectRemoveParams {
            project_id: session.project_id.clone(),
            agreed: None,
        })
        .await
        .unwrap();
    feresa_testing::until("the end of the project's ping", || !running(pid)).await;
    client
        .wait_until("terminal.removed", |client| {
            client.removed.contains(&terminal.id)
        })
        .await;
    let log = core
        .dir
        .path()
        .join("terminals")
        .join(format!("{}.log", terminal.id.0));
    assert!(!log.exists());
    core.stop().await;
}

fn git(folder: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

#[tokio::test]
async fn deleting_a_worktree_session_ends_its_terminals_before_the_folder_goes() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let repo = make_dir(folders.path(), "app");
    git(&repo, &["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
    let project = client
        .call::<ProjectAdd>(ProjectAddParams {
            path: repo.to_str().unwrap().into(),
        })
        .await
        .unwrap();
    let session = client
        .call::<SessionCreate>(SessionCreateParams {
            project_id: project.id,
            title: None,
            worktree: true,
            from: None,
            more_issues: Vec::new(),
        })
        .await
        .unwrap();
    let workdir = PathBuf::from(&session.workdir);
    // The shell and the ping both work in the worktree's folder.
    let terminal = client.create(&session).await;
    client.attach(&terminal.id).await;
    let pid = start_ping(&mut client, &terminal.id).await;

    client
        .call::<SessionDelete>(SessionDeleteParams {
            session_id: session.id.clone(),
            delete_branch: true,
            force: true,
            agreed: None,
        })
        .await
        .unwrap();
    assert!(!workdir.exists());
    feresa_testing::until("the end of the session's ping", || !running(pid)).await;
    core.stop().await;
}

/// The numbers printed on lines of their own.
fn numbers(text: &str) -> Vec<u64> {
    plain(text)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()))
        .map(|line| line.parse().unwrap())
        .collect()
}

/// Ctrl+C, then waits for the prompt: typing that comes sooner is thrown away with it.
async fn interrupt(client: &mut Client, id: &TerminalId) {
    let prompts = client.screen(id).matches("PS ").count();
    client
        .call::<TerminalInput>(TerminalInputParams {
            terminal_id: id.clone(),
            data: "\x03".into(),
        })
        .await
        .unwrap();
    client
        .wait_until("the prompt after Ctrl+C", |client| {
            client.screen(id).matches("PS ").count() > prompts
        })
        .await;
}

async fn attach_plain(client: &mut Client, id: &TerminalId) -> TerminalAttach {
    client
        .call::<AttachTerminal>(TerminalAttachParams {
            terminal_id: id.clone(),
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn a_terminal_survives_the_core_with_continuous_output() {
    let host = LocalHost::new(None);
    let core = TestCore::start_on(feresa_testing::tempdir().unwrap(), &host).await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let session = client.session(&make_dir(folders.path(), "count")).await;
    let terminal = client.create(&session).await;
    client.attach(&terminal.id).await;
    client
        .type_line(&terminal.id, "for ($i=0;;$i++){ $i; Start-Sleep -m 50 }")
        .await;
    client
        .wait_until("counting", |client| {
            numbers(client.raw(&terminal.id)).contains(&10)
        })
        .await;
    drop(client);
    let dir = core.hand_over().await;

    let core = TestCore::start_on(dir, &host).await;
    let mut client = core.client().await;
    let attach = attach_plain(&mut client, &terminal.id).await;
    assert_eq!(attach.terminal.status, TerminalStatus::Running);
    let seen = numbers(&attach.scrollback);
    let last_before = *seen.iter().max().unwrap();
    client
        .wait_until("counting on", |client| {
            numbers(client.raw(&terminal.id)).contains(&(last_before + 20))
        })
        .await;
    let all = numbers(&(attach.scrollback.clone() + client.raw(&terminal.id)));
    let max = *all.iter().max().unwrap();
    let missing: Vec<u64> = (0..=max).filter(|n| !all.contains(n)).collect();
    assert!(missing.is_empty(), "missing across the swap: {missing:?}");

    // The new core's Ctrl+C, typing and resize reach the shell.
    interrupt(&mut client, &terminal.id).await;
    client.type_line(&terminal.id, "'after' + '-swap'").await;
    client.wait_for_text(&terminal.id, "after-swap").await;
    let before = client.raw(&terminal.id).len();
    client
        .call::<TerminalResize>(TerminalResizeParams {
            terminal_id: terminal.id.clone(),
            cols: 123,
            rows: 30,
        })
        .await
        .unwrap();
    // The console paints its screen again from the top, down to the empty prompt. Typing goes in
    // after that, not while the console and the shell still take the new size.
    client
        .wait_until("the screen at the new size", |client| {
            let painted = client.raw(&terminal.id)[before..].rsplit_once("\x1b[H");
            painted.is_some_and(|(_, screen)| plain(screen).trim_end().ends_with('>'))
        })
        .await;
    client
        .type_line(&terminal.id, "'cols=' + [Console]::WindowWidth")
        .await;
    client
        .wait_until("the new width", |client| {
            number_after(&client.screen(&terminal.id), "cols=").is_some()
        })
        .await;
    assert_eq!(
        number_after(&client.screen(&terminal.id), "cols="),
        Some(123)
    );
    core.stop().await;
    host.shutdown().await;
}

#[tokio::test]
async fn a_flood_during_reattach_loses_and_doubles_nothing() {
    let host = LocalHost::new(None);
    let core = TestCore::start_on(feresa_testing::tempdir().unwrap(), &host).await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let session = client.session(&make_dir(folders.path(), "flood")).await;
    let terminal = client.create(&session).await;
    client.attach(&terminal.id).await;
    client
        .type_line(
            &terminal.id,
            "1..20000 | ForEach-Object { \"$_\" }; 'flood' + '-done'",
        )
        .await;
    client
        .wait_until("the flood under way", |client| {
            numbers(client.raw(&terminal.id)).contains(&2000)
        })
        .await;
    drop(client);
    let dir = core.hand_over().await;

    let core = TestCore::start_on(dir, &host).await;
    let mut client = core.client().await;
    let attach = attach_plain(&mut client, &terminal.id).await;
    client.wait_for_text(&terminal.id, "flood-done").await;
    // The console repaints one screen in place after the nudge, so one run of at most a
    // screen of lines shows a second time in the raw stream; nothing else may.
    let mut shown = Vec::new();
    let mut again = Vec::new();
    let mut repaints = 0;
    for n in numbers(&(attach.scrollback.clone() + client.raw(&terminal.id))) {
        if shown.last().is_none_or(|last| n > *last) {
            shown.push(n);
        } else {
            if again.last().is_none_or(|last| n != *last + 1) {
                repaints += 1;
            }
            again.push(n);
        }
    }
    let expected: Vec<u64> = (1..=20_000).collect();
    assert!(shown == expected, "lost or out of order: {shown:?}");
    assert!(
        repaints <= 1 && again.len() <= 40,
        "doubled beyond one screen's repaint: {again:?}"
    );
    core.stop().await;
    host.shutdown().await;
}

#[tokio::test]
async fn a_shell_that_exited_in_the_gap_shows_exited() {
    let host = LocalHost::new(None);
    let core = TestCore::start_on(feresa_testing::tempdir().unwrap(), &host).await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let session = client.session(&make_dir(folders.path(), "gap")).await;
    let terminal = client.create(&session).await;
    client.attach(&terminal.id).await;
    client
        .type_line(&terminal.id, "Start-Sleep -Milliseconds 1500; exit 7")
        .await;
    client.drain(Duration::from_millis(200)).await;
    drop(client);
    let dir = core.hand_over().await;
    let deadline = Instant::now() + TIMEOUT;
    while host.children().iter().any(|info| info.alive) {
        assert!(Instant::now() < deadline, "the shell did not exit");
        feresa_testing::look_again().await;
    }

    let core = TestCore::start_on(dir, &host).await;
    let mut client = core.client().await;
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let listed = client
            .call::<TerminalList>(TerminalListParams {
                session_id: session.id.clone(),
            })
            .await
            .unwrap();
        if listed[0].status == TerminalStatus::Exited {
            assert_eq!(listed[0].exit_code, Some(7));
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the terminal never showed Exited"
        );
        feresa_testing::look_again().await;
    }
    // Saved through its exit, the host forgets the shell.
    let deadline = Instant::now() + TIMEOUT;
    while !host.children().is_empty() {
        assert!(Instant::now() < deadline, "the host kept the exited shell");
        feresa_testing::look_again().await;
    }
    core.stop().await;
    host.shutdown().await;
}

#[tokio::test]
async fn a_format_1_log_still_loads() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let session = client.session(&make_dir(folders.path(), "old log")).await;
    let terminal = client.create(&session).await;
    drop(client);
    let dir = core.stop().await;
    let log = dir
        .path()
        .join("terminals")
        .join(format!("{}.log", terminal.id.0));
    std::fs::create_dir_all(log.parent().unwrap()).unwrap();
    std::fs::write(&log, "an older core's text\r\n").unwrap();

    let core = TestCore::start_in(dir).await;
    let mut client = core.client().await;
    let attach = client.attach(&terminal.id).await;
    assert!(attach.scrollback.starts_with("an older core's text\r\n"));
    client.type_line(&terminal.id, "'new' + '-text'").await;
    client.wait_for_text(&terminal.id, "new-text").await;
    let dir = core.stop().await;
    let written = std::fs::read(
        dir.path()
            .join("terminals")
            .join(format!("{}.log", terminal.id.0)),
    )
    .unwrap();
    assert!(written.starts_with(b"\x01feresa-log 2 "));
}

#[tokio::test]
async fn the_redraw_nudge_resizes_after_reattach() {
    let host = LocalHost::new(None);
    let core = TestCore::start_on(feresa_testing::tempdir().unwrap(), &host).await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let session = client.session(&make_dir(folders.path(), "nudge")).await;
    let terminal = client.create(&session).await;
    client.attach(&terminal.id).await;
    client.type_line(&terminal.id, "'marker' + '-shown'").await;
    client.wait_for_text(&terminal.id, "marker-shown").await;
    client.drain(Duration::from_millis(500)).await;
    drop(client);
    let dir = core.hand_over().await;

    // Everything was saved, so the only output after the swap is the console's repaint of the
    // screen, which shows the marker again.
    let core = TestCore::start_on(dir, &host).await;
    let mut client = core.client().await;
    let attach = attach_plain(&mut client, &terminal.id).await;
    let scrollback = attach.scrollback.clone();
    client
        .wait_until("the screen repainted", |client| {
            let all =
                scrollback.clone() + client.output.get(&terminal.id).map_or("", String::as_str);
            plain(&all).matches("marker-shown").count() >= 2
        })
        .await;
    core.stop().await;
    host.shutdown().await;
}
