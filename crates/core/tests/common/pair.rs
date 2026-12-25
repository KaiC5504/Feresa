//! Cores on one network inside the test, as the owner's PC and laptop.

#![allow(dead_code, reason = "each test binary uses a part of it")]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use feresa_core::{Core, CoreConfig, RunningCore, Stop, base_router, start};
use feresa_link::Links;
use feresa_link::net::Bind;
use feresa_protocol::*;
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

/// For a machine at its limit: nothing waits this long otherwise.
const TIMEOUT: Duration = Duration::from_secs(120);

/// One of the owner's devices: a core on a data folder of its own, and a window on it.
pub struct Device {
    dir: feresa_testing::TempDir,
    links: Arc<dyn Links>,
    setup: Setup,
    running: Option<RunningCore>,
    pub client: Client,
}

/// What else a test sets in the config, at each start.
pub type Setup = Arc<dyn Fn(&mut CoreConfig) + Send + Sync>;

impl Device {
    pub async fn start(links: Arc<dyn Links>, name: &str) -> Device {
        Device::start_with(links, name, Arc::new(|_| ())).await
    }

    pub async fn start_with(links: Arc<dyn Links>, name: &str, setup: Setup) -> Device {
        let dir = feresa_testing::tempdir().unwrap();
        let config = config(&dir, links.clone(), &setup);
        let running = start(config, base_router()).await.unwrap();
        let mut client = Client::connect(&running).await;
        client.rename(None, name).await.unwrap();
        Device {
            dir,
            links,
            setup,
            running: Some(running),
            client,
        }
    }

    pub fn core(&self) -> &Arc<Core> {
        &self.running.as_ref().expect("the core runs").core
    }

    pub fn data_dir(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    pub async fn stop(&mut self, how: Stop) {
        self.running.take().expect("the core runs").stop(how).await;
    }

    /// Runs the core again on the same data folder.
    pub async fn start_again(&mut self) {
        let config = config(&self.dir, self.links.clone(), &self.setup);
        let running = start(config, base_router()).await.unwrap();
        self.client = Client::connect(&running).await;
        self.running = Some(running);
    }

    /// A window of its own.
    pub async fn window(&self) -> Client {
        Client::connect(self.running.as_ref().expect("the core runs")).await
    }

    /// A window of its own on the sessions of a device it is paired with.
    pub async fn window_on(&self, to: &DeviceId) -> Client {
        let mut client = self.dial(to).await;
        client.hello().await;
        client
    }

    /// As `window_on`, before anything is asked over it.
    pub async fn dial(&self, to: &DeviceId) -> Client {
        let running = self.running.as_ref().expect("the core runs");
        Client::dial(running, &format!("/device/{}", to.0)).await
    }

    /// A window of its own on the screen of a device, or one that asks to set it up with `more`.
    pub async fn screen_of(&self, to: &DeviceId, more: &str) -> Client {
        let running = self.running.as_ref().expect("the core runs");
        Client::dial(running, &format!("/screen/{}{more}", to.0)).await
    }

    /// The one device it is paired with.
    pub async fn paired_with(&mut self) -> feresa_protocol::Device {
        let mut devices = self.client.devices().await.devices;
        assert_eq!(devices.len(), 1, "{devices:?}");
        devices.remove(0)
    }
}

fn config(dir: &feresa_testing::TempDir, links: Arc<dyn Links>, setup: &Setup) -> CoreConfig {
    let mut config = CoreConfig::new(dir.path().join("data"), true);
    config.links = Some(links);
    config.link_bind = Bind::Loopback;
    setup(&mut config);
    config
}

/// Has `a` pick `b`, up to where both show the digits.
pub async fn show_digits(a: &mut Device, b: &mut Device) -> [PairConfirm; 2] {
    b.client.call::<DevicePairStart>(Empty {}).await.unwrap();
    a.client.call::<DevicePairStart>(Empty {}).await.unwrap();
    let device_id = a.client.until_found().await.id;
    a.client.pick(device_id).await.unwrap();
    [
        a.client.until_confirm().await,
        b.client.until_confirm().await,
    ]
}

/// Pairs the two, which are both online afterwards.
pub async fn pair(a: &mut Device, b: &mut Device) {
    show_digits(a, b).await;
    for device in [&mut *a, &mut *b] {
        device.client.confirm(true).await.unwrap();
    }
    for device in [a, b] {
        device.client.until_online(true).await;
    }
}

pub struct Client {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
    /// Every event so far, with its name.
    pub heard: Vec<(String, serde_json::Value)>,
}

impl Client {
    pub async fn connect(running: &RunningCore) -> Client {
        let mut client = Client::dial(running, "/").await;
        client.hello().await;
        client
    }

    async fn dial(running: &RunningCore, path: &str) -> Client {
        let mut request = format!("ws://127.0.0.1:{}{path}", running.port)
            .into_client_request()
            .unwrap();
        let protocols = format!("feresa.v1, feresa.token.{}", running.token);
        request.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_str(&protocols).unwrap(),
        );
        let (ws, _) = connect_async(request).await.unwrap();
        Client {
            ws,
            next_id: 1,
            heard: Vec::new(),
        }
    }

    async fn hello(&mut self) {
        self.call::<Hello>(HelloParams {
            protocol_version: PROTOCOL_VERSION,
            client: "device tests".into(),
        })
        .await
        .unwrap();
    }

    /// The code and the reason the core closes this connection with.
    pub async fn until_closed(&mut self) -> (u16, String) {
        loop {
            let message = tokio::time::timeout(TIMEOUT, self.ws.next()).await;
            match message.expect("the connection stayed open") {
                Some(Ok(Message::Close(Some(close)))) => {
                    return (close.code.into(), close.reason.to_string());
                }
                Some(Ok(_)) => {}
                ended => panic!("no reason came: {ended:?}"),
            }
        }
    }

