//! Feresa's own records of a session: its chats with everything in them, its terminals and its
//! issue drafts, under the ids they have.

use std::collections::HashSet;
use std::ops::Deref;
use std::path::{Path, PathBuf};

use anyhow::{Context, ensure};
use feresa_agents::claude::is_conversation_id;
use feresa_protocol::{
    GithubLink, IssueDraft, Item, ItemBody, ProjectId, Session, SessionId, Terminal, TerminalId,
    TerminalStatus, Thread, ThreadId, ThreadMeta, ThreadStatus, Worktree,
};
use rusqlite::{Connection, Transaction};
use serde::{Deserialize, Serialize};

use super::carried::{self, FilesUndo, Install, Limits, Replaces, is_real_folder, read_list};
use super::conversations::files_in;
use super::work::Landed;
use crate::TERMINALS_DIR;
use crate::git::is_ref_name;
use crate::handlers::images::{self, IMAGES_DIR};
use crate::local_issues::with_title_of_now;
use crate::store::{drafts, is_id, items, outside, projects, sessions, terminals, threads};
use crate::worktrees::path_key;

const NAME: &str = "files";
const LIST: &str = "records.json";
/// Far more than a session has, and little enough to hold in memory.
const LONGEST_LIST: u64 = 256 * 1024 * 1024;
const MOST_RECORDS: usize = 10_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Records {
    pub session: Session,
    pub branch_reused: bool,
    /// What the worktree a folder session gets there is compared with: `Work::base`, for the
    /// sender to fill in.
    pub base: Option<String>,
    pub threads: Vec<ThreadRecord>,
    pub terminals: Vec<TerminalRecord>,
    pub drafts: Vec<IssueDraft>,
    /// Its agents have read what a stranger wrote on GitHub, for a Feresa that does not know
    /// `outside_read`.
    #[serde(default)]
    pub read_outside: bool,
    /// What they read.
    #[serde(default)]
    pub outside_read: Vec<String>,
    /// The code of others' pull requests in it.
    #[serde(default)]
    pub outside_code: Vec<outside::Pull>,
    #[serde(default)]
    pub outside_commits: Vec<outside::Known>,
    /// `None` from a Feresa that keeps none.
    #[serde(default)]
    pub outside_undecided: Option<Vec<outside::Undecided>>,
    /// The calls that gave its agents a stranger's text, the newest first.
    #[serde(default)]
    pub outside_calls: Vec<String>,
    #[serde(default)]
    pub outside_printed: Vec<outside::Printed>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThreadRecord {
    pub thread: Thread,
    pub seq: u64,
    pub meta: ThreadMeta,
    pub items: Vec<Item>,
    /// Its turn was cut off and can be carried on: by itself, or for a chat that failed, by
    /// Retry.
    pub cut_off: bool,
}

/// A terminal without its shell, which is each device's own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TerminalRecord {
    pub id: TerminalId,
    pub session_id: SessionId,
    pub title: String,
    pub created_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// Records that no other session here lays claim to, which only `clash` can say.
#[derive(Debug, Clone)]
pub struct Cleared(Records);

impl Deref for Cleared {
    type Target = Records;

    fn deref(&self) -> &Records {
        &self.0
    }
}

pub fn read(db: &Connection, id: &SessionId) -> anyhow::Result<Records> {
    let mut session = sessions::get(db, id)?.context("the session is gone")?;
    // Only the project's folder is packed; a worktree the chats made stays on this device.
    if session.works_in.take().is_some() {
        session.branch = None;
    }
    let drafts = drafts::of_session(db, id)?;
    let threads = threads::list(db, id)?
        .into_iter()
        .map(|thread| {
            let mut stored = items::load(db, &thread.id)?;
            for item in &mut stored.items {
                // Claude can change a draft that a chat of another session made. That one stays.
                if let ItemBody::IssueDraft { draft_id, .. } = &mut item.body {
                    draft_id.take_if(|id| !drafts.iter().any(|draft| draft.id == *id));
                }
            }
            let cut_off = threads::in_a_turn(thread.status, &stored.items)
                || (thread.status == ThreadStatus::Failed && threads::resumable(db, &thread.id)?);
            Ok(ThreadRecord {
                seq: stored.seq,
                meta: stored.meta,
                items: stored.items,
                cut_off,
                thread,
            })
        })
        .collect::<anyhow::Result<_>>()?;
    let terminals = terminals::of_session(db, id)?
        .into_iter()
        .map(|terminal| TerminalRecord {
            id: terminal.id,
            session_id: terminal.session_id,
            title: terminal.title,
            created_ms: terminal.created_ms,
            host: terminal.host,
        })
        .collect();
    let read = outside::was_read(db, id)?;
    Ok(Records {
        branch_reused: sessions::reuses_branch(db, id)?,
        base: None,
        threads,
        terminals,
        drafts,
        read_outside: !read.is_empty(),
        outside_read: read,
        outside_code: outside::code_of(db, id)?,
        outside_commits: outside::commits_in(db, id)?,
        outside_undecided: Some(outside::undecided_in(db, id)?),
        outside_calls: outside::calls_that_gave(db, id)?,
        outside_printed: outside::printed(db, id)?,
        session,
    })
}

/// The records as ones that can be installed, or which of their ids another session uses
/// already, in words for the owner of the device that is sending.
pub fn clash(db: &Connection, records: Records) -> anyhow::Result<Result<Cleared, String>> {
    check(&records)?;
    Ok(match taken_id(db, &records)? {
        Some(why) => Err(why),
        None => Ok(Cleared(records)),
    })
}

fn taken_id(db: &Connection, records: &Records) -> anyhow::Result<Option<String>> {
    let id = &records.session.id;
    for ThreadRecord { thread, .. } in &records.threads {
        if threads::get(db, &thread.id)?.is_some_and(|there| there.session_id != *id) {
            return Ok(Some(taken("chat", &thread.title)));
        }
        let Some(conversation) = &thread.agent_session_id else {
            continue;
        };
        let others = threads::of_conversation(db, conversation)?;
        if others.iter().any(|there| there.session_id != *id) {
            return Ok(Some(taken("conversation of", &thread.title)));
        }
    }
    for terminal in &records.terminals {
        if terminals::session_of(db, &terminal.id)?.is_some_and(|there| there != *id) {
            return Ok(Some(taken("terminal", &terminal.title)));
        }
    }
    for draft in &records.drafts {
        let Some(there) = drafts::get(db, &draft.id)? else {
            continue;
        };
        let thread = match &there.thread_id {
            Some(thread) => threads::get(db, thread)?,
            None => None,
        };
        if thread.is_none_or(|thread| thread.session_id != *id) {
            return Ok(Some(taken("issue draft", &draft.title)));
        }
    }
    Ok(None)
}

fn taken(what: &str, title: &str) -> String {
    format!("The {what} \u{201C}{title}\u{201D} is already part of another session there.")
}

/// Puts the session in the database, running on this device in the folder its work landed in, in
/// place of the older copy of it here. One that runs here at this epoch already was written by
/// an earlier go, and stays as it is by now. The caller commits, so that how far the move came is
/// saved by the same commit.
pub fn write(
    tx: &Transaction<'_>,
    records: &Records,
    at: &Landed,
    project: &ProjectId,
    epoch: u64,
) -> anyhow::Result<Session> {
    check(records)?;
    let sent = &records.session;
    let older = sessions::get(tx, &sent.id)?;
    if let Some((place, known)) = sessions::place(tx, &sent.id)? {
        if place.is_here() && known == epoch {
            return older.context("the session is gone");
        }
        ensure!(
            known <= epoch,
            "this device has a newer copy of the session"
        );
    }
    let project_folder = projects::path(tx, project)?.context("the project is gone")?;
    let in_project = path_key(&at.folder) == path_key(Path::new(&project_folder));
    let worktree = (!in_project).then(|| Worktree {
        branch: at.branch.clone(),
        base: base(records).unwrap_or(&at.branch).to_owned(),
        made_by_feresa: true,
    });
    // On its own old branch, this device knows best whose that was.
    let same_branch = older
        .and_then(|older| older.worktree)
        .is_some_and(|worktree| worktree.branch == at.branch);
    let branch_reused = if same_branch {
        sessions::reuses_branch(tx, &sent.id)?
    } else {
        records.branch_reused || !at.made_branch
    };
    let workdir = at
        .folder
        .to_str()
        .context("the session's folder is not valid text")?;
    let now = |link: &GithubLink| with_title_of_now(tx, project, link.clone());
    drafts::remove_of_session(tx, &sent.id)?;
    sessions::replace(
        tx,
        &Session {
            project_id: project.clone(),
            workdir: workdir.to_owned(),
            worktree,
            branch: Some(at.branch.clone()),
            issue: sent.issue.as_ref().map(now).transpose()?,
            more_issues: sent
                .more_issues
                .iter()
                .map(now)
                .collect::<anyhow::Result<_>>()?,
            ..sent.clone()
        },
        branch_reused && !in_project,
        epoch,
    )?;
    for pull in &records.outside_code {
        outside::take_code(tx, &sent.id, pull)?;
    }
    for printed in &records.outside_printed {
        outside::print_code(tx, &sent.id, printed)?;
    }
    // Last, as keeping the code names that as the newest read.
    outside::has_read(tx, &sent.id, &records.outside_read)?;
    for call in records.outside_calls.iter().rev() {
        outside::gave(tx, &sent.id, call, &records.outside_read)?;
    }
    outside::take_commits(
        tx,
        &records.outside_commits,
        records.outside_undecided.as_deref(),
    )?;
    for record in &records.threads {
        write_thread(tx, record)?;
    }
    if !records.terminals.is_empty() {
        let shell = crate::terminals::shell_program();
        for terminal in &records.terminals {
            terminals::insert(
                tx,
                &Terminal {
                    id: terminal.id.clone(),
                    session_id: terminal.session_id.clone(),
                    title: terminal.title.clone(),
                    shell: shell.clone(),
                    host: terminal.host.clone(),
                    status: TerminalStatus::Exited,
                    exit_code: None,
                    created_ms: terminal.created_ms,
                },
            )?;
        }
    }
    for draft in &records.drafts {
        drafts::insert(
            tx,
            &IssueDraft {
                project_id: project.clone(),
                posted: draft.posted.as_ref().map(now).transpose()?,
                ..draft.clone()
            },
        )?;
    }
    sessions::get(tx, &sent.id)?.context("a session just added vanished")
}

fn write_thread(db: &Connection, record: &ThreadRecord) -> anyhow::Result<()> {
    let thread = &record.thread;
    let failed = thread.status == ThreadStatus::Failed;
    threads::insert(db, thread, failed && record.cut_off)?;
    let rows = record
        .items
        .iter()
        .enumerate()
        .map(|(pos, item)| {
            Ok(items::Row {
                item_id: item.id.0.clone(),
                pos: u32::try_from(pos)?,
                json: serde_json::to_string(item)?,
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let meta = serde_json::to_string(&record.meta)?;
    items::save_in(db, &thread.id, record.seq, &meta, &rows, None)
}

/// What the session's work is compared with there.
fn base(records: &Records) -> Option<&str> {
    match &records.session.worktree {
        Some(worktree) => Some(&worktree.base),
        None => records.base.as_ref().or(records.session.branch.as_ref()),
    }
    .map(String::as_str)
}

/// Refuses records that would reach beyond their own session. The ids become file names, a
/// program argument and the name of a git ref, and the base an argument of git's.
fn check(records: &Records) -> anyhow::Result<()> {
    let id = &records.session.id;
    ensure!(is_id(&id.0), "the session's id is not one Feresa made");
    ensure!(
        records.threads.len() + records.terminals.len() + records.drafts.len() <= MOST_RECORDS,
        "the session has too many chats, terminals and drafts"
    );
    ensure!(
        base(records).is_none_or(is_ref_name),
        "the branch the session is compared with has a name git does not allow"
    );
    let drafts: HashSet<_> = records.drafts.iter().map(|draft| &draft.id).collect();
    let mut chats = HashSet::new();
    for ThreadRecord { thread, items, .. } in &records.threads {
        ensure!(thread.session_id == *id, "a chat names another session");
        ensure!(is_id(&thread.id.0), "a chat's id is not one Feresa made");
        ensure!(
            thread
                .agent_session_id
                .as_deref()
                .is_none_or(is_conversation_id),
            "a conversation's id is not one its agent made"
        );
        for item in items {
            match &item.body {
                ItemBody::UserMessage { images, .. } => ensure!(
                    images
                        .iter()
                        .all(|image| images::media_type(&image.id).is_some()),
                    "an image's id is not one Feresa made"
                ),
                ItemBody::IssueDraft {
                    draft_id: Some(id), ..
                } => ensure!(
                    drafts.contains(id),
                    "a chat shows an issue draft of another session"
                ),
                _ => {}
            }
        }
        chats.insert(&thread.id);
    }
    for terminal in &records.terminals {
        ensure!(
            terminal.session_id == *id,
            "a terminal names another session"
        );
        ensure!(
            is_id(&terminal.id.0),
            "a terminal's id is not one Feresa made"
        );
    }
    for draft in &records.drafts {
        ensure!(
            drafts::is_id(&draft.id),
            "an issue draft's id is not one Feresa made"
        );
        ensure!(
            draft
                .thread_id
                .as_ref()
                .is_some_and(|id| chats.contains(id)),
            "an issue draft names another session"
        );
    }
    Ok(())
}

/// Packs the records with the chats' images and the terminals' history into a folder. Blocks.
pub fn pack(records: &Records, data_dir: &Path, into: &Path) -> anyhow::Result<()> {
    check(records)?;
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    for ThreadRecord { thread, .. } in &records.threads {
        let folder = images_of(&thread.id);
        let images = data_dir.join(&folder);
        if is_real_folder(&images) {
            files_in(&images, &folder, &mut files)?;
        }
    }
    files.retain(|(path, _)| {
        let name = path.rsplit('/').next();
        name.is_some_and(|name| images::media_type(name).is_some())
    });
    for terminal in &records.terminals {
        let log = log_of(&terminal.id);
        files.push((log.clone(), data_dir.join(log)));
    }
    let left_out = carried::pack(&files, None, &Limits::NONE, into, NAME)?.left_out;
    ensure!(left_out.is_empty(), "cannot send {}", left_out.join(", "));
    let list = serde_json::to_vec(records)?;
    ensure!(
        list.len() as u64 <= LONGEST_LIST,
        "the session's chats are too long to send"
    );
    std::fs::write(into.join(LIST), list)?;
    Ok(())
}

pub fn unpack(from: &Path) -> anyhow::Result<Records> {
    let list = read_list(&from.join(LIST), LONGEST_LIST)?;
    // The parser's own words can quote the chat.
    let records = serde_json::from_slice(&list)
        .ok()
        .context("the session's records cannot be read")?;
    check(&records)?;
    Ok(records)
}

/// Puts the images and the terminals' history into the data folder, and nothing else that was
/// packed beside them. What they replace is kept under `aside`. `record` gets the way back
/// before the first change. Blocks.
pub fn install_files(
    from: &Path,
    records: &Cleared,
    data_dir: &Path,
    aside: &Path,
    record: impl FnOnce(&FilesUndo) -> anyhow::Result<()>,
) -> anyhow::Result<FilesUndo> {
    let logs: HashSet<_> = records.terminals.iter().map(|t| log_of(&t.id)).collect();
    let images: HashSet<_> = records
        .threads
        .iter()
        .map(|record| images_of(&record.thread.id))
        .collect();
    let belongs = |path: &str, _| {
        let image = |(folder, name): (&str, &str)| {
            images.contains(folder) && images::media_type(name).is_some()
        };
        ensure!(
            logs.contains(path) || path.rsplit_once('/').is_some_and(image),
            "{path:?} does not belong to this session"
        );
        Ok(())
    };
    let install = Install {
        from,
        name: NAME,
        root: data_dir,
        under: "",
        aside,
        replaces: Replaces::Anything,
        keeps_unless_continued: false,
    };
    carried::install(&install, belongs, record)
}

fn images_of(thread: &ThreadId) -> String {
    format!("{IMAGES_DIR}/{}", thread.0)
}

fn log_of(terminal: &TerminalId) -> String {
    format!("{TERMINALS_DIR}/{}.log", terminal.0)
}
