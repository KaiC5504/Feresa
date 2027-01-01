//! Skills Claude proposes in a chat, on a PC with the owner's skill lock. Each proposal is a folder
//! of its own in `<data>/skills`: `proposal.json`, and in `files` the copy that is scanned,
//! reviewed, shown and in the end installed. Nothing in a skill is ever run.

mod files;
mod keeper;
mod lock;
mod reviewer;
mod scan;
#[cfg(windows)]
pub mod service;

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::Context;
use feresa_protocol::{
    ErrorCode, FileChange, OnSkillChanged, RpcError, Session, SkillApproveParams, SkillFile,
    SkillFileShown, SkillFinding, SkillLockSetParams, SkillLockState, SkillPlace, SkillProposal,
    SkillProposeParams, SkillReview, SkillState, ThreadId,
};
use tokio::sync::oneshot::{Receiver, Sender, channel};

use self::files::SkillFileData;
pub use self::keeper::{Denied, Skill};
pub use self::lock::{NoSkillLock, SkillLock, SystemSkillLock};
pub use self::reviewer::{ClaudeSkillReviewer, NoSkillReviewer, SkillAsk, SkillReviewer};
use crate::router::{bad_request, blocking, conflict, internal, not_found, unavailable};
use crate::session_work::Working;
use crate::store::{now_ms, random_id, threads};
use crate::{Core, changes, lock};

const FOLDER: &str = "skills";
const RECORD: &str = "proposal.json";
const FILES: &str = "files";
/// The skill an update replaced, kept for the owner.
const REPLACED: &str = "replaced";
const REVIEW: &str = "review";
const ID: &str = "s-";
const MAX_NAME: usize = 64;
const MAX_SOURCE: usize = 300;
/// The most of a file the card shows; the window cuts it at as many lines.
const MAX_SHOWN: usize = 400 * 1024;
const MAX_SHOWN_LINES: usize = 4000;
/// The folder of the skills turned on in the owner's claude.ai account, which the lock lets by.
const SYNCED: &str = "synced";
const NOT_APPROVED: &str =
    "The skill installed now is not one you approved as it is, so every file is shown here";
const BUSY: &str = "A skill is being approved. Try again in a moment.";
const NO_LOCK: &str = "This PC has no skill lock that takes approvals from Feresa.";
const FILES_CHANGED: &str =
    "The skill's files are no longer the ones on this card. Ask Claude to propose it again.";

#[derive(Default)]
pub(crate) struct Skills {
    /// Held while a proposal is read, changed and saved.
    changing: tokio::sync::Mutex<()>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The reviews under way, by proposal. One ends once its sender is dropped.
    reviews: HashMap<String, Sender<()>>,
    /// The proposal the lock is asked to approve.
    approving: Option<String>,
    closed: bool,
}

impl Skills {
    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// `None` once the core is stopping.
    fn begin_review(&self, id: &str) -> Option<Receiver<()>> {
        let (stop, stopped) = channel();
        let mut state = self.state();
        if state.closed {
            return None;
        }
        state.reviews.insert(id.to_owned(), stop);
        Some(stopped)
    }

    fn stop_review(&self, id: &str) {
        self.state().reviews.remove(id);
    }

    /// Ends every review; the next start marks them as not done.
    pub(crate) fn close(&self) {
        let mut state = self.state();
        state.closed = true;
        state.reviews.clear();
    }
}

struct Approving<'a>(&'a Skills);

impl Drop for Approving<'_> {
    fn drop(&mut self) {
        self.0.state().approving = None;
    }
}

