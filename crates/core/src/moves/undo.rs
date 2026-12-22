//! The way back from a session that did not arrive, and clearing up after one that did.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::Context;
use feresa_protocol::{DeviceId, MoveId, NoticeKind, OnSessionChanged, ThreadId};
use serde::{Deserialize, Serialize};
use tokio::time::sleep;

use super::plan::Coming;
use super::receive::{coming, refused, wake};
use super::send::goes_on;
use super::wire::{Answer, staging};
use super::work::{self, WorkUndo};
use super::{FilesUndo, delete_folder};
use crate::Core;
use crate::git;
use crate::store::moves::{self as store, MoveState};
use crate::store::{sessions, threads};

/// The pause after a failed undo, which grows up to the longest.
const UNDO_AGAIN: Duration = Duration::from_secs(1);
const UNDO_AGAIN_MAX: Duration = Duration::from_secs(60);

/// With a tilde, which no part has in its name.
const WAY_BACK: &str = "undo~.json";
pub(super) const ASIDE: &str = "aside~";
/// How to put this device back as it was, saved before each change.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct WayBack {
    pub project: Option<MadeProject>,
    pub work: Option<WorkUndo>,
    pub ignored: Option<FilesUndo>,
    pub conversations: Option<FilesUndo>,
    pub files: Option<FilesUndo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct MadeProject {
    pub folder: PathBuf,
    /// The outermost folder that was not there; `None` when the project's own was, empty.
    pub first_new: Option<PathBuf>,
    /// Every ref it was made with; `None` until it is whole.
    pub refs: Option<String>,
}

#[derive(Clone)]
pub(super) struct Record {
    way_back: Arc<Mutex<WayBack>>,
    file: PathBuf,
}

impl Record {
    /// The one kept in the folder, or an empty one.
    pub(super) fn read(staging: &Path) -> anyhow::Result<Record> {
        let file = staging.join(WAY_BACK);
        let way_back = match std::fs::read(&file) {
            Ok(kept) => serde_json::from_slice(&kept).context("the way back cannot be read")?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => WayBack::default(),
            Err(err) => return Err(err.into()),
        };
        Ok(Record {
            way_back: Arc::new(Mutex::new(way_back)),
            file,
        })
    }

    pub(super) fn get(&self) -> WayBack {
        let way_back = self.way_back.lock();
        way_back.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// On the disk once this returns. Renamed into place, so a crash leaves the one before.
    pub(super) fn keep(&self, change: impl FnOnce(&mut WayBack)) -> anyhow::Result<()> {
        use std::io::Write;
        let mut way_back = self.way_back.lock();
        let way_back = way_back.as_deref_mut();
        let way_back = way_back.map_err(|_| anyhow::anyhow!("the way back broke"))?;
        change(way_back);
        let unfinished = self.file.with_extension("tmp");
        let mut file = std::fs::File::create(&unfinished)?;
        file.write_all(&serde_json::to_vec(way_back)?)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&unfinished, &self.file)?;
        Ok(())
    }
}

impl WayBack {
    fn files(&self) -> impl Iterator<Item = &FilesUndo> {
        let files = [&self.ignored, &self.conversations, &self.files];
        files.into_iter().flatten()
    }
}

pub(super) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    tokio::task::spawn_blocking(f).await?
}

pub(super) async fn refs_of(repo: &Path) -> anyhow::Result<String> {
    let refs = git::run(repo, &["for-each-ref"]).await?;
    Ok(String::from_utf8_lossy(&refs).into_owned())
}

/// Lets go of what was set aside, once nothing is undone any more.
pub(super) async fn forget_way_back(core: &Core, id: &MoveId, staging: &Path, record: &Record) {
    match finish(core, id, record).await {
        Ok(kept) => {
            if !kept.is_empty() {
                tracing::warn!("kept after a move: {}", named(&kept));
            }
            clear(staging, &kept).await;
        }
        Err(err) => tracing::error!("cannot tidy up after a move yet: {err:#}"),
    }
}

/// What must stay of the files set aside, each now where it stays.
async fn finish(core: &Core, id: &MoveId, record: &Record) -> anyhow::Result<Vec<PathBuf>> {
    let (way_back, data_dir, id) = (record.get(), core.config.data_dir.clone(), id.clone());
    blocking(move || {
        let mut kept = Vec::new();
        for files in way_back.files() {
            kept.extend(files.finish(&data_dir, &id)?);
        }
        Ok(kept)
    })
    .await
}

