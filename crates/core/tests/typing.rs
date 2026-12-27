//! Typing in a terminal while a chat's command fills the CPU, over a real core and shell.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use feresa_agents::host::LocalHost;
use feresa_agents::{ClaudeDriver, find_claude};
use feresa_core::{CoreConfig, StartError, Stop, base_router, start};
use feresa_protocol::*;
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, NORMAL_PRIORITY_CLASS, SetPriorityClass, SetProcessAffinityMask,
};

const TIMEOUT: Duration = Duration::from_secs(60);
/// Two threads of the PC, so that the check leaves the others alone.
const THREADS: usize = 0b11;
const LOOPS: usize = 4;
const KEYS: usize = 60;
const WORST: Duration = Duration::from_millis(100);

struct Client {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
    screen: String,
}

impl Client {
    async fn connect(port: u16, token: &str) -> Client {
        let mut request = format!("ws://127.0.0.1:{port}/")
            .into_client_request()
            .unwrap();
        request.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_str(&format!("feresa.v1, feresa.token.{token}")).unwrap(),
        );
        let (ws, _) = connect_async(request).await.unwrap();
        let mut client = Client {
            ws,
            next_id: 1,
            screen: String::new(),
        };
        let hello = HelloParams {
            protocol_version: PROTOCOL_VERSION,
            client: "typing tests".into(),
        };
        client.call::<Hello>(hello).await;
        client
    }

    async fn send<M: Method>(&mut self, params: M::Params) -> u64 {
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
        id
    }

    async fn call<M: Method>(&mut self, params: M::Params) -> M::Result {
        let id = self.send::<M>(params).await;
        loop {
            match self.next(TIMEOUT).await.expect("no reply in time") {
                ServerFrame::Result { id: got, result } if got == id => {
                    return serde_json::from_value(result).unwrap();
                }
                ServerFrame::Error { error, .. } => panic!("{error:?}"),
                _ => {}
            }
        }
    }

    async fn next(&mut self, within: Duration) -> Option<ServerFrame> {
        loop {
            let message = tokio::time::timeout(within, self.ws.next()).await.ok()?;
            if let Message::Text(text) = message.unwrap().unwrap() {
                let frame = serde_json::from_str(&text).unwrap();
                if let ServerFrame::Event { event, data } = &frame
                    && event == "terminal.output"
                {
                    self.screen.push_str(data["data"].as_str().unwrap());
                }
                return Some(frame);
            }
        }
    }

    async fn type_in(&mut self, id: &TerminalId, data: &str) {
        let input = TerminalInputParams {
            terminal_id: id.clone(),
            data: data.into(),
        };
        self.send::<TerminalInput>(input).await;
    }

    async fn wait_for_output(&mut self, what: &str) {
        let end = Instant::now() + TIMEOUT;
        while !self.screen.contains(what) {
            let left = end.saturating_duration_since(Instant::now());
            assert!(self.next(left).await.is_some(), "never came: {what}");
        }
    }

    async fn until_quiet(&mut self) {
        while self.next(Duration::from_millis(40)).await.is_some() {}
    }
}

/// Without the lowering of a chat's commands the worst key takes most of a second. Run from a
/// chat of an installed Feresa this proves nothing: that one lowers the loops itself.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement: other tests beside it would count too"]
async fn a_typed_key_shows_at_once_while_a_chat_fills_the_cpu() {
    // May build it, for which two threads are slow.
    let fake = common::fake_claude();
    // SAFETY: the handle of the process itself is always valid.
    let set = unsafe {
        SetProcessAffinityMask(GetCurrentProcess(), THREADS) != 0
            && SetPriorityClass(GetCurrentProcess(), NORMAL_PRIORITY_CLASS) != 0
    };
    assert!(set, "{}", std::io::Error::last_os_error());
    let install = find_claude(Some(fake)).await.unwrap();
    let dir = feresa_testing::tempdir().unwrap();
    let folder = feresa_testing::tempdir().unwrap();
    let host = LocalHost::new(None);
    let mut config = CoreConfig::new(dir.path().to_path_buf(), true);
    config.host = Some(host.clone());
    config
        .drivers
        .register(Arc::new(ClaudeDriver { install, host }));
    let running = match start(config, base_router()).await {
        Ok(running) => running,
        Err(StartError::AlreadyRunning) => panic!("a core is already running there"),
        Err(StartError::Other(err)) => panic!("the core failed to start: {err:#}"),
    };
    let mut client = Client::connect(running.port, &running.token).await;
    let path = folder.path().to_str().unwrap().into();
    let project = client.call::<ProjectAdd>(ProjectAddParams { path }).await;
    let session = client
        .call::<SessionCreate>(SessionCreateParams {
            project_id: project.id,
            title: None,
            worktree: false,
            from: None,
            more_issues: Vec::new(),
        })
        .await;
    let session_id = session.id.clone();
    let terminal = client
        .call::<TerminalCreate>(TerminalCreateParams {
            session_id,
            host: None,
            run: None,
        })
        .await
        .id;
    let terminal_id = terminal.clone();
    client
        .call::<AttachTerminal>(TerminalAttachParams { terminal_id })
        .await;
    // A Feresa this runs in has lowered the shell and its console, as a command of the chat there.
    let raise = format!(
        "Get-CimInstance Win32_Process -Filter ParentProcessId={} | \
         ForEach-Object {{ (Get-Process -Id $_.ProcessId).PriorityClass = 'Normal' }}; 'rai' + 'sed'\r",
        std::process::id()
    );
    client.type_in(&terminal, &raise).await;
    client.wait_for_output("raised").await;

    let thread = client
        .call::<ThreadCreate>(ThreadCreateParams {
            session_id: session.id,
            agent: AgentKind::Claude,
        })
        .await
        .id;
    let one = "start /b cmd /d /c for /L %i in (0,0,1) do @rem";
    client
        .call::<ThreadSend>(ThreadSendParams {
            thread_id: thread.clone(),
            text: format!("start {} & ping -n 600 127.0.0.1", [one; LOOPS].join(" & ")),
            images: vec![],
            mentions: vec![],
            attachments: vec![],
        })
        .await;
    loop {
        let thread_id = thread.clone();
        let now = client
            .call::<ProgramsList>(ProgramsListParams { thread_id })
            .await;
        // Each loop, and what waits beside them.
        if now.programs.iter().any(|it| it.inside.len() > LOOPS) {
            break;
        }
        feresa_testing::look_again().await;
    }

    let mut took = Vec::new();
    for _ in 0..KEYS {
        client.until_quiet().await;
        let before = client.screen.len();
        let typed = Instant::now();
        client.type_in(&terminal, "a").await;
        while client.screen.len() == before {
            client.next(TIMEOUT).await.expect("the key never showed");
        }
        took.push(typed.elapsed());
    }
    running.stop(Stop::Quit).await;
    took.sort();
    let (median, worst) = (took[KEYS / 2], took[KEYS - 1]);
    println!("a key showed after {median:.0?} at the median and {worst:.0?} at worst");
    assert!(worst <= WORST, "{took:.0?}");
}