pub(crate) async fn propose(
    core: &Arc<Core>,
    params: SkillProposeParams,
) -> Result<SkillProposal, RpcError> {
    if !core.config.skill_lock.is_here() {
        return Err(conflict(NO_LOCK));
    }
    let name = params.name.trim().to_owned();
    if !is_name(&name) {
        return Err(bad_request(
            "A skill's name is its folder's name: letters, digits, dots, dashes and underscores.",
        ));
    }
    let source: String = params.source.trim().chars().take(MAX_SOURCE).collect();
    if source.is_empty() || source.contains(char::is_control) {
        return Err(bad_request("Say in one line where the skill came from."));
    }
    let (session, _working) = session_of(core, &params.thread_id).await?;
    let from = quarantine(core, &name);
    if fs::symlink_metadata(&from).is_err() {
        return Err(not_found(format!(
            "Put the skill's files in {} first, without running any of them.",
            from.display()
        )));
    }
    let data = blocking(move || files::read(&from))
        .await?
        .map_err(conflict)?;
    if !data.iter().any(|file| file.path == "SKILL.md") {
        return Err(conflict(format!(
            "There is no SKILL.md in {}.",
            quarantine(core, &name).display()
        )));
    }

    let _changing = core.skills.changing.lock().await;
    let fingerprint = files::fingerprint(&data);
    let mut all = all(core).await?;
    all.retain(|it| it.name == name);
    // The verdict these files got before, on any card.
    let known = all
        .iter()
        .find(|it| it.fingerprint == fingerprint && matches!(it.review, SkillReview::Done { .. }));
    let known = known.map(|it| it.review.clone());
    for old in all {
        if old.state != SkillState::Open || old.thread_id != params.thread_id {
            continue;
        }
        if old.fingerprint == fingerprint {
            return Ok(old);
        }
        if core.skills.state().approving.as_ref() == Some(&old.id) {
            return Err(conflict(
                "The owner is approving this skill now. Wait for them.",
            ));
        }
        core.skills.stop_review(&old.id);
        close(core, old, SkillState::Replaced).await?;
    }
    let installed = [SkillPlace::ThisProject, SkillPlace::AllProjects]
        .into_iter()
        .find(|place| target(core, &session, *place, &name).is_dir());
    let old = match installed {
        Some(place) => {
            let folder = target(core, &session, place, &name);
            blocking(move || files::read(&folder)).await?.ok()
        }
        None => None,
    };
    let lock = &core.config.skill_lock;
    let approval = old
        .as_ref()
        .and_then(|old| lock.approval(&name, &files::fingerprint(old)));
    let mut signs = scan::signs(&name, &data);
    if installed.is_some() && approval.is_none() {
        signs.insert(
            0,
            SkillFinding {
                file: None,
                line: None,
                text: NOT_APPROVED.into(),
            },
        );
    }
    let to_review = known.is_none();
    let id = random_id(ID).map_err(internal)?;
    let mut proposal = SkillProposal {
        id: id.clone(),
        revision: 0,
        thread_id: params.thread_id,
        signs,
        name,
        source,
        state: SkillState::Open,
        installed,
        approval,
        place: None,
        files: listed(&data, old.as_ref().filter(|_| approval.is_some())),
        fingerprint,
        review: known.unwrap_or(SkillReview::Running {
            started_ms: now_ms(),
        }),
    };
    let folder = folder(core, &id);
    let written = data.clone();
    blocking(move || files::write(&folder.join(FILES), &written, ""))
        .await?
        .map_err(|err| internal(err.into()))?;
    save(core, &mut proposal).await?;
    if to_review {
        start_review(core, &id, data);
    }
    Ok(proposal)
}

pub(crate) async fn get(core: &Core, id: &str) -> Result<SkillProposal, RpcError> {
    if !id.starts_with(ID) || !is_name(id) {
        return Err(gone());
    }
    let path = folder(core, id).join(RECORD);
    match blocking(move || load(&path)).await? {
        Ok(proposal) => Ok(proposal),
        Err(err) => match err.downcast_ref::<io::Error>() {
            Some(err) if err.kind() == io::ErrorKind::NotFound => Err(gone()),
            _ => Err(internal(err)),
        },
    }
}

