//! What a session made besides its own worktree: the worktrees its commands added, and a folder
//! for temporary files. A folder counts only when it is certain that the session made it, as
//! these are what goes with the session.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, UNIX_EPOCH};

use feresa_agents::driver::HookAsk;
use feresa_protocol::{Session, SessionId, ThreadId};

use crate::Core;
use crate::commands::{Added, Shell, worktrees_added};
use crate::load::drive_of;
pub use crate::store::made::Kind;
use crate::store::{made as store, now_ms};
use crate::worktrees::path_key;

const SIZE_TIMEOUT: Duration = Duration::from_secs(10);
/// For a size nobody waits for.
const LONG_SIZE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnFolder {
    pub path: PathBuf,
    pub kind: Kind,
    /// `None` when counting it took too long.
    pub bytes: Option<u64>,
}

pub fn temp_dir(core: &Core, id: &SessionId) -> PathBuf {
    // The end of an id is random, while its beginning is the time it was made.
    let name = id.0.len().checked_sub(12).and_then(|at| id.0.get(at..));
    core.config.session_temps.join(name.unwrap_or(&id.0))
}

/// Makes the session's temp folder and records it; `None` leaves its chats the usual one.
pub(crate) async fn open_temp(core: &Core, id: &SessionId) -> Option<PathBuf> {
    let folder = temp_dir(core, id);
    let (made, session) = (folder.clone(), id.clone());
    let opened = core
        .store
        .call(move |db| {
            std::fs::create_dir_all(&made)?;
            store::add(db, &session, &made, Kind::Temp, now_ms())
        })
        .await;
    match opened {
        Ok(_) => Some(folder),
        Err(err) => {
            tracing::error!("cannot make {}: {err:#}", folder.display());
            None
        }
    }
}

/// The folders the session made that are still there, with their sizes.
pub async fn of(core: &Core, id: &SessionId) -> anyhow::Result<Vec<OwnFolder>> {
    let folders = present(core, id).await?;
    let sizes = folders.iter().map(|row| size(&row.path, SIZE_TIMEOUT));
    let sizes = futures_util::future::join_all(sizes).await;
    let sized = folders.into_iter().zip(sizes);
    Ok(sized
        .map(|(row, bytes)| OwnFolder {
            path: row.path,
            kind: row.kind,
            bytes,
        })
        .collect())
}

async fn present(core: &Core, id: &SessionId) -> anyhow::Result<Vec<store::Row>> {
    let id = id.clone();
    let mut rows = core.store.call(move |db| store::of(db, &id)).await?;
    rows.retain(|row| match row.kind {
        Kind::Temp => row.path.is_dir(),
        Kind::Worktree => made_ms(&row.path) == Some(row.made_ms),
    });
    Ok(rows)
}

/// How many bytes of each drive the session's folders take, its own worktree among them; a
/// folder that cannot be counted is left out.
pub(crate) async fn space(core: &Core, id: &SessionId) -> anyhow::Result<HashMap<String, u64>> {
    let mut folders: Vec<PathBuf> = present(core, id)
        .await?
        .into_iter()
        .map(|row| row.path)
        .collect();
    if let Ok(Session {
        worktree: Some(_),
        workdir,
        ..
    }) = core.session(id).await
    {
        folders.push(workdir.into());
    }
    let mut on: HashMap<String, u64> = HashMap::new();
    for folder in folders {
        if let (Some(drive), Some(bytes)) =
            (drive_of(&folder), size(&folder, LONG_SIZE_TIMEOUT).await)
        {
            *on.entry(drive).or_default() += bytes;
        }
    }
    Ok(on)
}

/// The size of all files in the folder. Links are not followed.
async fn size(folder: &Path, limit: Duration) -> Option<u64> {
    let mut left = vec![folder.to_path_buf()];
    let (done, counted) = tokio::sync::oneshot::channel();
    // Not `spawn_blocking`: the runtime waits for those before the core can exit.
    let counting = std::thread::Builder::new()
        .name("folder-size".into())
        .spawn(move || {
            let mut bytes = 0;
            while let Some(folder) = left.pop() {
                if done.is_closed() {
                    return;
                }
                let Ok(entries) = std::fs::read_dir(folder) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let Ok(metadata) = entry.metadata() else {
                        continue;
                    };
                    if metadata.is_dir() {
                        left.push(entry.path());
                    } else if metadata.is_file() {
                        bytes += metadata.len();
                    }
                }
            }
            let _ = done.send(bytes);
        });
    if let Err(err) = counting {
        tracing::warn!("cannot count the size of a folder: {err}");
        return None;
    }
    tokio::time::timeout(limit, counted).await.ok()?.ok()
}

/// The shell commands running now that add a worktree by its name.
#[derive(Default)]
pub(crate) struct Commands(Mutex<Vec<Running>>);

struct Running {
    session: SessionId,
    chat: ThreadId,
    call: String,
    adds: Vec<Added>,
    /// The worktrees that are not this command's.
    others: HashSet<String>,
}

/// One of git's worktrees, as its files describe it.
#[derive(Debug, Clone)]
struct Listed {
    path: PathBuf,
    key: String,
    branch: Option<String>,
    made_ms: i64,
}

impl Listed {
    fn named_by(&self, adds: &[Added]) -> bool {
        adds.iter().any(|added| match added {
            Added::Folder(name) => self
                .path
                .file_name()
                .is_some_and(|own| own.to_string_lossy().to_lowercase() == name.to_lowercase()),
            Added::Branch(name) => self.branch.as_ref() == Some(name),
        })
    }
}

