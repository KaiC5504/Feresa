//! What a session made besides its own worktree: the worktrees its commands added, a folder for
//! temporary files, and the folder of a chat without a project. A folder counts only when it is certain that the session made it, as
//! these are what goes with the session.

pub(crate) mod agents;
pub(crate) mod asked;
mod remove;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use feresa_agents::driver::{HookAsk, HookPoint};
use feresa_protocol::{Session, SessionId, ThreadId};
use serde_json::Value;

use crate::commands::Shell;
use crate::guard::{Added, worktrees_added};
use crate::load::drive_of;
use crate::store::made as store;
pub use crate::store::made::Kind;
use crate::worktrees::path_key;
use crate::{Core, lock};
pub use remove::{Agreed, Outcome, Scope, Why, remove};
pub(crate) use remove::{Found, drop_temp, found, holds, in_temp, is_apart, kept_by, remove_alone};

/// Holds the session's id, in git's own folder for a worktree the session made.
const MARK: &str = "feresa-session";
/// Claude Code's own tool that makes a worktree and has the chat work in it.
pub(crate) const ENTER_WORKTREE: &str = "EnterWorktree";
/// Claude Code's own files in a session's temp folder.
pub(crate) const CLAUDES_OWN: &str = "claude";
/// For a size someone waits for, unless the config says otherwise.
pub(crate) const SIZE_TIMEOUT: Duration = Duration::from_secs(10);
/// For a size nobody waits for.
pub(crate) const LONG_SIZE_TIMEOUT: Duration = Duration::from_secs(5 * 60);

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
            store::add(db, &session, &made, Kind::Temp)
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
    let sized = present(core, id)
        .await?
        .into_iter()
        .map(async |row| OwnFolder {
            bytes: size(&row.path, core.config.size_timeout).await,
            path: row.path,
            kind: row.kind,
        });
    Ok(futures_util::future::join_all(sized).await)
}

pub(crate) async fn present(core: &Core, id: &SessionId) -> anyhow::Result<Vec<store::Row>> {
    core.commands.look_again(core, id).await;
    let own = id.clone();
    let mut rows = core.store.call(move |db| store::of(db, &own)).await?;
    rows.retain(|row| match row.kind {
        Kind::Temp | Kind::Chat => row.path.is_dir(),
        Kind::Worktree => is_marked(&row.path, id),
    });
    Ok(rows)
}

/// How many bytes of each drive the session's folders take, its own worktree among them; a
/// folder that cannot be counted is left out.
pub(crate) async fn space(core: &Core, id: &SessionId) -> anyhow::Result<HashMap<String, u64>> {
    let made = present(core, id).await?.into_iter();
    let mut folders: Vec<PathBuf> = made.map(|row| row.path).collect();
    if let Ok(Session {
        worktree: Some(_),
        workdir,
        ..
    }) = core.session(id).await
    {
        folders.push(workdir.into());
    }
    let mut on: HashMap<String, u64> = HashMap::new();
    let outer = folders.clone();
    let inside = |folder: &PathBuf| outer.iter().any(|o| o != folder && folder.starts_with(o));
    for folder in folders.into_iter().filter(|folder| !inside(folder)) {
        if let (Some(drive), Some(bytes)) =
            (drive_of(&folder), size(&folder, LONG_SIZE_TIMEOUT).await)
        {
            *on.entry(drive).or_default() += bytes;
        }
    }
    Ok(on)
}