fn named(paths: &[PathBuf]) -> String {
    let paths: Vec<_> = paths.iter().map(|it| it.display().to_string()).collect();
    paths.join(", ")
}

/// Deletes the staging folder, all but the files in it that must stay.
async fn clear(staging: &Path, kept: &[PathBuf]) {
    if !kept.iter().any(|it| it.starts_with(staging)) {
        return delete_folder(staging).await;
    }
    let staging = staging.to_owned();
    let cleared = blocking(move || {
        for entry in std::fs::read_dir(&staging)? {
            let path = entry?.path();
            if path.is_file() {
                std::fs::remove_file(path)?;
            }
        }
        Ok(())
    });
    if let Err(err) = cleared.await {
        tracing::error!("cannot delete what is left of a move: {err:#}");
    }
}

pub(super) async fn cancel(core: &Arc<Core>, from: &DeviceId, id: &MoveId) -> Answer {
    let arriving = core.moving.arriving(id);
    // An install that is under way ends at its next step.
    arriving.cancel();
    let _held = arriving.held.lock().await;
    let coming = match coming(core, from, id).await {
        Ok(Some(coming)) => coming,
        Ok(None) => return Answer::Cancelled { left: Vec::new() },
        Err(err) => {
            tracing::error!("cannot look up a move: {err:#}");
            return Answer::MoveIs(MoveState::Receiving);
        }
    };
    match coming.state {
        MoveState::Live => return refused("The session runs on the other device already."),
        MoveState::Undone => {
            return Answer::Cancelled {
                left: coming.plan.notes,
            };
        }
        _ => {}
    }
    let state = coming.state;
    match undo(core, coming).await {
        Ok(left) => Answer::Cancelled { left },
        Err(err) => {
            tracing::error!("cannot undo a cancelled move yet: {err:#}");
            keep_undoing(core, id);
            Answer::MoveIs(state)
        }
    }
}

/// Undoes the move in the background, again and again until that worked.
pub(super) fn keep_undoing(core: &Arc<Core>, id: &MoveId) {
    let arriving = core.moving.arriving(id);
    if arriving.undoing.swap(true, Ordering::SeqCst) {
        return;
    }
    let (at_work, id) = (core.clone(), id.clone());
    core.moving.spawn(async move {
        let mut pause = UNDO_AGAIN;
        while let Err(err) = give_up(&at_work, &id).await {
            tracing::warn!("a move is not undone yet: {err:#}");
            sleep(pause).await;
            pause = (pause * 2).min(UNDO_AGAIN_MAX);
        }
        arriving.undoing.store(false, Ordering::SeqCst);
    });
}

/// Undoes a move that is not to go on.
pub(super) async fn give_up(core: &Arc<Core>, id: &MoveId) -> anyhow::Result<()> {
    let arriving = core.moving.arriving(id);
    arriving.cancel();
    let _held = arriving.held.lock().await;
    let id = id.clone();
    let now = core.store.call(move |db| Coming::get(db, &id)).await?;
    if let Some(coming) = now.filter(|it| !matches!(it.state, MoveState::Undone | MoveState::Live))
    {
        undo(core, coming).await?;
    }
    Ok(())
}

/// Puts this device back as it was before the move, and answers what had to stay, in sentences
/// for the owner. After an error it can be run again, and the move is not over until then. The
/// caller holds the move.
pub(super) async fn undo(core: &Arc<Core>, mut coming: Coming) -> anyhow::Result<Vec<String>> {
    core.moving.untrack(&coming.id);
    // Saved first, so that nothing half undone goes live, whatever happens meanwhile.
    coming.plan.undoing = true;
    let mut saving = coming.clone();
    core.commit(move |db, out| saving.save(db, out)).await?;
    let staging = staging(&core.config.data_dir, &coming.id).context("a move with a bad id")?;
    let reading = staging.clone();
    let record = blocking(move || Record::read(&reading)).await?;
    let (left, kept) = take_out(&record.get()).await?;
    let aside = finish(core, &coming.id, &record).await?;
    clear(&staging, &aside).await;

    let you = match &coming.plan.prepare {
        Some(prepare) => prepare.called.clone(),
        None => "the other device".into(),
    };
    let mut notes = Vec::new();
    if !left.is_empty() {
        let left = left.join(", ");
        notes.push(format!(
            "Left on {you}, as it was changed there meanwhile: {left}."
        ));
    }
    let kept: Vec<_> = kept
        .into_iter()
        .chain(aside.iter().map(|it| it.display().to_string()))
        .collect();
    if !kept.is_empty() {
        notes.push(format!("Kept on {you}: {}.", kept.join(", ")));
    }
    for note in &notes {
        tracing::warn!("after an undone move: {note}");
    }
    coming.state = MoveState::Undone;
    coming.plan.notes = notes.clone();
    let session = coming.session_id.clone();
    core.commit(move |db, out| {
        coming.save(db, out)?;
        // One that was here before lists its drafts again.
        if let Some(session) = sessions::get(db, &coming.session_id)? {
            out.broadcast::<OnSessionChanged>(&session);
        }
        Ok(())
    })
    .await?;
    if !notes.is_empty() {
        let chats = core
            .store
            .call(move |db| threads::list(db, &session))
            .await?;
        if let Some(chat) = goes_on(&chats, None::<&ThreadId>) {
            let text = format!("A move back to this device was undone. {}", notes.join(" "));
            core.threads.say(core, &chat, NoticeKind::Info, text).await;
        }
    }
    Ok(notes)
}