impl Commands {
    pub async fn begin(&self, session: &SessionId, chat: &ThreadId, workdir: &str, ask: &HookAsk) {
        let Some((call, adds)) = adding(ask) else {
            return;
        };
        let Some(listed) = list(workdir).await else {
            return;
        };
        self.running().push(Running {
            session: session.clone(),
            chat: chat.clone(),
            call,
            adds,
            others: listed.into_iter().map(|worktree| worktree.key).collect(),
        });
    }

    /// Records the worktrees the command added.
    pub async fn end(&self, core: &Core, chat: &ThreadId, workdir: &str, ask: &HookAsk) {
        if adding(ask).is_none() {
            return;
        }
        let listed = list(workdir).await;
        let (session, added) = {
            let mut running = self.running();
            let at = running
                .iter()
                .position(|one| one.chat == *chat && Some(&one.call) == ask.call.as_ref());
            let Some(ended) = at.map(|at| running.swap_remove(at)) else {
                return;
            };
            let mut added = listed.unwrap_or_default();
            added.retain(|worktree| {
                !ended.others.contains(&worktree.key) && worktree.named_by(&ended.adds)
            });
            added.retain(|worktree| {
                let shared = running.iter().any(|other| {
                    other.session != ended.session
                        && !other.others.contains(&worktree.key)
                        && worktree.named_by(&other.adds)
                });
                if shared {
                    tracing::info!(path = %worktree.path.display(), "two sessions may have added this worktree");
                }
                // Nobody else can have added it, or it is not to be told who did.
                for other in running.iter_mut() {
                    other.others.insert(worktree.key.clone());
                }
                !shared
            });
            (ended.session, added)
        };
        for Listed { path, made_ms, .. } in added {
            let (id, folder) = (session.clone(), path.clone());
            let recorded = core
                .store
                .call(move |db| store::add_worktree(db, &id, &folder, made_ms))
                .await;
            match recorded {
                Ok(true) => {
                    tracing::info!(session = %session.0, path = %path.display(), "the session added a worktree")
                }
                Ok(false) => {}
                Err(err) => tracing::error!("recording {} failed: {err:#}", path.display()),
            }
        }
    }

    /// The chat's Claude is gone, and its commands with it.
    pub fn forget(&self, chat: &ThreadId) {
        self.running().retain(|one| one.chat != *chat);
    }

    fn running(&self) -> MutexGuard<'_, Vec<Running>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn adding(ask: &HookAsk) -> Option<(String, Vec<Added>)> {
    let call = ask.call.clone()?;
    let command = ask.input.get("command")?.as_str()?;
    let shell = if ask.tool == "PowerShell" {
        Shell::PowerShell
    } else {
        Shell::Bash
    };
    let adds = worktrees_added(command, shell);
    (!adds.is_empty()).then_some((call, adds))
}

/// The worktrees git has added to the repository of a folder, read from git's own files, as a
/// command waits for this. `None` when they cannot be read.
async fn list(folder: &str) -> Option<Vec<Listed>> {
    let folder = PathBuf::from(folder);
    let read = tokio::task::spawn_blocking(move || {
        let git = git_dir(&folder)?;
        let common = match std::fs::read_to_string(git.join("commondir")) {
            Ok(common) => git.join(common.trim()),
            Err(_) => git,
        };
        let entries = match std::fs::read_dir(common.join("worktrees")) {
            Ok(entries) => entries,
            // Git makes the folder with the first worktree.
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Some(Vec::new()),
            Err(_) => return None,
        };
        Some(entries.flatten().filter_map(|e| entry(&e.path())).collect())
    });
    read.await.ok().flatten()
}

/// Where git keeps what it knows of the repository or worktree at `folder`.
fn git_dir(folder: &Path) -> Option<PathBuf> {
    let git = folder.join(".git");
    if git.is_dir() {
        return Some(git);
    }
    let text = std::fs::read_to_string(git).ok()?;
    Some(folder.join(text.strip_prefix("gitdir:")?.trim()))
}

fn entry(dir: &Path) -> Option<Listed> {
    let link = std::fs::read_to_string(dir.join("gitdir")).ok()?;
    let link = dir.join(link.trim());
    let path = link.parent()?;
    let path = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let head = std::fs::read_to_string(dir.join("HEAD")).unwrap_or_default();
    let made = std::fs::metadata(dir).ok()?.created().ok()?;
    Some(Listed {
        key: path_key(&path),
        path,
        branch: head
            .trim()
            .strip_prefix("ref: refs/heads/")
            .map(str::to_owned),
        made_ms: made.duration_since(UNIX_EPOCH).ok()?.as_millis() as i64,
    })
}

/// When git made its entry for the worktree at `path`, which must be the one there now.
fn made_ms(path: &Path) -> Option<i64> {
    let entry = entry(&git_dir(path)?)?;
    (entry.key == path_key(path)).then_some(entry.made_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_size_counts_all_files_and_follows_no_link() {
        let dir = tempfile::tempdir().unwrap();
        let (inside, outside) = (dir.path().join("in"), dir.path().join("out"));
        std::fs::create_dir_all(inside.join("deep")).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(inside.join("a"), "123").unwrap();
        std::fs::write(inside.join("deep").join("b"), "4567").unwrap();
        std::fs::write(outside.join("c"), "not counted").unwrap();
        let mut mklink = std::process::Command::new("cmd");
        mklink.args(["/c", "mklink", "/J"]);
        mklink.args([inside.join("link"), outside]);
        let linked = feresa_agents::spawn_alone_std(&mut mklink).unwrap().wait();
        assert!(linked.unwrap().success());
        assert_eq!(size(&inside, SIZE_TIMEOUT).await, Some(7));
        assert_eq!(size(&dir.path().join("gone"), SIZE_TIMEOUT).await, Some(0));
    }
}