/// The size of all files in the folder. Links are not followed.
pub(crate) async fn size(folder: &Path, limit: Duration) -> Option<u64> {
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

/// The commands and calls of `ENTER_WORKTREE` running now that add a worktree.
#[derive(Default)]
pub(crate) struct Commands {
    running: Mutex<Vec<Running>>,
    /// One look at a time: until it has recorded what it found, another would find nothing.
    looking: tokio::sync::Mutex<()>,
}

struct Running {
    session: SessionId,
    chat: ThreadId,
    call: String,
    workdir: PathBuf,
    /// The call has been answered while its command goes on.
    in_background: bool,
    adds: Vec<Added>,
    /// The worktrees that are not this command's.
    others: HashSet<String>,
}

/// One of git's worktrees, as its files describe it.
#[derive(Debug, Clone)]
pub(crate) struct Listed {
    pub path: PathBuf,
    pub key: String,
    pub branch: Option<String>,
    /// Git's own folder for it.
    pub entry: PathBuf,
}

impl Listed {
    /// Whether one of the commands gives this folder or branch by its name.
    fn named_by(&self, adds: &[Added]) -> bool {
        let folder = self.path.file_name().unwrap_or_default().to_string_lossy();
        adds.iter()
            .filter(|added| !added.is_unnamed())
            .any(|added| {
                let in_folder = |name: &String| name.to_lowercase() == folder.to_lowercase();
                added.folder.as_ref().is_none_or(in_folder)
                    && (added.branch.is_none() || added.branch == self.branch)
            })
    }
}

impl Commands {
    pub async fn begin(
        &self,
        core: &Core,
        session: &SessionId,
        chat: &ThreadId,
        workdir: &str,
        ask: &HookAsk,
    ) {
        let Some(call) = ask.call.clone() else {
            return;
        };
        let adds = if ask.tool == ENTER_WORKTREE {
            // Its answer tells which.
            vec![Added::default()]
        } else if let Some(command) = ask.input.get("command").and_then(Value::as_str) {
            let cwd = ask.cwd.to_string_lossy();
            let temp = temp_dir(core, session);
            worktrees_added(command, Shell::of(&ask.tool), &cwd, Some(temp))
        } else {
            return;
        };
        if adds.is_empty() {
            return;
        }
        let Some(listed) = list(Path::new(workdir)).await else {
            return;
        };
        self.running().push(Running {
            session: session.clone(),
            chat: chat.clone(),
            call,
            workdir: workdir.into(),
            in_background: false,
            adds,
            others: listed.into_iter().map(|worktree| worktree.key).collect(),
        });
    }

    /// Records the worktrees the command added.
    pub async fn end(&self, core: &Core, chat: &ThreadId, workdir: &str, ask: &HookAsk) {
        let is_it = |one: &Running| one.chat == *chat && Some(&one.call) == ask.call.as_ref();
        if !self.running().iter().any(is_it) {
            return;
        }
        // The owner, or the time it took, can have put it there too.
        let goes_on = ask.point == HookPoint::AfterTool
            && (ask.input["run_in_background"] == true
                || ask.output["backgroundTaskId"].is_string());
        let listed = list(Path::new(workdir)).await;
        let (session, added) = {
            let mut running = self.running();
            let at = running.iter().position(is_it);
            let Some(mut ended) = at.map(|at| running.swap_remove(at)) else {
                return;
            };
            let mut new = listed.unwrap_or_default();
            if was_in_the_way(&ask.output) {
                new.clear();
            }
            new.retain(|worktree| !ended.others.contains(&worktree.key));
            let entered = (ask.tool == ENTER_WORKTREE).then(|| {
                let path = ask.output["worktreePath"].as_str().unwrap_or_default();
                path_key(Path::new(path))
            });
            let (mut added, unnamed): (Vec<_>, Vec<_>) =
                new.into_iter().partition(|worktree| match &entered {
                    Some(entered) => worktree.key == *entered,
                    None => worktree.named_by(&ended.adds),
                });
            if entered.is_none() && ended.adds.iter().any(Added::is_unnamed) {
                let temp = path_key(&temp_dir(core, &ended.session));
                let only = the_unnamed(&ended, unnamed, &mut running);
                added.extend(only.filter(|one| {
                    // The command's own can be gone again, or be in another repository.
                    let is_its = holds(&temp, &one.key) || says_it_added(&ask.output, one);
                    is_its && ask.point == HookPoint::AfterTool && !said_fatal(&ask.output)
                }));
            }
            let keys: Vec<String> = added.iter().map(|one| one.key.clone()).collect();
            keep_unshared(&mut added, &ended.session, &mut running);
            let session = ended.session.clone();
            if goes_on {
                ended.others.extend(keys);
                ended.in_background = true;
                running.push(ended);
            }
            (session, added)
        };
        for worktree in added {
            record(core, &session, worktree).await;
        }
    }

    /// Records the worktrees that the session's commands in the background have added by now.
    pub async fn look_again(&self, core: &Core, session: &SessionId) {
        let is_it = |one: &Running| one.in_background && one.session == *session;
        if !self.running().iter().any(is_it) {
            return;
        }
        let _looking = self.looking.lock().await;
        let mut folders: Vec<PathBuf> = Vec::new();
        for one in self.running().iter().filter(|one| is_it(one)) {
            if !folders.contains(&one.workdir) {
                folders.push(one.workdir.clone());
            }
        }
        for folder in folders {
            let Some(mut added) = list(&folder).await else {
                continue;
            };
            {
                let mut running = self.running();
                added.retain(|worktree| {
                    let mut its = running.iter().filter(|one| is_it(one));
                    its.any(|one| {
                        !one.others.contains(&worktree.key) && worktree.named_by(&one.adds)
                    })
                });
                keep_unshared(&mut added, session, &mut running);
            }
            for worktree in added {
                record(core, session, worktree).await;
            }
        }
    }

    /// A command in the background has ended, so that a worktree added later is not its.
    pub async fn ended(&self, core: &Core, session: &SessionId, chat: &ThreadId, call: &str) {
        let is_it = |one: &Running| one.in_background && one.chat == *chat && one.call == call;
        if self.running().iter().any(is_it) {
            self.look_again(core, session).await;
            self.running().retain(|one| !is_it(one));
        }
    }

    /// The chat's Claude is gone, and its commands with it.
    pub fn forget(&self, chat: &ThreadId) {
        self.running().retain(|one| one.chat != *chat);
    }

    fn running(&self) -> MutexGuard<'_, Vec<Running>> {
        lock(&self.running)
    }
}