/// Whether the owner has not decided on it yet; one that is no longer kept cannot be decided on.
pub(crate) async fn is_open(core: &Core, id: &str) -> Result<bool, RpcError> {
    match get(core, id).await {
        Ok(proposal) => Ok(proposal.state == SkillState::Open),
        Err(err) if err.code == ErrorCode::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

/// One file as it is in the copy; one an update changes or removes, against the installed skill.
pub(crate) async fn file(core: &Core, id: &str, path: &str) -> Result<SkillFileShown, RpcError> {
    let proposal = open(core, id).await?;
    let file = proposal
        .files
        .iter()
        .find(|file| file.path == path)
        .ok_or_else(|| not_found("That file is not in the skill."))?;
    let new = folder(core, id).join(FILES).join(path);
    let old = match (proposal.installed, file.change) {
        (Some(place), Some(FileChange::Modified | FileChange::Deleted)) => {
            let (session, _) = session_of(core, &proposal.thread_id).await?;
            Some(target(core, &session, place, &proposal.name).join(path))
        }
        _ => None,
    };
    let Some(old) = old else {
        return blocking(move || shown(&new))
            .await?
            .map_err(|err| internal(err.into()));
    };
    let deleted = file.change == Some(FileChange::Deleted);
    let new = (!deleted).then_some(new);
    let diff = changes::between(&folder(core, id), &old, new.as_deref(), path)
        .await
        .map_err(internal)?;
    Ok(SkillFileShown {
        text: None,
        truncated: diff.truncated,
        diff: Some(diff),
    })
}

pub(crate) async fn review_again(core: &Arc<Core>, id: &str) -> Result<SkillProposal, RpcError> {
    let _changing = core.skills.changing.lock().await;
    let mut proposal = open(core, id).await?;
    if !matches!(proposal.review, SkillReview::Failed { .. }) {
        return Err(conflict("This skill is reviewed already."));
    }
    let data = same_files(core, &proposal).await?;
    proposal.review = SkillReview::Running {
        started_ms: now_ms(),
    };
    save(core, &mut proposal).await?;
    start_review(core, id, data);
    Ok(proposal)
}

pub(crate) async fn reject(core: &Core, id: &str) -> Result<SkillProposal, RpcError> {
    let _changing = core.skills.changing.lock().await;
    let proposal = open(core, id).await?;
    if core.skills.state().approving.as_deref() == Some(id) {
        return Err(conflict(BUSY));
    }
    let (waiting, fingerprint) = (
        quarantine(core, &proposal.name),
        proposal.fingerprint.clone(),
    );
    blocking(move || remove_waiting(&waiting, &fingerprint))
        .await?
        .map_err(|err| internal(err.into()))?;
    core.skills.stop_review(id);
    close(core, proposal, SkillState::Rejected).await
}

pub(crate) async fn approve(
    core: &Core,
    params: SkillApproveParams,
) -> Result<SkillProposal, RpcError> {
    if !core.config.skill_lock.is_here() {
        return Err(conflict(NO_LOCK));
    }
    let id = params.skill_id;
    let changing = core.skills.changing.lock().await;
    let mut proposal = open(core, &id).await?;
    if (&params.name, &params.fingerprint) != (&proposal.name, &proposal.fingerprint) {
        return Err(conflict(FILES_CHANGED));
    }
    if matches!(proposal.review, SkillReview::Running { .. }) {
        return Err(conflict("The review is still running."));
    }
    let (session, _working) = session_of(core, &proposal.thread_id).await?;
    let target = target(core, &session, params.place, &proposal.name);
    if proposal.installed != Some(params.place) && fs::symlink_metadata(&target).is_ok() {
        return Err(conflict(format!(
            "There is another {} in {} that this card does not compare with.",
            proposal.name,
            target.display()
        )));
    }
    same_files(core, &proposal).await?;
    {
        let mut state = core.skills.state();
        if state.approving.is_some() {
            return Err(conflict(BUSY));
        }
        state.approving = Some(id.clone());
    }
    let _approving = Approving(&core.skills);
    // The lock reads every file, and other cards go on meanwhile.
    drop(changing);

    let skill = Skill {
        name: proposal.name.clone(),
        folder: folder(core, &id).join(FILES),
        fingerprint: proposal.fingerprint.clone(),
        own: params.own,
    };
    let approved = core.config.skill_lock.approve(skill, params.pin).await;
    approved.map_err(|why| denied("Not approved", why))?;

    let _changing = core.skills.changing.lock().await;
    // Read once more, and installed from what was read: these are the files the lock approved.
    let data = same_files(core, &proposal).await?;
    let backup = folder(core, &id).join(REPLACED);
    let (own_id, fingerprint) = (id, proposal.fingerprint.clone());
    let waiting = quarantine(core, &proposal.name);
    blocking(move || {
        files::install(&data, &target, &own_id, &backup)?;
        if let Err(err) = remove_waiting(&waiting, &fingerprint) {
            tracing::warn!("{} stays behind: {err}", waiting.display());
        }
        io::Result::Ok(())
    })
    .await?
    .map_err(|err| unavailable(format!("Approved, but it could not be installed: {err}.")))?;
    proposal.place = Some(params.place);
    close(core, proposal, SkillState::Approved).await
}

pub(crate) async fn lock_state(core: &Core) -> Result<SkillLockState, RpcError> {
    let state = core.config.skill_lock.state().await;
    state.map_err(|why| denied("The skill lock cannot be read", why))
}

pub(crate) async fn set_lock(
    core: &Core,
    params: SkillLockSetParams,
) -> Result<SkillLockState, RpcError> {
    let skill_lock = &core.config.skill_lock;
    if !skill_lock.is_here() {
        return Err(conflict(NO_LOCK));
    }
    let set = skill_lock.set(params).await;
    set.map_err(|why| denied("Not saved", why))?;
    lock_state(core).await
}

/// Why the lock did not do it, in words for the owner; `what` is what did not happen.
fn denied(what: &str, why: Denied) -> RpcError {
    match why {
        Denied::NotSetUp => conflict("Set up how you approve skills first, in Settings."),
        Denied::PinMissing => bad_request("Type your PIN."),
        Denied::PinUnfit => bad_request("A PIN has 6 to 64 characters."),
        Denied::PinWrong { tries_left: 1 } => {
            conflict("That is not your PIN. You have 1 more try.")
        }
        Denied::PinWrong { tries_left } => conflict(format!(
            "That is not your PIN. You have {tries_left} more tries."
        )),
        Denied::Locked { for_ms } => {
            let minutes = for_ms.div_euclid(60_000) + i64::from(for_ms.rem_euclid(60_000) > 0);
            let s = if minutes == 1 { "" } else { "s" };
            conflict(format!(
                "Too many wrong PINs. Try again in {minutes} minute{s}."
            ))
        }
        Denied::Declined => conflict(format!("{what}: the Windows prompt was declined.")),
        Denied::FilesChanged => conflict(FILES_CHANGED),
        Denied::Failed { message } => unavailable(format!("{what}: {message}.")),
    }
}

/// At start: a review that was cut off gave no verdict, and a proposal goes with its chat.
pub(crate) async fn recover(core: &Core) {
    let _changing = core.skills.changing.lock().await;
    let all = match all(core).await {
        Ok(all) => all,
        Err(err) => {
            tracing::error!("cannot read the proposed skills: {}", err.message);
            return;
        }
    };
    for mut proposal in all {
        let thread = proposal.thread_id.clone();
        let chat = core.store.call(move |db| threads::get(db, &thread)).await;
        if matches!(chat, Ok(None)) {
            let folder = folder(core, &proposal.id);
            // The only copy of the skill that an update replaced.
            if !folder.join(REPLACED).exists() {
                let _ = blocking(move || files::remove(&folder)).await;
            }
        } else if proposal.state == SkillState::Open
            && matches!(proposal.review, SkillReview::Running { .. })
        {
            proposal.review = SkillReview::Failed {
                message: "Feresa stopped before the reviewer had finished.".into(),
            };
            if let Err(err) = save(core, &mut proposal).await {
                tracing::error!("cannot save {}: {}", proposal.id, err.message);
            }
        }
    }
}

/// One run for these files. A run that ends without a verdict is not tried again by itself.
fn start_review(core: &Arc<Core>, id: &str, data: Vec<SkillFileData>) {
    let Some(stopped) = core.skills.begin_review(id) else {
        return;
    };
    let (core, id) = (core.clone(), id.to_owned());
    tokio::spawn(async move {
        let folder = folder(&core, &id).join(REVIEW);
        let review = run_review(&core, folder.clone(), data, stopped).await;
        let _ = blocking(move || files::remove(&folder)).await;
        // Stopped: the card is closed, or the core is stopping and marks it at the next start.
        if core.skills.state().reviews.remove(&id).is_none() {
            return;
        }
        let review = review.unwrap_or_else(|err| {
            tracing::warn!(skill = id, "the review gave no verdict: {err}");
            SkillReview::Failed {
                message: why_none(&err),
            }
        });
        let _changing = core.skills.changing.lock().await;
        let saved = async {
            let mut proposal = open(&core, &id).await?;
            proposal.review = review;
            save(&core, &mut proposal).await
        };
        if let Err(err) = saved.await {
            tracing::warn!(skill = id, "the review is not kept: {}", err.message);
        }
    });
}

async fn run_review(
    core: &Core,
    folder: PathBuf,
    data: Vec<SkillFileData>,
    stopped: Receiver<()>,
) -> io::Result<SkillReview> {
    let names = data.iter().map(|file| file.path.clone()).collect();
    let copy = folder.clone();
    tokio::task::spawn_blocking(move || {
        files::remove(&copy)?;
        files::write(&copy, &data, reviewer::SUFFIX)
    })
    .await
    .map_err(io::Error::other)??;
    let ask = SkillAsk {
        folder,
        files: names,
    };
    let stop = Box::pin(async move {
        let _ = stopped.await;
    });
    core.config.skill_reviewer.review(ask, stop).await
}

fn why_none(err: &io::Error) -> String {
    match err.kind() {
        io::ErrorKind::TimedOut => "The reviewer gave no answer within 5 minutes.".into(),
        _ => {
            let said = err.to_string();
            let said = said.trim_end_matches('.');
            format!("The reviewer gave no verdict: {said}.")
        }
    }
}

/// The chat's session while it may work here, and the claim that keeps it here meanwhile.
async fn session_of(core: &Core, thread: &ThreadId) -> Result<(Session, Working), RpcError> {
    core.work_in(&core.chat(thread).await?.session_id).await
}

fn folder(core: &Core, id: &str) -> PathBuf {
    core.config.data_dir.join(FOLDER).join(id)
}

fn quarantine(core: &Core, name: &str) -> PathBuf {
    core.config.claude_dir.join("skill-quarantine").join(name)
}

fn target(core: &Core, session: &Session, place: SkillPlace, name: &str) -> PathBuf {
    let claude = match place {
        SkillPlace::AllProjects => core.config.claude_dir.clone(),
        SkillPlace::ThisProject => Path::new(&session.workdir).join(".claude"),
    };
    claude.join("skills").join(name)
}

/// Deletes the card's files from the quarantine. Others may wait there by now, for a card that is
/// still to come.
fn remove_waiting(waiting: &Path, fingerprint: &str) -> io::Result<()> {
    match files::read(waiting) {
        Ok(data) if files::fingerprint(&data) == fingerprint => files::remove(waiting),
        _ => Ok(()),
    }
}

/// One plain folder name, which also stays one argument of the lock's script.
fn is_name(name: &str) -> bool {
    name.len() <= MAX_NAME
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && !name.ends_with('.')
        && !name.eq_ignore_ascii_case(SYNCED)
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// The files of the copy, which must still be the ones the card stands for.
async fn same_files(core: &Core, proposal: &SkillProposal) -> Result<Vec<SkillFileData>, RpcError> {
    let copy = folder(core, &proposal.id).join(FILES);
    let data = blocking(move || files::read(&copy)).await?;
    data.ok()
        .filter(|data| files::fingerprint(data) == proposal.fingerprint)
        .ok_or_else(|| conflict(FILES_CHANGED))
}

fn listed(new: &[SkillFileData], old: Option<&Vec<SkillFileData>>) -> Vec<SkillFile> {
    let find = |files: &'_ [SkillFileData], path: &str| {
        files
            .iter()
            .find(|file| file.path == path)
            .map(|file| files::unix_lines(&file.data))
    };
    let mut files: Vec<SkillFile> = new
        .iter()
        .map(|file| SkillFile {
            path: file.path.clone(),
            bytes: file.data.len() as u64,
            change: old.and_then(|old| match find(old, &file.path) {
                None => Some(FileChange::Added),
                Some(before) if before == files::unix_lines(&file.data) => None,
                Some(_) => Some(FileChange::Modified),
            }),
        })
        .collect();
    let removed = old
        .into_iter()
        .flatten()
        .filter(|file| find(new, &file.path).is_none());
    files.extend(removed.map(|file| SkillFile {
        path: file.path.clone(),
        bytes: 0,
        change: Some(FileChange::Deleted),
    }));
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files
}

fn shown(path: &Path) -> io::Result<SkillFileShown> {
    let data = fs::read(path)?;
    let truncated = data.len() > MAX_SHOWN;
    let text = scan::is_text(&data)
        .then(|| String::from_utf8_lossy(&data[..data.len().min(MAX_SHOWN)]).into_owned());
    Ok(SkillFileShown {
        truncated: truncated && text.is_some(),
        text,
        diff: None,
    })
}

async fn open(core: &Core, id: &str) -> Result<SkillProposal, RpcError> {
    let proposal = get(core, id).await?;
    match proposal.state {
        SkillState::Open => Ok(proposal),
        SkillState::Approved => Err(conflict("That skill was approved already.")),
        SkillState::Rejected => Err(conflict("That skill was rejected.")),
        SkillState::Replaced => Err(conflict("A newer card has this skill's new files.")),
    }
}

/// Every proposal, for a caller that holds `changing`. One that cannot be read is left alone.
async fn all(core: &Core) -> Result<Vec<SkillProposal>, RpcError> {
    let folder = core.config.data_dir.join(FOLDER);
    blocking(move || {
        let entries = match fs::read_dir(&folder) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            entries => entries?,
        };
        let records = entries.flatten().map(|entry| entry.path().join(RECORD));
        Ok(records.filter_map(|path| load(&path).ok()).collect())
    })
    .await?
    .map_err(internal)
}

/// Ends an open proposal. Its files go; the card needs only the record.
async fn close(
    core: &Core,
    mut proposal: SkillProposal,
    state: SkillState,
) -> Result<SkillProposal, RpcError> {
    proposal.state = state;
    save(core, &mut proposal).await?;
    let copy = folder(core, &proposal.id).join(FILES);
    if let Err(err) = blocking(move || files::remove(&copy)).await? {
        tracing::warn!(skill = proposal.id, "its files stay behind: {err}");
    }
    Ok(proposal)
}

/// Saves the proposal and tells every window.
async fn save(core: &Core, proposal: &mut SkillProposal) -> Result<(), RpcError> {
    proposal.revision += 1;
    let folder = folder(core, &proposal.id);
    let json = serde_json::to_vec_pretty(proposal).map_err(|err| internal(err.into()))?;
    blocking(move || {
        fs::create_dir_all(&folder)?;
        let new = folder.join("proposal.new");
        fs::write(&new, json)?;
        fs::rename(new, folder.join(RECORD))
    })
    .await?
    .map_err(|err| internal(err.into()))?;
    let told = proposal.clone();
    core.change(move |_, out| {
        out.broadcast::<OnSkillChanged>(&told);
        Ok(())
    })
    .await
}

fn load(path: &Path) -> anyhow::Result<SkillProposal> {
    let json = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(serde_json::from_slice(&json)?)
}

fn gone() -> RpcError {
    not_found("This skill's card is no longer kept here.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_plain_folder() {
        for name in ["pdf-tables", "a", "Unity_2.0"] {
            assert!(is_name(name), "{name}");
        }
        for name in [
            "", ".", "..", ".x", "a.", "a/b", r"a\b", "a b", "a\"b", "-Own", "ü", "Synced",
        ] {
            assert!(!is_name(name), "{name}");
        }
    }

    #[test]
    fn an_update_lists_what_it_changes() {
        let file = |path: &str, data: &str| SkillFileData {
            path: path.into(),
            data: data.into(),
        };
        let new = [file("SKILL.md", "a\r\n"), file("b", "2"), file("c", "")];
        let old = vec![file("SKILL.md", "a\n"), file("b", "1"), file("d", "")];
        let changes: Vec<_> = listed(&new, Some(&old))
            .into_iter()
            .map(|file| (file.path, file.change))
            .collect();
        assert_eq!(
            changes,
            [
                ("SKILL.md".into(), None),
                ("b".into(), Some(FileChange::Modified)),
                ("c".into(), Some(FileChange::Added)),
                ("d".into(), Some(FileChange::Deleted)),
            ]
        );
        assert!(listed(&new, None).iter().all(|file| file.change.is_none()));
    }
}
