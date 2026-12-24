//! Files on their way to or from a host. Each is written under a name of its own and takes its
//! real one only once it is whole, so a cut connection never leaves half a file in its place.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feresa_protocol::{
    OnSshTransfer, RpcError, SshSendParams, SshSent, SshTransfer, SshTransferState, SshWay,
};
use futures_util::future::join_all;
use futures_util::{StreamExt, TryStreamExt, stream};
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;
use tokio::time::Instant;

use super::sftp::{Attrs, CHUNK, Failure, Sftp};
use super::{AT_ONCE, checked, explain, join, last_name, lock};
use crate::Core;
use crate::events::Outbox;
use crate::router::{bad_request, not_found};
use crate::store::new_id;

const TELL_EVERY: Duration = Duration::from_millis(200);
/// How long stopping may take to clear away what was written.
const CLEAR: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(crate) struct Transfers {
    running: Mutex<HashMap<String, Running>>,
}

struct Running {
    transfer: SshTransfer,
    stop: watch::Sender<bool>,
}

impl Transfers {
    pub fn list(&self) -> Vec<SshTransfer> {
        let mut all: Vec<_> = lock(&self.running)
            .values()
            .map(|running| running.transfer.clone())
            .collect();
        all.sort_by(|a, b| a.id.cmp(&b.id));
        all
    }

    pub fn under_way(&self) -> u32 {
        lock(&self.running).len() as u32
    }

    pub fn stop(&self, id: &str) {
        if let Some(running) = lock(&self.running).get(id) {
            running.stop.send_replace(true);
        }
    }

    /// Stops them all and waits until each has cleared away its part.
    pub async fn stop_all(&self) {
        let stops: Vec<_> = lock(&self.running)
            .values()
            .map(|running| running.stop.clone())
            .collect();
        let ended = stops.iter().map(|stop| {
            stop.send_replace(true);
            stop.closed()
        });
        let _ = tokio::time::timeout(CLEAR, join_all(ended)).await;
    }
}

/// Copies the file to this PC's Downloads.
pub(crate) async fn save(core: &Arc<Core>, host: &str, path: &str) -> Result<(), RpcError> {
    checked(host)?;
    let name = last_name(path);
    let attrs = core
        .ssh
        .on(host, |sftp| async move { sftp.stat(path).await })
        .await
        .map_err(|failure| explain(host, name, failure))?;
    if !attrs.is_file() {
        return Err(bad_request(format!("{name} is not a file.")));
    }
    let folder = path.strip_suffix(name).unwrap_or(path);
    let folder = match folder.trim_end_matches('/') {
        "" => "/",
        folder => folder,
    };
    let mut job = Job::new(core, host, name, folder, SshWay::Save, attrs.size);
    let part = core
        .config
        .ssh
        .downloads
        .join(format!("feresa-{}.part", job.transfer.id));
    let path = path.to_owned();
    tokio::spawn(async move {
        let saved = save_to(&mut job, &path, &part).await;
        if saved.is_err() {
            let _ = fs::remove_file(&part).await;
        }
        job.end(saved);
    });
    Ok(())
}

async fn save_to(job: &mut Job, path: &str, part: &Path) -> Result<(), Ended> {
    let sftp = job.sftp().await?;
    let file = job.asked(sftp.open(path)).await?;
    if let Some(folder) = part.parent() {
        fs::create_dir_all(folder).await.map_err(here)?;
    }
    let mut local = fs::File::create_new(part).await.map_err(here)?;
    let total = job.transfer.total;
    let chunk = u64::from(CHUNK);
    // One that says it is empty may be of `/proc`, and is read to where it ends.
    let chunks = (0..).take_while(|n| total == 0 || n * chunk < total);
    let mut parts = stream::iter(chunks)
        .map(|n| file.read(n * chunk, CHUNK))
        .buffered(AT_ONCE);
    while let Some(bytes) = job.or_stopped(parts.next()).await? {
        let bytes = bytes.map_err(|failure| job.failed(failure))?;
        local.write_all(&bytes).await.map_err(here)?;
        job.moved(bytes.len() as u64);
        if bytes.len() < CHUNK as usize {
            break;
        }
    }
    // `write_all` answers before the disk has, and `sync_all` does not tell what became of the last one.
    local.flush().await.map_err(here)?;
    local.sync_all().await.map_err(here)?;
    drop(local);
    let to = free_name(part, &local_name(&job.transfer.name)).await?;
    if let Err(err) = fs::rename(part, &to).await {
        let _ = fs::remove_file(&to).await;
        return Err(here(err));
    }
    Ok(())
}

/// Takes the first free name beside `part`, with an empty file for it to replace.
async fn free_name(part: &Path, name: &str) -> Result<PathBuf, Ended> {
    let (stem, extension) = match name.rfind('.') {
        Some(dot @ 1..) => name.split_at(dot),
        _ => (name, ""),
    };
    let mut n = 0;
    loop {
        n += 1;
        let to = part.with_file_name(match n {
            1 => name.to_owned(),
            n => format!("{stem} ({n}){extension}"),
        });
        match fs::File::create_new(&to).await {
            Ok(_) => return Ok(to),
            // Windows says denied, not taken, for a folder of that name.
            Err(_) if fs::symlink_metadata(&to).await.is_ok() => {}
            Err(err) => return Err(here(err)),
        }
    }
}

