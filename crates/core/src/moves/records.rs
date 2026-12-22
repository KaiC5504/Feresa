//! Feresa's own records of a session: its chats with everything in them, its terminals and its
//! issue drafts, under the ids they have.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, ensure};
use feresa_protocol::{
    IssueDraft, Item, ProjectId, Session, SessionId, Terminal, TerminalId, TerminalStatus, Thread,
    ThreadId, ThreadMeta, ThreadStatus, Worktree,
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::carried::{self, FilesUndo, Install, is_plain};
use super::conversations::files_in;
use super::work::Landed;
use crate::handlers::images::IMAGES_DIR;
use crate::store::{drafts, items, projects, sessions, terminals, threads};
use crate::worktrees::path_key;
use crate::{TERMINALS_DIR, prefs};

const NAME: &str = "files";
const LIST: &str = "records.json";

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
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThreadRecord {
    pub thread: Thread,
    pub seq: u64,
    pub meta: ThreadMeta,
    pub items: Vec<Item>,
    /// The owner's own choice of Remote Control for this chat, once made.
    pub remote: Option<bool>,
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
}

pub fn read(db: &Connection, id: &SessionId) -> anyhow::Result<Records> {
    let session = sessions::get(db, id)?.context("the session is gone")?;
    let threads = threads::list(db, id)?
        .into_iter()
        .map(|thread| {
            let stored = items::load(db, &thread.id)?;
            let cut_off = threads::UNDER_WAY.contains(&thread.status)
                || (thread.status == ThreadStatus::Failed && threads::resumable(db, &thread.id)?);
            Ok(ThreadRecord {
                seq: stored.seq,
                meta: stored.meta,
                items: stored.items,
                remote: prefs::remote_choice(db, &thread.id)?,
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
        })
        .collect();
    Ok(Records {
        branch_reused: sessions::reuses_branch(db, id)?,
        base: None,
        threads,
        terminals,
        drafts: drafts::of_session(db, id)?,
        session,
    })
}

/// Says which of the ids is already used by another session, in words for the owner of the
/// device that is sending.
pub fn clash(db: &Connection, records: &Records) -> anyhow::Result<Option<String>> {
    let id = &records.session.id;
    for ThreadRecord { thread, .. } in &records.threads {
        if threads::get(db, &thread.id)?.is_some_and(|there| there.session_id != *id) {
            return Ok(Some(taken("chat", &thread.title)));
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
/// place of the older copy of it here.
pub fn write(
    db: &mut Connection,
    records: &Records,
    at: &Landed,
    project: &ProjectId,
    epoch: u64,
) -> anyhow::Result<Session> {
    check(records)?;
    let tx = db.transaction()?;
    let sent = &records.session;
    let older = sessions::get(&tx, &sent.id)?;
    if let Some((_, known)) = sessions::place(&tx, &sent.id)? {
        ensure!(
            known <= epoch,
            "this device has a newer copy of the session"
        );
    }
    let project_folder = projects::path(&tx, project)?.context("the project is gone")?;
    let in_project = path_key(&at.folder) == path_key(Path::new(&project_folder));
    let worktree = (!in_project).then(|| {
        let base = match &sent.worktree {
            Some(worktree) => Some(&worktree.base),
            None => records.base.as_ref().or(sent.branch.as_ref()),
        };
        Worktree {
            branch: at.branch.clone(),
            base: base.unwrap_or(&at.branch).clone(),
            made_by_feresa: true,
        }
    });
    // On its own old branch, this device knows best whose that was.
    let same_branch = older
        .and_then(|older| older.worktree)
        .is_some_and(|worktree| worktree.branch == at.branch);
    let branch_reused = if same_branch {
        sessions::reuses_branch(&tx, &sent.id)?
    } else {
        records.branch_reused || !at.made_branch
    };
    let workdir = at
        .folder
        .to_str()
        .context("the session's folder is not valid text")?;
    drafts::remove_of_session(&tx, &sent.id)?;
    sessions::replace(
        &tx,
        &Session {
            project_id: project.clone(),
            workdir: workdir.to_owned(),
            worktree,
            branch: Some(at.branch.clone()),
            ..sent.clone()
        },
        branch_reused && !in_project,
        epoch,
    )?;
    for record in &records.threads {
        write_thread(&tx, record)?;
    }
    if !records.terminals.is_empty() {
        let shell = crate::terminals::shell_program();
        for terminal in &records.terminals {
            terminals::insert(
                &tx,
                &Terminal {
                    id: terminal.id.clone(),
                    session_id: terminal.session_id.clone(),
                    title: terminal.title.clone(),
                    shell: shell.clone(),
                    status: TerminalStatus::Exited,
                    exit_code: None,
                    created_ms: terminal.created_ms,
                },
            )?;
        }
    }
    for draft in &records.drafts {
        drafts::insert(
            &tx,
            &IssueDraft {
                project_id: project.clone(),
                ..draft.clone()
            },
        )?;
    }
    let session = sessions::get(&tx, &sent.id)?.context("a session just added vanished")?;
    tx.commit()?;
    Ok(session)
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
    items::save_in(db, &thread.id, record.seq, &meta, &rows, None)?;
    match record.remote {
        Some(on) => prefs::choose_remote(db, &thread.id, on),
        None => prefs::forget_remote(db, &thread.id),
    }
}

/// Refuses records that would reach beyond their own session.
fn check(records: &Records) -> anyhow::Result<()> {
    let id = &records.session.id;
    let mut chats = HashSet::new();
    for ThreadRecord { thread, .. } in &records.threads {
        ensure!(thread.session_id == *id, "a chat names another session");
        ensure!(is_plain(&thread.id.0), "a chat's id is not one Feresa made");
        chats.insert(&thread.id);
    }
    for terminal in &records.terminals {
        ensure!(
            terminal.session_id == *id,
            "a terminal names another session"
        );
        ensure!(
            is_plain(&terminal.id.0),
            "a terminal's id is not one Feresa made"
        );
    }
    for draft in &records.drafts {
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
        if images.is_dir() {
            files_in(&images, &folder, &mut files)?;
        }
    }
    for terminal in &records.terminals {
        let log = log_of(&terminal.id);
        files.push((log.clone(), data_dir.join(log)));
    }
    let unread = carried::pack(&files, into, NAME)?;
    ensure!(unread.is_empty(), "cannot read {}", unread.join(", "));
    std::fs::write(into.join(LIST), serde_json::to_vec(records)?)?;
    Ok(())
}

pub fn unpack(from: &Path) -> anyhow::Result<Records> {
    let list = std::fs::read(from.join(LIST)).context("reading the session's records")?;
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
    records: &Records,
    data_dir: &Path,
    aside: &Path,
    record: impl FnOnce(&FilesUndo) -> anyhow::Result<()>,
) -> anyhow::Result<FilesUndo> {
    check(records)?;
    let logs: HashSet<_> = records.terminals.iter().map(|t| log_of(&t.id)).collect();
    let images: HashSet<_> = records
        .threads
        .iter()
        .map(|record| images_of(&record.thread.id))
        .collect();
    let belongs = |path: &str| {
        logs.contains(path)
            || path
                .rsplit_once('/')
                .is_some_and(|(folder, _)| images.contains(folder))
    };
    let install = Install {
        from,
        name: NAME,
        root: data_dir,
        under: "",
        aside,
    };
    carried::install(&install, belongs, record)
}

fn images_of(thread: &ThreadId) -> String {
    format!("{IMAGES_DIR}/{}", thread.0)
}

fn log_of(terminal: &TerminalId) -> String {
    format!("{TERMINALS_DIR}/{}.log", terminal.0)
}