    pub async fn say(&mut self, text: &str) {
        self.ws.send(Message::text(text)).await.unwrap();
    }

    /// The next text or bytes, as they came.
    pub async fn hear(&mut self) -> Message {
        loop {
            let message = tokio::time::timeout(TIMEOUT, self.ws.next()).await;
            let message = message.expect("timed out").expect("closed").unwrap();
            if message.is_text() || message.is_binary() {
                return message;
            }
        }
    }

    pub async fn call<M: Method>(&mut self, params: M::Params) -> Result<M::Result, RpcError> {
        let id = self.ask::<M>(params).await;
        loop {
            match self.read_frame().await {
                ServerFrame::Result { id: got, result } if got == id => {
                    return Ok(serde_json::from_value(result).unwrap());
                }
                ServerFrame::Error { id: got, error } if got == id => return Err(error),
                // Events, and answers to what was asked without waiting.
                _ => {}
            }
        }
    }

    /// Asks without waiting for the answer.
    pub async fn ask<M: Method>(&mut self, params: M::Params) -> u64 {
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

    pub async fn read_frame(&mut self) -> ServerFrame {
        loop {
            let message = tokio::time::timeout(TIMEOUT, self.ws.next())
                .await
                .expect("timed out waiting for a frame")
                .expect("the connection closed")
                .expect("reading a frame failed");
            if let Message::Text(text) = message {
                let frame = serde_json::from_str(&text).unwrap();
                if let ServerFrame::Event { event, data } = &frame {
                    self.heard.push((event.clone(), data.clone()));
                }
                return frame;
            }
        }
    }

    /// Opens pairing over a real link, which a busy machine may not open in the time it gets. The
    /// answer then says to try again, as this does.
    #[allow(
        dead_code,
        reason = "not every test file that shares this uses a real link"
    )]
    pub async fn pairing_opened(&mut self) -> Devices {
        for _ in 0..10 {
            match self.call::<DevicePairStart>(Empty {}).await {
                Err(err) if err.code == ErrorCode::Unavailable => {}
                opened => return opened.unwrap(),
            }
        }
        panic!("the link never opened");
    }

    pub async fn devices(&mut self) -> Devices {
        self.call::<DeviceList>(Empty {}).await.unwrap()
    }

    /// The devices once `wanted` is true of them, hearing of each change by its event.
    pub async fn until(&mut self, wanted: impl Fn(&Devices) -> bool) -> Devices {
        let before = self.heard.len();
        let mut devices = self.devices().await;
        // The core can tell of a change ahead of an answer it made without it.
        let mut meanwhile = self.heard[before..].iter().rev();
        if let Some((_, data)) = meanwhile.find(|(name, _)| name == OnDevicesChanged::NAME) {
            devices = serde_json::from_value(data.clone()).unwrap();
        }
        if wanted(&devices) {
            return devices;
        }
        self.until_told(wanted).await
    }

    /// As `until`, for a change that is still to come.
    pub async fn until_told(&mut self, wanted: impl Fn(&Devices) -> bool) -> Devices {
        loop {
            if let ServerFrame::Event { event, data } = self.read_frame().await
                && event == OnDevicesChanged::NAME
            {
                let devices = serde_json::from_value(data).unwrap();
                if wanted(&devices) {
                    return devices;
                }
            }
        }
    }

    /// The next event of the kind that is as `wanted`.
    pub async fn until_event<E: EventKind>(
        &mut self,
        wanted: impl Fn(&E::Data) -> bool,
    ) -> E::Data {
        loop {
            if let ServerFrame::Event { event, data } = self.read_frame().await
                && event == E::NAME
            {
                let data = serde_json::from_value(data).unwrap();
                if wanted(&data) {
                    return data;
                }
            }
        }
    }

    pub async fn until_online(&mut self, online: bool) -> feresa_protocol::Device {
        let is = |it: &Devices| it.devices.iter().any(|device| device.online == online);
        self.until(is).await.devices.remove(0)
    }

    /// The first device found while pairing is open.
    pub async fn until_found(&mut self) -> FoundDevice {
        let found = |it: &Devices| it.pairing.as_ref().and_then(|it| it.found.first().cloned());
        found(&self.until(|it| found(it).is_some()).await).unwrap()
    }

    pub async fn pick(&mut self, device_id: DeviceId) -> Result<Empty, RpcError> {
        self.call::<DevicePairPick>(DevicePairPickParams { device_id })
            .await
    }

    pub async fn until_confirm(&mut self) -> PairConfirm {
        let confirm = |it: &Devices| it.pairing.as_ref().and_then(|it| it.confirm.clone());
        confirm(&self.until(|it| confirm(it).is_some()).await).unwrap()
    }

    /// Why the pairing failed, once it has.
    pub async fn until_failed(&mut self) -> String {
        let failed = |it: &Devices| it.pairing.as_ref().and_then(|it| it.failed.clone());
        failed(&self.until(|it| failed(it).is_some()).await).unwrap()
    }

    pub async fn confirm(&mut self, same: bool) -> Result<Empty, RpcError> {
        self.call::<DevicePairConfirm>(DevicePairConfirmParams { same })
            .await
    }

    pub async fn rename(&mut self, id: Option<&DeviceId>, name: &str) -> Result<Empty, RpcError> {
        self.call::<DeviceRename>(DeviceRenameParams {
            device_id: id.cloned(),
            name: name.into(),
        })
        .await
    }
}
