//! The PC's side: offering a build and sending what the laptop lacks of it.

use std::io::{self, ErrorKind};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use feresa_link::Stream;
use feresa_protocol::{DeviceId, DeviceUpdateState};
use tokio::time::{sleep, timeout};

use super::build::Build;
use super::wire::Said;
use crate::Core;
use crate::devices::versions;
use crate::moves::wire::{self, NotSent, Opening, STANDSTILL};

/// How often the windows hear how much is sent.
const TOLD_EVERY: Duration = Duration::from_millis(500);

/// `false` when the build is not all there any more, as it is once it was put in here.
pub(super) async fn offer(core: &Arc<Core>, to: &DeviceId, build: &Build) -> bool {
    let state = match offering(core, to, build).await {
        Ok(Said::Has { built_ms }) => {
            versions::has(core, to, built_ms).await;
            return true;
        }
        Ok(Said::Waits { work, .. }) => DeviceUpdateState::Waiting { work },
        Ok(Said::Refused(why)) => DeviceUpdateState::Failed {
            why: wire::one_line(&why),
        },
        Ok(Said::Working | Said::Want { .. }) => unreachable!("neither is an end"),
        Err(err) if err.kind() == ErrorKind::NotFound => return false,
        Err(err) => {
            tracing::warn!("a new version did not reach another device: {err}");
            DeviceUpdateState::Failed {
                why: "It stopped answering.".into(),
            }
        }
    };
    versions::on_its_way(core, to, build.built_ms(), state).await;
    true
}

/// The last thing the device says about it.
async fn offering(core: &Arc<Core>, to: &DeviceId, build: &Build) -> io::Result<Said> {
    let opening = Opening::Update(Box::new(build.offer.clone()));
    let mut stream = core.devices.open(to, &opening).await?;
    let mut sent = false;
    loop {
        match heard(&mut stream).await? {
            Said::Working => {}
            Said::Want { files } if !sent => {
                sent = true;
                if let Some(end) = send_all(core, to, build, &files, &mut stream).await? {
                    return Ok(end);
                }
            }
            Said::Want { .. } => return Err(ErrorKind::InvalidData.into()),
            end => return Ok(end),
        }
    }
}

async fn heard(stream: &mut Stream) -> io::Result<Said> {
    timeout(STANDSTILL, wire::read_any(stream)).await?
}

/// `None` once all is on its way, and otherwise why it is not. `NotFound` is a file missing here.
async fn send_all(
    core: &Arc<Core>,
    to: &DeviceId,
    build: &Build,
    files: &[String],
    stream: &mut Stream,
) -> io::Result<Option<Said>> {
    let known = files.iter().map(|path| build.file(path));
    let Some(files) = known.collect::<Option<Vec<_>>>() else {
        return Err(ErrorKind::InvalidData.into());
    };
    let total = files.iter().map(|(entry, _)| entry.bytes).sum();
    let sent = AtomicU64::new(0);
    let telling = async {
        loop {
            let sent = sent.load(Ordering::Relaxed);
            let state = DeviceUpdateState::Sending { sent, total };
            versions::on_its_way(core, to, build.built_ms(), state).await;
            sleep(TOLD_EVERY).await;
        }
    };
    let sending = async {
        let mut before = 0;
        for (entry, source) in files {
            let progress = |bytes| sent.store(before + bytes, Ordering::Relaxed);
            wire::send_file(stream, entry.bytes, source, progress).await?;
            before += entry.bytes;
        }
        Ok(())
    };
    let done = tokio::select! {
        done = sending => done,
        () = telling => unreachable!("it goes on until all is sent"),
    };
    match done {
        Ok(()) => Ok(None),
        Err(NotSent::Unread(err)) => {
            tracing::warn!("cannot read a file of the new version: {err}");
            Err(ErrorKind::NotFound.into())
        }
        // One that gives up says why before it stops reading.
        Err(NotSent::Stopped(err)) => loop {
            match heard(stream).await {
                Ok(Said::Working) => {}
                Ok(said @ Said::Refused(_)) => return Ok(Some(said)),
                _ => return Err(err),
            }
        },
    }
}
