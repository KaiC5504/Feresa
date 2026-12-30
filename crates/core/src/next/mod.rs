//! A core that takes over from the running one without a gap. The next one starts beside it, warms
//! up, sees that it reads the same data the same way, and then waits for its turn with its port
//! open, so that whoever connects early is answered the moment the turn comes. The one before
//! stays for a while as a spare, and goes on when the next one fails.

mod compare;
mod process;

use std::fs;
use std::io;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context;
use feresa_protocol::PROTOCOL_VERSION;
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::time::Instant;

use crate::DB_FILE;
use crate::instance::{self, INSTANCE_FILE, InstanceFile, InstanceLock};
use crate::store::turn;

pub(crate) use process::Process;

/// What the next core says of itself while it waits: the window reads it.
pub const NEXT_FILE: &str = "next.json";
/// A next core that nobody gives the turn by then has been forgotten.
const WAITS_FOR: Duration = Duration::from_secs(10 * 60);
/// How long the core before stays: a fault in the new one shows soon or in rare work.
const SPARE_FOR: Duration = Duration::from_secs(3 * 60);
/// A next core that has not begun by then hangs.
const BEGINS_WITHIN: Duration = Duration::from_secs(20);
const LOOK_EVERY: Duration = Duration::from_millis(50);
/// Another core may be on its way in, started by the helper.
const LOCK_WITHIN: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextFile {
    pub pid: u32,
    pub port: u16,
    pub token: String,
    /// Where it reads the data differently from the running core, which is then to stay.
    pub differs: Option<String>,
}

/// A core that waits for its turn.
pub struct Next {
    data_dir: PathBuf,
    listener: TcpListener,
    file: NextFile,
}

/// What `start` needs of a core whose turn it is.
pub struct Turn {
    pub(crate) lock: InstanceLock,
    pub(crate) listener: TcpListener,
    pub(crate) token: String,
}

impl Next {
    /// Compares itself with the running core and opens its port. A check has it differ with
    /// `made_to`.
    pub async fn get_ready(data_dir: &Path, made_to: bool) -> anyhow::Result<Next> {
        let _ = fs::remove_file(data_dir.join(NEXT_FILE));
        let differs = match made_to {
            true => Some("made to by a check".into()),
            false => compare::with_running(data_dir).await?,
        };
        if let Some(differs) = &differs {
            tracing::warn!("this version reads the data differently: {differs}");
        }
        // Whoever connects before the turn waits in the listener's own queue.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .context("binding 127.0.0.1")?;
        let port = listener.local_addr().context("reading the bound port")?;
        let token = instance::new_token()?;
        let file = NextFile {
            pid: std::process::id(),
            port: port.port(),
            token,
            differs,
        };
        Ok(Next {
            data_dir: data_dir.to_owned(),
            listener,
            file,
        })
    }

    /// Whether the running core is to stay.
    pub fn differs(&self) -> bool {
        self.file.differs.is_some()
    }

    /// Says in `next.json` that everything is ready.
    pub fn announce(&self) -> anyhow::Result<()> {
        instance::write_whole(&self.data_dir, NEXT_FILE, &self.file)?;
        tracing::info!(
            port = self.file.port,
            "the next core is ready and waits for its turn"
        );
        Ok(())
    }

    /// Returns once the running core has gone; `None` when it did not hand over to this one.
    pub async fn turn(self) -> Option<Turn> {
        let (free, freed) = oneshot::channel();
        let data_dir = self.data_dir.clone();
        // Not one of the runtime's threads: those are waited for when this program ends early.
        std::thread::spawn(move || {
            let _ = free.send(instance::lock_once_free(&data_dir));
        });
        let lock = match tokio::time::timeout(WAITS_FOR, freed).await {
            Ok(Ok(Ok(lock))) => lock,
            Ok(Ok(Err(err))) => {
                tracing::error!("cannot wait for the running core: {err}");
                return None;
            }
            Ok(Err(_)) => return None,
            Err(_) => {
                tracing::warn!("nobody gave this core its turn");
                return None;
            }
        };
        let _ = fs::remove_file(self.data_dir.join(NEXT_FILE));
        match turn::handed_to(&self.data_dir.join(DB_FILE)) {
            Ok(Some(pid)) if pid == std::process::id() => Some(Turn {
                lock,
                listener: self.listener,
                token: self.file.token,
            }),
            Ok(_) => {
                tracing::info!("the running core ended without handing over to this one");
                None
            }
            Err(err) => {
                tracing::error!("cannot tell whose turn it is: {err:#}");
                None
            }
        }
    }
}

/// Takes `went_back` out of this core's own `core.json`.
pub(crate) fn forget_going_back(data_dir: &Path) {
    let written = fs::read(data_dir.join(INSTANCE_FILE))
        .map_err(anyhow::Error::from)
        .and_then(|text| Ok(serde_json::from_slice::<InstanceFile>(&text)?))
        .and_then(|it| {
            InstanceFile {
                went_back: false,
                ..it
            }
            .write(data_dir)
        });
    if let Err(err) = written {
        tracing::warn!("cannot rewrite {INSTANCE_FILE}: {err:#}");
    }
}

/// A core that has handed over, for as long as the next one may fail.
pub struct Spare {
    pub(crate) data_dir: PathBuf,
    pub(crate) next: Process,
}

impl Spare {
    /// The data folder's lock when the next core failed and this one is to go on; `None` once that
    /// one has proven itself, or was stopped on purpose.
    pub async fn wait(self) -> Option<InstanceLock> {
        self.wait_for(SPARE_FOR, BEGINS_WITHIN).await
    }

    async fn wait_for(self, spare_for: Duration, begins_within: Duration) -> Option<InstanceLock> {
        let since = Instant::now();
        while !self.next.has_ended() {
            if since.elapsed() >= spare_for {
                return None;
            }
            // The window that comes with it could not talk to this one, or yet another core has
            // taken over, whose spare the next one is.
            if self.instance().is_some_and(|it| {
                it.protocol_version != PROTOCOL_VERSION
                    || ![self.next.pid, std::process::id()].contains(&it.pid)
            }) {
                return None;
            }
            if since.elapsed() >= begins_within && self.named() == Some(std::process::id()) {
                tracing::error!("the next core has not begun; ending it");
                self.next.end();
            }
            tokio::time::sleep(LOOK_EVERY).await;
        }
        // A core that is stopped takes its file along.
        self.named()?;
        let until = Instant::now() + LOCK_WITHIN;
        while Instant::now() < until {
            if let Ok(lock) = instance::lock(&self.data_dir) {
                tracing::error!("the next core failed, so this one goes on");
                return Some(lock);
            }
            tokio::time::sleep(LOOK_EVERY).await;
        }
        None
    }

    fn instance(&self) -> Option<InstanceFile> {
        let text = fs::read(self.data_dir.join(INSTANCE_FILE)).ok()?;
        serde_json::from_slice(&text).ok()
    }

    /// The core that `core.json` names.
    fn named(&self) -> Option<u32> {
        match fs::read(self.data_dir.join(INSTANCE_FILE)) {
            Ok(text) => Some(serde_json::from_slice::<InstanceFile>(&text).map_or(0, |it| it.pid)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(_) => Some(0),
        }
    }
}
