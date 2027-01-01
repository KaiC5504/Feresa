//! Another device's session has the command, and this device runs it.

use std::io;
use std::path::{Component, Path, PathBuf};
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use feresa_link::{Stream, frame};
use feresa_protocol::{DeviceId, Programs};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::mpsc;
use tokio::time::{MissedTickBehavior, interval, timeout};

use super::shell::Shell;
use super::{Load, Run, Said, SmallFile, Wanted, What, copy, room, say};
use crate::load::drive_of;
use crate::moves::wire::{STANDSTILL, STILL_WORKING, hex};
use crate::moves::{never_sent, work};
use crate::programs::Follower;
use crate::{Core, awake, git, worktrees};

/// Reading a large project into a bundle takes minutes.
const PACKING: Duration = Duration::from_secs(20 * 60);
const LOOK_AT_ROOM: Duration = Duration::from_secs(5);

enum Stop {
    /// The other device hung up, or cannot be reached.
    Gone,
    /// A sentence for the owner of the other device.
    Why(String),
    /// As `Why`, and the project's files here go.
    Clear(String),
    /// The other device wants all of it to end, and to hear that it did.
    Wanted(u32),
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
    let shown = core.runs.tasks.help(core.devices.name_of(&from));
    let read = core.load.lend();
    let using = core.runs.using.read();
    let Ok(_using) = meanwhile(&mut stream, || at_it(core), using).await else {
        return;
    };
    let keys = (0..room::PLACES).map(|nth| key(&from, &run.project, nth));
    let (key, held) = room::choose(core, keys.collect(), &run.worktree);
    let held = match held {
        Some(held) => held,
        None => {
            let lock = core.runs.folder(&key);
            let mut told = false;
            let still = || match std::mem::replace(&mut told, true) {
                false => Said::Waiting,
                true => at_it(core),
            };
            match meanwhile(&mut stream, still, lock.lock_owned()).await {
                Ok(held) => held,
                Err(_) => return,
            }
        }
    };
    let _awake = awake::ask("Feresa runs a command for another of your devices.")
        .inspect_err(|err| tracing::warn!("cannot keep the PC awake for a command: {err}"));
    let ended = work_off(core, &key, &run.worktree, &mut stream).await;
    let clear = matches!(ended, Err(Stop::Clear(_)));
    let ended = match ended {
        Ok(code) => Some(Said::Ended { code }),
        Err(Stop::Why(sentence) | Stop::Clear(sentence)) => Some(Said::Failed(sentence)),
        Err(Stop::Gone | Stop::Wanted(_)) => None,
    };
    // Before the tidying, which can take longer than the other device waits for a word.
    if let Some(ended) = ended {
        let _ = say(&mut stream, &ended).await;
    }
    drop((stream, shown, read));
    room::tidy(core, &key, clear).await;
    drop(held);
}

/// That this device is still at it, and how busy it is once that has been read.
fn at_it(core: &Core) -> Said {
    core.load.latest().map_or(Said::Working, |mut load| {
        // The drive that matters to a command is the one it runs on.
        if let Some(drive) = drive_of(&core.devices.runs_folder()) {
            load.temp_drive = drive;
        }
        Said::Busy(Box::new(load))
    })
}

/// Names the `nth` folder of a project.
fn key(from: &DeviceId, project: &str, nth: usize) -> String {
    let nth = match nth {
        0 => String::new(),
        nth => format!("\n{nth}"),
    };
    let hash = Sha256::digest(format!("{}\n{project}{nth}", from.0));
    hex(&hash[..8])
}

