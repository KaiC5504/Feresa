//! Another device's session has the command, and this device runs it.

use std::io;
use std::path::{Component, Path, PathBuf};
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use feresa_link::{Stream, frame};
use feresa_protocol::DeviceId;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::time::{MissedTickBehavior, interval, timeout};

use super::shell::Shell;
use super::{Load, Run, Said, SmallFile, copy, room, say};
use crate::moves::wire::STILL_WORKING;
use crate::moves::{never_sent, work};
use crate::{Core, git, worktrees};

/// Reading a large project into a bundle takes minutes.
const PACKING: Duration = Duration::from_secs(20 * 60);
const LOOK_AT_ROOM: Duration = Duration::from_secs(5);

enum Stop {
    /// The other device hung up, or cannot be reached.
    Gone,
    /// A sentence for the owner of the other device.
    Why(String),
}

impl From<io::Error> for Stop {
    fn from(_: io::Error) -> Stop {
        Stop::Gone
    }
}

fn why<T>(sentence: impl Into<String>) -> Result<T, Stop> {
    Err(Stop::Why(sentence.into()))
}

/// For an error whose own words are for the log.
fn broke(sentence: &str) -> impl FnOnce(anyhow::Error) -> Stop {
    move |err| {
        tracing::error!("a command of another device failed: {err:#}");
        Stop::Why(sentence.to_owned())
    }
}

/// Runs what the other device sends on `stream`. Dropping this stops the command.
pub(crate) async fn serve(core: &Arc<Core>, from: DeviceId, run: Run, mut stream: Stream) {
    let key = key(&from, &run.project);
    let lock = core.runs.folder(&key);
    let held = match lock.clone().try_lock_owned() {
        Ok(held) => held,
        Err(_) => match meanwhile(&mut stream, || Said::Waiting, lock.lock_owned()).await {
            Ok(held) => held,
            Err(_) => return,
        },
    };
    let ended = match work_off(core, &key, &mut stream).await {
        Ok(code) => Some(Said::Ended { code }),
        Err(Stop::Why(sentence)) => Some(Said::Failed(sentence)),
        Err(Stop::Gone) => None,
    };
    if let Some(ended) = ended {
        let _ = say(&mut stream, &ended).await;
    }
    drop(stream);
    room::tidy(core, &key).await;
    drop(held);
}

fn key(from: &DeviceId, project: &str) -> String {
    let hash = Sha256::digest(format!("{}\n{project}", from.0));
    hash[..8].iter().map(|byte| format!("{byte:02x}")).collect()
}

async fn work_off(core: &Arc<Core>, key: &str, stream: &mut Stream) -> Result<i32, Stop> {
    let place = room::Place::of(core, key);
    let made = meanwhile(stream, || Said::Working, room::make(core, key)).await?;
    if let Err(sentence) = made {
        return why(sentence);
    }
    let have = match git::is_repo(&place.files) {
        true => worktrees::rev(&place.files, "HEAD").await.ok(),
        false => None,
    };
    say(stream, &Said::Ready { have }).await?;
    let load: Load = timeout(PACKING, frame::read(&mut stream.recv))
        .await
        .map_err(io::Error::from)??;
    if let Err(sentence) = room::fits(core, load.bundle) {
        return why(sentence);
    }

    let mut file = tokio::fs::File::create(&place.bundle)
        .await
        .map_err(|err| broke("The files could not be saved there.")(err.into()))?;
    copy(&mut stream.recv, &mut file, load.bundle).await?;
    drop(file);
    let unpacking = work::unpack(&place.files, &place.bundle, &load.commit, &load.reference);
    let unpacked = meanwhile(stream, || Said::Working, unpacking).await?;
    let _ = std::fs::remove_file(&place.bundle);
    if let Err(err) = unpacked {
        // Whatever is wrong with the folder, the next command starts with a new one.
        room::remove(core, key).await;
        return Err(broke(
            "The files could not be put in place there. Run it again.",
        )(err));
    }
    write_small(&place.files, &load.files).map_err(broke("The files could not be saved there."))?;

    let Some(folder) = inside(&place.files, &load.folder).filter(|it| it.is_dir()) else {
        return why("Git knows no files in this folder, so it is not on the other device.");
    };
    let shell = Shell::start(&load.command, &folder, &place.temp).await;
    let mut shell = shell.map_err(broke("The command could not be started there."))?;
    let ended = watch(core, stream, &mut shell).await;
    shell.end().await;
    if matches!(ended, Err(Stop::Why(_))) {
        room::remove(core, key).await;
    }
    ended
}

/// Passes the output on until the command ends, the other device hangs up or the disk fills.
async fn watch(core: &Core, stream: &mut Stream, shell: &mut Shell) -> Result<i32, Stop> {
    let mut working = interval(STILL_WORKING);
    working.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut look = interval(LOOK_AT_ROOM.min(core.config.run_limits.look_every));
    look.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            output = shell.next() => match output {
                Some((err, data)) => say(stream, &Said::Output { err, data }).await?,
                None => return shell.code().await.map_err(|err| {
                    broke("The command's result could not be read there.")(err.into())
                }),
            },
            () = hung_up(&mut stream.recv) => return Err(Stop::Gone),
            _ = working.tick() => say(stream, &Said::Working).await?,
            _ = look.tick() => if let Err(sentence) = room::still_enough(core) {
                return why(sentence);
            },
        }
    }
}

/// `work`, saying now and then that it is still going on. Dropped when the other device hangs up.
async fn meanwhile<T>(
    stream: &mut Stream,
    still: impl Fn() -> Said,
    work: impl Future<Output = T>,
) -> Result<T, Stop> {
    let mut work = pin!(work);
    let mut every = interval(STILL_WORKING);
    every.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            done = &mut work => return Ok(done),
            () = hung_up(&mut stream.recv) => return Err(Stop::Gone),
            _ = every.tick() => say(stream, &still()).await?,
        }
    }
}

/// Only for while the other device has nothing to say. Cancel-safe.
async fn hung_up(from: &mut (impl AsyncRead + Unpin)) {
    let mut byte = [0];
    while matches!(from.read(&mut byte).await, Ok(read) if read > 0) {}
}

/// The path in `folder`, unless it leads out of it.
fn inside(folder: &Path, path: &str) -> Option<PathBuf> {
    let path = Path::new(path);
    let stays = path
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    stays.then(|| folder.join(path))
}

fn write_small(folder: &Path, files: &[SmallFile]) -> anyhow::Result<()> {
    for file in files {
        let path = inside(folder, &file.path);
        let path = path.filter(|path| never_sent(path).is_none());
        let Some(path) = path else {
            anyhow::bail!("{} is no file to send", file.path);
        };
        // Written again it would be new to a build that watches it.
        if std::fs::read(&path).is_ok_and(|there| there == file.content) {
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, &file.content)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_never_leads_out_of_the_folder() {
        let folder = Path::new(r"C:\runs\a");
        assert_eq!(inside(folder, ""), Some(folder.to_path_buf()));
        assert_eq!(
            inside(folder, "x/.env"),
            Some(folder.join("x").join(".env"))
        );
        for path in ["..", "x/../../y", "/x", "C:/x", "C:x", r"\\pc\x"] {
            assert_eq!(inside(folder, path), None, "{path}");
        }
    }
}