async fn record(core: &Core, session: &SessionId, Listed { path, entry, .. }: Listed) {
    let (id, folder) = (session.clone(), path.clone());
    let recorded = core
        .store
        .call(move |db| {
            std::fs::write(entry.join(MARK), &id.0)?;
            store::add_worktree(db, &id, &folder)
        })
        .await;
    match recorded {
        Ok(true) => {
            tracing::info!(session = %session.0, path = %path.display(), "the session added a worktree")
        }
        Ok(false) => {}
        Err(err) => tracing::error!("recording {} failed: {err:#}", path.display()),
    }
}

/// Leaves out the worktrees that a command of another session may have added as well.
fn keep_unshared(added: &mut Vec<Listed>, session: &SessionId, running: &mut [Running]) {
    added.retain(|worktree| {
        let shared = running.iter().any(|other| {
            other.session != *session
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
}

/// The worktree of a command that does not tell its name: the only new one that no other session's
/// command names, while none of those adds one without a name too.
fn the_unnamed(ended: &Running, mut new: Vec<Listed>, running: &mut [Running]) -> Option<Listed> {
    let mut theirs = running
        .iter_mut()
        .filter(|one| one.session != ended.session);
    let mut unsure = false;
    for other in theirs.by_ref() {
        new.retain(|worktree| {
            other.others.contains(&worktree.key) || !worktree.named_by(&other.adds)
        });
        if other.adds.iter().any(Added::is_unnamed) {
            unsure = true;
            // Nor may the other take it for its own when it ends.
            other.others.extend(new.iter().map(|one| one.key.clone()));
        }
    }
    new.pop().filter(|_| new.is_empty() && !unsure)
}

fn said_fatal(output: &Value) -> bool {
    says(output, &|line| line.starts_with("fatal:"))
}

/// Whether git told of adding a worktree on this one's branch, as no two are on the same.
fn says_it_added(output: &Value, worktree: &Listed) -> bool {
    worktree.branch.as_ref().is_some_and(|branch| {
        let branch = format!("'{branch}'");
        says(output, &|line| {
            line.starts_with("Preparing worktree (") && line.contains(&branch)
        })
    })
}

/// Whether git refused to add a worktree as its folder or branch was there already: one that
/// showed up meanwhile is then someone else's.
fn was_in_the_way(output: &Value) -> bool {
    says(output, &|line| {
        line.starts_with("fatal:") && line.contains(" already ")
    })
}

fn says(output: &Value, what: &dyn Fn(&str) -> bool) -> bool {
    match output {
        Value::String(text) => text.lines().any(|line| what(line.trim_start())),
        Value::Object(fields) => fields.values().any(|field| says(field, what)),
        _ => false,
    }
}

/// The worktrees git has added to the repository of a folder, read from git's own files, as a
/// command waits for this. `None` when they cannot be read.
pub(crate) async fn list(folder: &Path) -> Option<Vec<Listed>> {
    let folder = folder.to_path_buf();
    let read = tokio::task::spawn_blocking(move || read_list(&folder));
    read.await.ok().flatten()
}

pub(crate) fn read_list(folder: &Path) -> Option<Vec<Listed>> {
    let git = git_dir(folder)?;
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
}

/// The branch the repository or worktree at `folder` is on, from git's own files.
pub(crate) fn branch_at(folder: &Path) -> Option<String> {
    branch_in(&git_dir(folder)?)
}

fn branch_in(git: &Path) -> Option<String> {
    let head = std::fs::read_to_string(git.join("HEAD")).ok()?;
    let branch = head.trim().strip_prefix("ref: refs/heads/")?;
    Some(branch.to_owned())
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
    Some(Listed {
        key: path_key(&path),
        path,
        branch: branch_in(dir),
        entry: dir.to_path_buf(),
    })
}

/// Whether the worktree at `path` is the one the session made. One made again there since has a
/// new entry, without the mark; its time would not tell, as Windows gives a name used again within
/// 15 s the time it had before.
pub(crate) fn is_marked(path: &Path, id: &SessionId) -> bool {
    let marked = || {
        let entry = entry(&git_dir(path)?)?;
        let mark = std::fs::read_to_string(entry.entry.join(MARK)).ok()?;
        Some(entry.key == path_key(path) && mark == id.0)
    };
    marked().unwrap_or(false)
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
        assert_eq!(size(&inside, LONG_SIZE_TIMEOUT).await, Some(7));
        assert_eq!(
            size(&dir.path().join("gone"), LONG_SIZE_TIMEOUT).await,
            Some(0)
        );
    }
}
