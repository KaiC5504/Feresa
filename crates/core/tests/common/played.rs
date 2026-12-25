//! Pairs of cores, and a device the test plays by hand where the other one does not behave.

#![allow(dead_code, reason = "each test binary uses a part of it")]

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feresa_core::moves::wire::{self, Announced, Note, Part, Prepare, ProjectMarks};
use feresa_core::moves::work::Work;
use feresa_core::store::moves::{self, MoveRow, MoveState};
use feresa_link::memory::Network;
use feresa_link::pairing::{Side, confirm, exchange};
use feresa_link::{
    Incoming, LINK_VERSION, Link, LinkEvent, Links, PeerId, PeerTarget, Started, Stream, frame,
};
use feresa_protocol::*;
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use tokio::io::{DuplexStream, split};
use tokio::sync::mpsc;
use tokio::time::timeout;

use crate::pair::{Device, pair};

pub const TIMEOUT: Duration = Duration::from_secs(60);

pub async fn two() -> (Arc<Network>, Device, Device) {
    let network = Network::new();
    let pc = Device::start(network.clone(), "PC").await;
    let laptop = Device::start(network.clone(), "Laptop").await;
    (network, pc, laptop)
}

pub async fn two_paired() -> (Arc<Network>, Device, Device) {
    let (network, mut pc, mut laptop) = two().await;
    pair(&mut pc, &mut laptop).await;
    (network, pc, laptop)
}

pub fn peer(id: &DeviceId) -> PeerId {
    id.0.parse().unwrap()
}

/// A network whose link also hands over what the test slips in, as a real one hands over what
/// had arrived before a connection closed.
pub struct Tapped {
    pub network: Arc<Network>,
    tap: Mutex<Option<mpsc::Sender<LinkEvent>>>,
}

impl Tapped {
    pub fn new() -> Arc<Tapped> {
        Arc::new(Tapped {
            network: Network::new(),
            tap: Mutex::default(),
        })
    }

    /// A stream from that device that no unpairing or closing breaks; the end the device holds.
    pub async fn slip_in(&self, from: &DeviceId) -> Stream {
        let (ours, theirs) = tokio::io::duplex(64 << 10);
        let tap = self.tap.lock().unwrap().clone().expect("the link is open");
        let incoming = Incoming::Stream {
            from: peer(from),
            stream: stream(theirs),
        };
        let slipped = tap.send(LinkEvent::Incoming(incoming)).await;
        slipped.expect("the core listens");
        stream(ours)
    }
}

fn stream(pipe: DuplexStream) -> Stream {
    let (recv, send) = split(pipe);
    Stream {
        send: Box::new(send),
        recv: Box::new(recv),
    }
}

impl Links for Tapped {
    fn start(&self, key: [u8; 32], name: String) -> BoxFuture<'static, io::Result<Started>> {
        let (events, listened) = mpsc::channel(64);
        *self.tap.lock().unwrap() = Some(events.clone());
        let starting = self.network.start(key, name);
        Box::pin(async move {
            let (link, mut real) = starting.await?;
            tokio::spawn(async move {
                while let Some(event) = real.recv().await {
                    let _ = events.send(event).await;
                }
            });
            Ok((link, listened))
        })
    }
}

/// A device the test plays by hand.
pub struct Played {
    pub link: Arc<dyn Link>,
    pub events: mpsc::Receiver<LinkEvent>,
}

impl Played {
    pub async fn start(network: &Network, key: u8) -> Played {
        Played::start_as(network, [key; 32]).await
    }

    pub async fn start_as(network: &Network, key: [u8; 32]) -> Played {
        let (link, events) = network.start(key, "Laptop".into()).await.unwrap();
        Played { link, events }
    }

    /// Opens a pairing stream to the one device that is pairing.
    pub async fn open_pairing(&self, to: &mut Device) -> io::Result<(PeerId, Stream)> {
        let address = to.client.devices().await.addresses[0].parse().unwrap();
        let target = PeerTarget::Address(address);
        self.link.open_pairing(target).await
    }

    /// Pairs with the core, answers its first Hello with `hello`, and has no session in common.
    pub async fn paired(network: &Network, core: &mut Device, hello: Value) -> Played {
        let mut played = Played::start(network, 7).await;
        core.client.call::<DevicePairStart>(Empty {}).await.unwrap();
        let (id, mut stream) = played.open_pairing(core).await.unwrap();
        exchange(&mut stream, Side::Asks, played.link.id(), id, "Laptop")
            .await
            .unwrap();
        core.client.until_confirm().await;
        core.client.confirm(true).await.unwrap();
        assert!(confirm(&mut stream, true).await.unwrap());
        core.client.until(|it| it.devices.len() == 1).await;

        played.link.set_paired(vec![(id, played.link.addresses())]);
        let (asked, mut stream) = played.asked().await;
        assert_eq!(asked["said"]["ask"]["hello"]["name"], "PC", "{asked}");
        reply(
            &mut stream,
            LINK_VERSION,
            json!({"answer": {"hello": hello}}),
        )
        .await;
        let (asked, mut stream) = played.asked().await;
        assert!(asked["said"]["ask"]["epochs"].is_array(), "{asked}");
        reply(&mut stream, LINK_VERSION, json!({"answer": {"epochs": []}})).await;
        core.client.until_online(true).await;
        played
    }