async fn work_off(
    core: &Arc<Core>,
    key: &str,
    worktree: &str,
    stream: &mut Stream,
) -> Result<i32, Stop> {
    let place = room::Place::of(core, key);
    let mut making = tokio::spawn({
        let (core, key, worktree) = (core.clone(), key.to_owned(), worktree.to_owned());
        async move { room::make(&core, &key, &worktree).await }
    });
    let made = match meanwhile(stream, || at_it(core), &mut making).await {
        Ok(made) => made,
        Err(gone) => {
            // What it deletes is only safe from the next command while the locks are held.
            let _ = making.await;
            return Err(gone);
        }
    };
    let made = made.map_err(|err| broke("The room there could not be checked.")(err.into()))?;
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
    copy(&mut stream.recv, &mut file, load.bundle, |_| ()).await?;
    drop(file);
    let unpacking = work::unpack(&place.files, &place.bundle, &load.commit, &load.reference);
    let unpacked = meanwhile(stream, || at_it(core), unpacking).await?;
    let _ = std::fs::remove_file(&place.bundle);
    if let Err(err) = unpacked {
        // Whatever is wrong with the folder, the next command starts with a new one.
        tracing::error!("cannot put another device's files in place: {err:#}");
        return Err(Stop::Clear(
            "The files could not be put in place there. Run it again.".into(),
        ));
    }
    write_small(&place.files, &load.files).map_err(broke("The files could not be saved there."))?;

    let Some(folder) = inside(&place.files, &load.folder).filter(|it| it.is_dir()) else {
        return why("Git knows no files in this folder, so it is not on the other device.");
    };
    let shell = Shell::start(&load.command, &folder, &place.temp).await;
    let mut shell = shell.map_err(broke("The command could not be started there."))?;
    let ended = match say(stream, &Said::Started).await {
        Ok(()) => watch(core, stream, &mut shell).await,
        Err(gone) => Err(gone.into()),
    };
    let went = meanwhile(stream, || at_it(core), shell.end(&load.command)).await;
    if let (Err(Stop::Wanted(ask)), Ok(went)) = (&ended, went) {
        let went = Some(went);
        say(stream, &Said::Stopped { ask: *ask, went }).await?;
    }
    ended
}

/// Passes the output on until the command ends, the other device hangs up or wants it stopped, or
/// the disk fills. Answers what is asked of the command's programs meanwhile.
async fn watch(core: &Core, stream: &mut Stream, shell: &mut Shell) -> Result<i32, Stop> {
    let mut working = interval(STILL_WORKING);
    working.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut look = interval(LOOK_AT_ROOM.min(core.config.run_limits.look_every));
    look.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let Stream { send, recv } = stream;
    let mut say = async |said: &Said| -> io::Result<()> {
        timeout(STANDSTILL, frame::write(send, said)).await?
    };
    let mut wanted = Box::pin(next_wanted(recv));
    let (tell, mut answers) = mpsc::channel(4);
    loop {
        tokio::select! {
            output = shell.next() => match output {
                Some((err, data)) => say(&Said::Output { err, data }).await?,
                None => return shell.code().await.map_err(|err| {
                    broke("The command's result could not be read there.")(err.into())
                }),
            },
            (heard, recv) = &mut wanted => {
                let Wanted { ask, what } = heard?;
                if what == What::StopAll {
                    return Err(Stop::Wanted(ask));
                }
                wanted = Box::pin(next_wanted(recv));
                let (tell, follower) = (tell.clone(), shell.follower().cloned());
                tokio::task::spawn_blocking(move || {
                    let _ = tell.blocking_send(answer(ask, what, follower.as_deref()));
                });
            }
            Some(answer) = answers.recv() => say(&answer).await?,
            _ = working.tick() => say(&at_it(core)).await?,
            _ = look.tick() => if let Err(sentence) = room::still_enough(core) {
                return Err(Stop::Clear(sentence));
            },
        }
    }
}

/// Gives the stream back for the one after. Not cancel-safe.
async fn next_wanted<R: AsyncRead + Unpin>(from: &mut R) -> (io::Result<Wanted>, &mut R) {
    (frame::read(from).await, from)
}

fn answer(ask: u32, what: What, follower: Option<&Follower>) -> Said {
    match what {
        What::Stop(id) => Said::Stopped {
            ask,
            went: follower.and_then(|it| it.stop(&id)),
        },
        What::List | What::StopAll => {
            let unknown = || Programs {
                programs: Vec::new(),
                unsure: vec!["Feresa cannot follow this command's programs there.".into()],
            };
            Said::Listed {
                ask,
                now: follower.map_or_else(unknown, Follower::list),
            }
        }
    }
}

/// `work`, saying now and then that it is still going on. Dropped when the other device hangs up.
async fn meanwhile<T>(
    stream: &mut Stream,
    mut still: impl FnMut() -> Said,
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

/// Those written the last time and not sent again are gone on the other device, so here too.
fn write_small(folder: &Path, files: &[SmallFile]) -> anyhow::Result<()> {
    let list = folder.join(".git").join("feresa-small-files");
    let before: Vec<String> = match std::fs::read(&list) {
        Ok(before) => serde_json::from_slice(&before)?,
        Err(err) if err.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(err) => return Err(err.into()),
    };
    let now: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
    for path in before.iter().filter(|path| !now.contains(&path.as_str())) {
        match inside(folder, path).map(std::fs::remove_file) {
            Some(Err(err)) if err.kind() != io::ErrorKind::NotFound => return Err(err.into()),
            _ => {}
        }
    }
    std::fs::write(&list, serde_json::to_vec(&now)?)?;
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