/// The name as Windows can have it.
fn local_name(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let name = name.trim_end_matches(['.', ' ']);
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let port = stem
        .get(..3)
        .is_some_and(|start| ["com", "lpt"].contains(&start.to_lowercase().as_str()))
        && stem.chars().count() == 4
        && stem.ends_with(|c: char| c.is_numeric());
    let device = ["con", "prn", "aux", "nul", "conin$", "conout$"];
    if name.is_empty() || port || device.contains(&stem.to_lowercase().as_str()) {
        format!("_{name}")
    } else {
        name.to_owned()
    }
}

/// Copies files of this PC into a folder on the host; none when some are there already and the
/// owner has not agreed to replace them.
pub(crate) async fn send(core: &Arc<Core>, params: SshSendParams) -> Result<SshSent, RpcError> {
    let SshSendParams {
        host,
        folder,
        paths,
        replace,
    } = params;
    checked(&host)?;
    let mut files = Vec::new();
    for path in paths.into_iter().map(PathBuf::from) {
        let name = path.file_name().and_then(|name| name.to_str());
        let Some(name) = name.map(str::to_owned) else {
            return Err(bad_request(format!("{} is not a file.", path.display())));
        };
        match fs::metadata(&path).await {
            Ok(found) if found.is_file() => files.push((path, name, found.len())),
            Ok(_) => {
                return Err(bad_request(format!(
                    "{name} is a folder. Only files can be sent."
                )));
            }
            Err(_) => return Err(not_found(format!("{name} is not on this PC any more."))),
        }
    }
    let (names, at) = (&files, &folder);
    let there: Vec<Option<Attrs>> = core
        .ssh
        .on(&host, |sftp| async move {
            let looks = names.iter().map(|(_, name, _)| {
                let (sftp, path) = (sftp.clone(), join(at, name));
                async move {
                    match sftp.stat(&path).await {
                        Ok(attrs) => Ok(Some(attrs)),
                        Err(Failure::NotThere) => Ok(None),
                        Err(failure) => Err(failure),
                    }
                }
            });
            join_all(looks).await.into_iter().collect()
        })
        .await
        .map_err(|failure| explain(&host, last_name(&folder), failure))?;
    let taken = |attrs: &Option<Attrs>| attrs.is_some();
    if let Some(((_, name, _), _)) = files
        .iter()
        .zip(&there)
        .find(|(_, there)| there.is_some_and(|attrs| !attrs.is_file()))
    {
        return Err(bad_request(format!(
            "{name} is a folder on {host}, which a file cannot replace."
        )));
    }
    if !replace && there.iter().any(taken) {
        let names = files.into_iter().zip(&there);
        return Ok(SshSent {
            there: names
                .filter(|(_, there)| taken(there))
                .map(|((_, name, _), _)| name)
                .collect(),
        });
    }
    for ((path, name, size), there) in files.into_iter().zip(there) {
        let mut job = Job::new(core, &host, &name, &folder, SshWay::Send, Some(size));
        let part = join(&folder, &format!(".feresa-{}.part", job.transfer.id));
        tokio::spawn(async move {
            let sent = send_to(&mut job, &path, &part, there).await;
            if sent.is_err() {
                // On a new connection when the old one ended.
                let clear = async {
                    let sftp = job.core.ssh.sftp(&job.transfer.host).await?;
                    sftp.remove(&part).await
                };
                let _ = tokio::time::timeout(CLEAR, clear).await;
            }
            job.end(sent);
        });
    }
    Ok(SshSent { there: Vec::new() })
}

async fn send_to(
    job: &mut Job,
    path: &Path,
    part: &str,
    there: Option<Attrs>,
) -> Result<(), Ended> {
    let sftp = job.sftp().await?;
    if there.is_some() && !sftp.can_replace {
        return Err(Ended::Failed(format!(
            "{} cannot replace a file in one step, so {} was left as it is.",
            job.transfer.host, job.transfer.name
        )));
    }
    let local = fs::File::open(path).await.map_err(here)?;
    let remote = job.asked(sftp.create(part, there.is_some())).await?;
    {
        let (host, name) = (&job.transfer.host.clone(), &job.transfer.name.clone());
        let chunks = stream::try_unfold((local, 0), |(mut local, at)| async move {
            let mut bytes = Vec::with_capacity(CHUNK as usize);
            let mut next = (&mut local).take(u64::from(CHUNK));
            next.read_to_end(&mut bytes).await.map_err(here)?;
            let after = at + bytes.len() as u64;
            Ok::<_, Ended>((!bytes.is_empty()).then_some(((at, bytes), (local, after))))
        });
        let remote = &remote;
        let written = chunks
            .map_ok(|(at, bytes)| async move {
                let len = bytes.len() as u64;
                let written = remote.write(at, bytes).await;
                written.map_err(|failure| failed(host, name, failure))?;
                Ok(len)
            })
            .try_buffer_unordered(AT_ONCE);
        let mut written = std::pin::pin!(written);
        while let Some(len) = job.or_stopped(written.next()).await? {
            job.moved(len?);
        }
    }
    job.asked(remote.close()).await?;
    let to = join(&job.transfer.folder, &job.transfer.name);
    match there {
        // Not stopped halfway: nobody could say then which of the two is there.
        None => sftp
            .rename(part, &to)
            .await
            .map_err(|failure| job.failed(failure)),
        Some(old) => {
            let new = job.asked(sftp.stat(part)).await?;
            if let Some(owner) = old.owner
                && new.owner != Some(owner)
                && let Err(failure) = job.or_stopped(sftp.set_owner(part, owner)).await?
            {
                return Err(match failure {
                    Failure::Gone(_) => job.failed(failure),
                    _ => Ended::Failed(format!(
                        "{} belongs to someone else on {}, so it was left as it is.",
                        job.transfer.name, job.transfer.host
                    )),
                });
            }
            if let Some(mode) = old.mode {
                job.asked(sftp.set_mode(part, mode)).await?;
            }
            // Through a link, so the file it leads to is replaced and not the link.
            let to = job.asked(sftp.real_path(&to)).await?;
            sftp.replace(part, &to)
                .await
                .map_err(|failure| job.failed(failure))
        }
    }
}