    pub async fn incoming(&mut self) -> Stream {
        loop {
            let event = timeout(TIMEOUT, self.events.recv()).await;
            if let LinkEvent::Incoming(Incoming::Stream { stream, .. }) =
                event.expect("nothing came").expect("the link closed")
            {
                return stream;
            }
        }
    }

    /// The stream of a core that picked this device.
    pub async fn picked(&mut self) -> Stream {
        loop {
            let event = timeout(TIMEOUT, self.events.recv()).await;
            if let LinkEvent::Incoming(Incoming::Pairing { stream, .. }) =
                event.expect("nothing came").expect("the link closed")
            {
                return stream;
            }
        }
    }

    /// The next thing the core asks, and the stream to answer on.
    pub async fn asked(&mut self) -> (Value, Stream) {
        let mut stream = self.incoming().await;
        let asked = frame::read(&mut stream.recv).await.unwrap();
        (asked, stream)
    }

    /// Says `said` to the core on a stream of its own.
    pub async fn say(&self, core: &Device, version: u32, said: Value) -> Stream {
        let id = self.id_at(core);
        let mut stream = self.link.open(id).await.unwrap();
        let said = json!({"version": version, "said": said});
        frame::write(&mut stream.send, &said).await.unwrap();
        stream
    }

    /// The core's own id, which its key file gives on this network.
    pub fn id_at(&self, core: &Device) -> PeerId {
        use sha2::{Digest, Sha256};
        let key = std::fs::read(core.data_dir().join("device.key")).unwrap();
        PeerId(Sha256::digest(key).into())
    }

    /// As `say`, and the answer.
    pub async fn ask(&self, core: &Device, version: u32, said: Value) -> Value {
        let mut stream = self.say(core, version, said).await;
        let answer = timeout(TIMEOUT, frame::read(&mut stream.recv)).await;
        answer.expect("no answer came").unwrap()
    }
}

pub async fn reply(stream: &mut Stream, version: u32, said: Value) {
    let said = json!({"version": version, "said": said});
    frame::write(&mut stream.send, &said).await.unwrap();
}

pub fn hello(name: &str) -> Value {
    json!({"version": LINK_VERSION, "name": name, "kind": "laptop", "addresses": ["127.0.0.1:9"]})
}

/// A move on its way to `core` from `from`, with its staging folder.
pub async fn receiving(core: &Device, from: &DeviceId, id: &str) -> (MoveId, PathBuf) {
    let row = MoveRow {
        id: MoveId(id.into()),
        session_id: SessionId("s".into()),
        outgoing: false,
        device_id: from.clone(),
        state: MoveState::Receiving,
        plan: json!({}),
    };
    let saved = row.clone();
    let store = &core.core().store;
    store.call(move |db| moves::save(db, &saved)).await.unwrap();
    let staging = wire::staging(&core.data_dir(), &row.id).unwrap();
    std::fs::create_dir_all(&staging).unwrap();
    (row.id, staging)
}

/// Has the move expect this one part.
pub async fn announce(core: &Device, part: &Part) {
    let part = part.clone();
    let store = &core.core().store;
    let announced = store.call(move |db| {
        let mut row = moves::get(db, &part.move_id)?.expect("the move is there");
        let prepare = Prepare {
            parts: vec![Announced {
                name: part.name,
                bytes: part.bytes,
                sha256: part.sha256,
            }],
            ..prepare(&row.id)
        };
        row.plan = json!({"prepare": prepare});
        moves::save(db, &row)
    });
    announced.await.unwrap();
}

/// What a device says ahead of a move that has no parts.
pub fn prepare(id: &MoveId) -> Prepare {
    Prepare {
        move_id: id.clone(),
        session_id: SessionId("s".into()),
        title: "Fix the login".into(),
        project: "app".into(),
        called: "Laptop".into(),
        epoch: 1,
        marks: ProjectMarks {
            name: "app".into(),
            path: r"C:\app".into(),
            github: None,
            roots: Vec::new(),
        },
        folder: None,
        origin: None,
        origin_head: None,
        work: Work {
            branch: "main".into(),
            line: String::new(),
            head: String::new(),
            staged: String::new(),
            work: String::new(),
            base: None,
        },
        parts: Vec::new(),
        note: Note::default(),
    }
}

pub fn write_file(bytes: usize) -> (feresa_testing::TempDir, PathBuf, Vec<u8>) {
    let dir = feresa_testing::tempdir().unwrap();
    let path = dir.path().join("work.bundle");
    let content: Vec<u8> = (0..bytes).map(|at| (at % 251) as u8).collect();
    std::fs::write(&path, &content).unwrap();
    (dir, path, content)
}