/// The changes one after the other, the last first: what is left as it was changed since, and
/// what is kept elsewhere.
async fn take_out(way_back: &WayBack) -> anyhow::Result<(Vec<String>, Vec<String>)> {
    let undoing = way_back.clone();
    let mut left = blocking(move || {
        let mut left = Vec::new();
        // The ignored files before the work: removing a worktree deletes those in it.
        for files in undoing.files() {
            left.extend(files.undo()?.left);
        }
        Ok(left)
    })
    .await?;
    let mut kept = Vec::new();
    if let Some(undo) = &way_back.work {
        let undone = work::undo(undo).await?;
        left.extend(undone.left);
        kept.extend(undone.kept);
    }
    if let Some(made) = &way_back.project
        && let Some(stays) = delete_project(made).await?
    {
        left.push(stays);
    }
    Ok((left, kept))
}

/// Deletes the project the move made, or names it when something was done in it since.
async fn delete_project(made: &MadeProject) -> anyhow::Result<Option<String>> {
    let folder = &made.folder;
    if folder.exists() {
        if let Some(refs) = &made.refs {
            let status = ["status", "--porcelain", "--ignored"];
            let untouched =
                refs_of(folder).await? == *refs && git::run(folder, &status).await?.is_empty();
            if !untouched {
                return Ok(Some(format!("the folder {}", folder.display())));
            }
        }
        delete_folder(folder).await;
        anyhow::ensure!(!folder.exists(), "{} is in use", folder.display());
    }
    let made = made.clone();
    blocking(move || {
        let Some(first) = &made.first_new else {
            std::fs::create_dir_all(&made.folder)?;
            return Ok(());
        };
        let parents = made.folder.ancestors().skip(1);
        for parent in parents.take_while(|it| it.starts_with(first)) {
            // Only while nothing else is in it.
            if std::fs::remove_dir(parent).is_err() {
                break;
            }
        }
        Ok(())
    })
    .await?;
    Ok(None)
}

/// Clears what a core that did not end by itself left of moves that are over.
pub(super) async fn tidy(core: &Arc<Core>) -> anyhow::Result<()> {
    let incoming = core.config.data_dir.join("incoming");
    let folders = blocking(move || {
        let folders = match std::fs::read_dir(&incoming) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            folders => folders?,
        };
        let folders = folders.flatten().map(|it| it.path());
        Ok(folders.filter(|it| it.is_dir()).collect())
    })
    .await?;
    for folder in folders {
        let Some(id) = folder.file_name().and_then(|it| it.to_str()) else {
            continue;
        };
        let id = MoveId(id.to_owned());
        let of = id.clone();
        let row = core.store.call(move |db| store::get(db, &of)).await?;
        let (state, session) = row.map(|row| (row.state, row.session_id)).unzip();
        match state {
            // Before the row is saved nothing but the folder is made.
            None => delete_folder(&folder).await,
            Some(state @ (MoveState::Live | MoveState::Undone)) => {
                let reading = folder.clone();
                let record = blocking(move || Record::read(&reading)).await?;
                forget_way_back(core, &id, &folder, &record).await;
                if state == MoveState::Live
                    && let Some(session) = session
                {
                    wake(core, session);
                }
            }
            Some(_) => {}
        }
    }
    Ok(())
}