enum Ended {
    Stopped,
    Failed(String),
}

fn here(err: std::io::Error) -> Ended {
    Ended::Failed(format!("This PC could not read or write it: {err}"))
}

fn failed(host: &str, name: &str, failure: Failure) -> Ended {
    Ended::Failed(explain(host, name, failure).message)
}

struct Job {
    core: Arc<Core>,
    transfer: SshTransfer,
    stop: watch::Receiver<bool>,
    told: Instant,
}

impl Job {
    /// Under way from now on, as far as anyone is told.
    fn new(
        core: &Arc<Core>,
        host: &str,
        name: &str,
        folder: &str,
        way: SshWay,
        total: Option<u64>,
    ) -> Job {
        let transfer = SshTransfer {
            id: new_id(),
            host: host.to_owned(),
            name: name.to_owned(),
            way,
            folder: folder.to_owned(),
            done: 0,
            total: total.unwrap_or(0),
            state: SshTransferState::Running,
            message: None,
        };
        let (stop, stopped) = watch::channel(false);
        let running = Running {
            transfer: transfer.clone(),
            stop,
        };
        lock(&core.ssh.transfers.running).insert(transfer.id.clone(), running);
        let mut job = Job {
            core: core.clone(),
            transfer,
            stop: stopped,
            told: Instant::now(),
        };
        job.tell();
        job
    }

    async fn sftp(&mut self) -> Result<Arc<Sftp>, Ended> {
        let (core, host) = (self.core.clone(), self.transfer.host.clone());
        self.asked(core.ssh.sftp(&host)).await
    }

    async fn asked<T>(
        &mut self,
        answer: impl Future<Output = Result<T, Failure>>,
    ) -> Result<T, Ended> {
        let answer = self.or_stopped(answer).await?;
        answer.map_err(|failure| self.failed(failure))
    }

    async fn or_stopped<T>(&mut self, work: impl Future<Output = T>) -> Result<T, Ended> {
        tokio::select! {
            biased;
            _ = self.stop.wait_for(|stop| *stop) => Err(Ended::Stopped),
            done = work => Ok(done),
        }
    }

    fn failed(&self, failure: Failure) -> Ended {
        failed(&self.transfer.host, &self.transfer.name, failure)
    }

    fn moved(&mut self, bytes: u64) {
        self.transfer.done += bytes;
        self.transfer.total = self.transfer.total.max(self.transfer.done);
        if self.told.elapsed() >= TELL_EVERY {
            self.tell();
        }
    }

    fn tell(&mut self) {
        self.told = Instant::now();
        if let Some(running) = lock(&self.core.ssh.transfers.running).get_mut(&self.transfer.id) {
            running.transfer = self.transfer.clone();
        }
        let mut out = Outbox::default();
        out.broadcast::<OnSshTransfer>(&self.transfer);
        self.core.events.publish(out);
    }

    fn end(mut self, ended: Result<(), Ended>) {
        (self.transfer.state, self.transfer.message) = match ended {
            Ok(()) => (SshTransferState::Done, None),
            Err(Ended::Stopped) => (SshTransferState::Stopped, None),
            Err(Ended::Failed(message)) => (SshTransferState::Failed, Some(message)),
        };
        lock(&self.core.ssh.transfers.running).remove(&self.transfer.id);
        self.tell();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_windows_cannot_have_is_changed() {
        for (name, here) in [
            ("notes.md", "notes.md"),
            (".env", ".env"),
            ("2026-12-24T09:41.log", "2026-12-24T09_41.log"),
            ("..\\..\\evil.exe", ".._.._evil.exe"),
            ("aux.c", "_aux.c"),
            ("COM1", "_COM1"),
            ("company", "company"),
            ("end. ", "end"),
            ("...", "_"),
        ] {
            assert_eq!(local_name(name), here, "{name}");
        }
    }
}
