//! The device a session comes to. It changes nothing without keeping the way back first, and
//! never runs the session without a go for that very move.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use feresa_agents::driver::Output;
use feresa_agents::{Input, ThreadStart};
use feresa_protocol::{
    DeviceId, MoveId, OnProjectChanged, OnSessionChanged, OnThreadChanged, ProjectId, Session,
    SessionId,
};
use rusqlite::Connection;
use tokio::time::timeout;

use super::check::{self, NotReady};
use super::latest::{self, Latest};
use super::plan::{Coming, Incoming, Kept, Landed, Target};
use super::records::{Cleared, Records};
use super::send::{PARTS, last_sent};
use super::undo::{
    ASIDE, MadeProject, Record, blocking, forget_way_back, give_up, keep_undoing, refs_of, undo,
};
use super::wire::{self, Answer, Part, Prepare, Prepared, staging};
use super::work::{self, Landing, LandingPlace, WorkUndo};
use super::{Arriving, FilesUndo, Hashes, Stopped, arrival, broke, conversations, delete_folder};
use super::{ignored, records};
use crate::Core;
use crate::git;
use crate::paths::project_folder;
use crate::prefs;
use crate::store::moves::{self as store, MoveState};
use crate::store::projects::{self, NewProject};
use crate::store::{devices, is_id, items, sessions, threads};
use crate::worktrees::{self, path_key};

/// How long Claude Code gets to open a conversation, and then to end.
const OPENING: Duration = Duration::from_secs(60);
const ENDING: Duration = Duration::from_secs(10);

const CANCELLED: &str = "This move was cancelled.";

pub(super) fn refused(why: impl Into<String>) -> Answer {
    Answer::Refused(why.into())
}

fn unknown() -> Answer {
    refused("The other device knows nothing of this move.")
}

/// The move, when it comes from that device.
pub(super) async fn coming(
    core: &Core,
    from: &DeviceId,
    id: &MoveId,
) -> anyhow::Result<Option<Coming>> {
    let id = id.clone();
    let coming = core.store.call(move |db| Coming::get(db, &id)).await?;
    Ok(coming.filter(|it| it.device_id == *from))
}

/// Saves the move while the device it comes from is still paired and it is still in `state`.
fn save_from(
    db: &Connection,
    out: &mut crate::events::Outbox,
    coming: &mut Coming,
    state: MoveState,
) -> anyhow::Result<()> {
    still_paired(db, &coming.device_id)?;
    let now = store::get(db, &coming.id)?.context("the move is gone")?;
    anyhow::ensure!(now.state == state, "the move is {:?} by now", now.state);
    coming.save(db, out)
}

fn still_paired(db: &Connection, id: &DeviceId) -> anyhow::Result<()> {
    anyhow::ensure!(
        devices::get(db, id)?.is_some(),
        "the device is not paired any more"
    );
    Ok(())
}

pub(super) async fn prepare(core: &Arc<Core>, from: DeviceId, prepare: Prepare) -> Answer {
    let arriving = core.moving.arriving(&prepare.move_id);
    let _held = arriving.held.lock().await;
    if arriving.is_cancelled() {
        return refused(CANCELLED);
    }
    let you = prepare.called.clone();
    match make_ready(core, from, prepare).await {
        Ok(()) => Answer::Prepared(Prepared {}),
        Err(NotReady::Because(why)) => refused(why),
        Err(NotReady::Broke(err)) => {
            tracing::error!("cannot take a session in: {err:#}");
            refused(format!("{you} could not make ready for the session."))
        }
    }
}

async fn make_ready(core: &Arc<Core>, from: DeviceId, prepare: Prepare) -> Result<(), NotReady> {
    let you = prepare.called.clone();
    let expected = |name: &String| PARTS.contains(&name.as_str());
    let mut names: Vec<_> = prepare.parts.iter().map(|part| part.name.clone()).collect();
    names.sort_unstable();
    names.dedup();
    if !is_id(&prepare.move_id.0)
        || !is_id(&prepare.session_id.0)
        || prepare.epoch == 0
        || names.len() != PARTS.len()
        || prepare.parts.len() != PARTS.len()
        || !names.iter().all(expected)
    {
        return Err(NotReady::Because(
            "What was announced makes no sense. Update Feresa on both devices.".into(),
        ));
    }
    let session = prepare.session_id.clone();
    let under_way = core.store.call(move |db| {
        let mut all = store::unfinished(db)?;
        all.retain(|it| !it.outgoing && it.session_id == session);
        Ok(all)
    });
    for row in under_way.await? {
        if row.id == prepare.move_id || row.device_id != from {
            return Err(NotReady::Because(format!(
                "This session is already arriving on {you}."
            )));
        }
        // The device it comes from sends it anew, so it still has the session.
        give_up(core, &row.id).await?;
    }

    let marks = &prepare.marks;
    let target = check::place_for(
        core,
        &you,
        &prepare.session_id,
        prepare.epoch - 1,
        marks,
        prepare.folder.as_deref(),
    )
    .await?;
    if matches!(target, Target::New { .. }) && prepare.folder.is_none() {
        return Err(NotReady::Because(format!(
            "The project is not on {you} any more. Try again."
        )));
    }
    let sizes = prepare.parts.iter().map(|part| part.bytes);
    let needed = sizes.fold(0, u64::saturating_add);
    check::has_room(core, &you, target.repo(), needed, "the move needs").await?;

    let staging = staging(&core.config.data_dir, &prepare.move_id)
        .context("the move's id names no folder")?;
    let making = staging.clone();
    blocking(move || {
        let incoming = making
            .parent()
            .context("the staging folder has no parent")?;
        std::fs::create_dir_all(incoming)?;
        Ok(std::fs::create_dir(&making)?)
    })
    .await?;
    let device = core.devices.name_of(&from);
    let mut coming = Kept {
        id: prepare.move_id.clone(),
        session_id: prepare.session_id.clone(),
        device_id: from,
        state: MoveState::Receiving,
        since_ms: 0,
        bytes: (0, needed),
        plan: Incoming {
            device,
            target: Some(target),
            prepare: Some(prepare),
            ..Incoming::default()
        },
    };
    let shown = coming.clone();
    let saved = core.commit(move |db, out| {
        let tx = db.transaction()?;
        still_paired(&tx, &coming.device_id)?;
        if let Some(Target::Here { id, .. }) = &coming.plan.target {
            anyhow::ensure!(
                projects::path(&tx, id)?.is_some(),
                "the project was removed"
            );
        }
        coming.save(&tx, out)?;
        Ok(tx.commit()?)
    });
    if let Err(err) = saved.await {
        delete_folder(&staging).await;
        return Err(err.into());
    }
    core.moving.track(shown.shown());
    Ok(())
}

/// The title of a session that is on its way into the project.
pub(crate) fn arriving_in(db: &Connection, project: &ProjectId) -> anyhow::Result<Option<String>> {
    for row in store::unfinished(db)? {
        if let Some(coming) = Coming::read(row)?
            && let Some(Target::Here { id, .. }) = &coming.plan.target
            && id == project
        {
            return Ok(Some(
                coming.plan.prepare.map(|it| it.title).unwrap_or_default(),
            ));
        }
    }
    Ok(None)
}

/// Whether the part was announced for a move that is still taking parts from that device. The
/// error is a sentence for the owner of the device that sends it.
pub(crate) async fn expects(core: &Core, from: &DeviceId, part: &Part) -> Result<(), String> {
    const UNKNOWN: &str = "The other device knows nothing of this move.";
    let coming = coming(core, from, &part.move_id).await.map_err(|err| {
        tracing::error!("cannot look up a move: {err:#}");
        UNKNOWN.to_owned()
    })?;
    let open = |it: &Coming| it.state == MoveState::Receiving && !it.plan.installing;
    let Some(prepare) = coming.filter(open).and_then(|it| it.plan.prepare) else {
        return Err(UNKNOWN.into());
    };
    let announced = prepare.parts.iter().any(|it| {
        it.name == part.name
            && it.bytes == part.bytes
            && it.sha256.eq_ignore_ascii_case(&part.sha256)
    });
    if announced {
        Ok(())
    } else {
        Err("The other device was not told of this part of the move.".into())
    }
}

pub(super) async fn install(core: &Arc<Core>, from: &DeviceId, id: &MoveId) -> Answer {
    let arriving = core.moving.arriving(id);
    let _held = arriving.held.lock().await;
    let mut coming = match coming(core, from, id).await {
        Ok(Some(coming)) if !coming.plan.undoing => coming,
        Ok(_) => return unknown(),
        Err(err) => {
            tracing::error!("cannot look up a move: {err:#}");
            return unknown();
        }
    };
    match coming.state {
        MoveState::Receiving => {}
        MoveState::Ready => {
            return Answer::Installed {
                left_out: coming.plan.stayed,
                latest: coming.plan.latest,
            };
        }
        _ => return unknown(),
    }
    core.moving.untrack(id);
    match land(core, &mut coming, &arriving).await {
        Ok(()) => Answer::Installed {
            left_out: coming.plan.stayed,
            latest: coming.plan.latest,
        },
        Err(Stopped(why)) => {
            if let Err(err) = undo(core, coming).await {
                tracing::error!("cannot undo a move that failed yet: {err:#}");
                keep_undoing(core, id);
            }
            refused(why)
        }
    }
}

/// Puts everything but the records in place and proves that Claude Code opens each conversation.
async fn land(core: &Arc<Core>, coming: &mut Coming, arriving: &Arriving) -> Result<(), Stopped> {
    let prepare = coming.plan.prepare.clone();
    let (Some(prepare), Some(target)) = (prepare, coming.plan.target.clone()) else {
        return Err(Stopped(
            "The other device lost what it knew of the move.".into(),
        ));
    };
    let you = prepare.called.clone();
    let failed = |what: &str| broke(format!("{what} on {you}."));
    let go_on = || match arriving.is_cancelled() {
        true => Err(Stopped(CANCELLED.into())),
        false => Ok(()),
    };
    go_on()?;
    coming.plan.installing = true;
    let mut saving = coming.clone();
    *coming = core
        .commit(move |db, out| {
            save_from(db, out, &mut saving, MoveState::Receiving)?;
            Ok(saving)
        })
        .await
        .map_err(failed("The move could not be saved"))?;

    let staging = staging(&core.config.data_dir, &coming.id)
        .context("the move's id names no folder")
        .map_err(failed("The session could not be put in place"))?;
    let records = cleared(core, &staging, &prepare)
        .await
        .map_err(failed("What was sent cannot be used"))??;
    let reading = staging.clone();
    let record = blocking(move || Record::read(&reading)).await;
    let record = record.map_err(failed("The session could not be put in place"))?;
    let aside = staging.join(ASIDE);

    let bundle = staging.join(PARTS[0]);
    let mut latest = None;
    if let Target::New { folder } = &target {
        let made = make_project(&bundle, folder, &prepare, &record).await;
        latest = Some(made.map_err(failed("The project could not be set up"))?);
    }
    go_on()?;

    let session = coming.session_id.clone();
    let (older, last) = core
        .store
        .call(move |db| Ok((sessions::get(db, &session)?, last_sent(db, &session)?)))
        .await
        .map_err(failed("The session could not be put in place"))?;
    let (last_work, last_ignored) = last.map_or((None, Hashes::new()), |last| {
        (last.plan.work, last.plan.ignored)
    });
    let place = landing_place(core, coming, &records, &prepare, older.zip(last_work))
        .await
        .map_err(failed("The session could not be put in place"))?;
    let to = Landing {
        repo: target.repo().clone(),
        place,
    };
    let keep = |undo: &WorkUndo| record.keep(|it| it.work = Some(undo.clone()));
    let one_at_a_time = core.moving.repo(target.repo());
    let landing = one_at_a_time.lock().await;
    let landed = work::install_recording(&bundle, &prepare.work, to, keep)
        .await
        .map_err(failed("The work could not be put in place"))?;
    drop(landing);
    let undo = landed.undo.clone();
    record
        .keep(|it| it.work = Some(undo))
        .map_err(failed("The work could not be put in place"))?;
    go_on()?;

    let (from, to, away, kept) = (
        staging.clone(),
        landed.folder.clone(),
        aside.clone(),
        record.clone(),
    );
    let stayed = blocking(move || {
        let keep = |undo: &FilesUndo| kept.keep(|it| it.ignored = Some(undo.clone()));
        Ok(ignored::install(&from, &to, &away, &last_ignored, keep)?.stayed())
    })
    .await
    .map_err(failed("The files git ignores could not be put in place"))?;
    go_on()?;

    let home = core.config.claude_home.status().await;
    let home = home.map_err(failed("Claude Code does not answer"))?;
    if !home.signed_in {
        return Err(Stopped(format!("Claude Code is signed out on {you}.")));
    }
    let (from, to, kept, all) = (
        staging.clone(),
        landed.folder.clone(),
        record.clone(),
        records.clone(),
    );
    let sent = blocking(move || {
        let keep = |undo: &FilesUndo| kept.keep(|it| it.conversations = Some(undo.clone()));
        conversations::install(&from, &home.projects_dir, &to, &all, &aside, keep)?;
        conversations::packed(&from)
    })
    .await
    .map_err(failed("The conversations could not be put in place"))?;
    for chat in &records.threads {
        go_on()?;
        let has_it = |id: &&String| sent.contains(id);
        let Some(conversation) = chat.thread.agent_session_id.as_ref().filter(has_it) else {
            continue;
        };
        prove(core, &chat.thread, conversation, &landed.folder)
            .await
            .map_err(broke(format!(
                "Claude Code on {you} could not open the chat \"{}\".",
                wire::one_line(&chat.thread.title)
            )))?;
    }
    let kept = record.clone();
    blocking(move || {
        let Some(undo) = kept.get().conversations else {
            return Ok(());
        };
        let now = undo.as_they_are_now()?;
        kept.keep(|it| it.conversations = Some(now))
    })
    .await
    .map_err(failed("The conversations could not be put in place"))?;
    go_on()?;

    let repo = target.repo();
    if matches!(target, Target::Here { .. }) {
        let _held = one_at_a_time.lock().await;
        go_on()?;
        latest = Some(latest::bring_up(repo, Some(&landed.branch)).await);
        go_on()?;
    }
    coming.plan.latest = match latest {
        Some(latest) => Some(latest.words(repo, &you, &landed.branch).await),
        None => None,
    };

    coming.state = MoveState::Ready;
    coming.plan.stayed = stayed
        .iter()
        .map(|said| {
            if let Some((file, _)) = said.split_once(" was changed here") {
                format!("{file} (changed on {you}, so it stays as it is there)")
            } else if let Some((folder, _)) = said.split_once(" is left from an earlier move") {
                format!(
                    "{folder} (left on {you} from an earlier move, as it may hold files of yours)"
                )
            } else {
                said.clone()
            }
        })
        .collect();
    coming.plan.landed = Some(Landed {
        folder: landed.folder,
        branch: landed.branch,
        made_branch: landed.made_branch,
        left: landed.left,
    });
    let mut saving = coming.clone();
    let saved = core.commit(move |db, out| {
        save_from(db, out, &mut saving, MoveState::Receiving)?;
        Ok(saving)
    });
    match saved.await {
        Ok(saved) => *coming = saved,
        Err(err) => {
            coming.state = MoveState::Receiving;
            return Err(failed("The move could not be saved")(err));
        }
    }
    Ok(())
}

/// The records that were sent, once none of their ids is another session's here.
async fn cleared(
    core: &Core,
    staging: &Path,
    prepare: &Prepare,
) -> anyhow::Result<Result<Cleared, Stopped>> {
    let from = staging.to_owned();
    let records = blocking(move || records::unpack(&from)).await?;
    anyhow::ensure!(
        records.session.id == prepare.session_id,
        "the records are of another session"
    );
    let cleared = core.store.call(move |db| records::clash(db, records));
    Ok(cleared.await?.map_err(Stopped))
}

async fn make_project(
    bundle: &Path,
    folder: &Path,
    prepare: &Prepare,
    record: &Record,
) -> anyhow::Result<Latest> {
    let missing = folder.ancestors().take_while(|it| !it.exists());
    let mut made = MadeProject {
        folder: folder.to_owned(),
        first_new: missing.last().map(Path::to_owned),
        refs: None,
    };
    record.keep(|it| it.project = Some(made.clone()))?;
    let (origin, head) = (prepare.origin.as_deref(), prepare.origin_head.as_deref());
    work::set_up_project(bundle, folder, origin, head).await?;
    // Before its refs are noted, or an undo would take the newer ones for the owner's work.
    let latest = latest::bring_up(folder, None).await;
    made.refs = Some(refs_of(folder).await?);
    record.keep(|it| it.project = Some(made))?;
    Ok(latest)
}

/// Where the work goes: back where the session was before, unless another one is at work there,
/// or into a worktree of its own.
async fn landing_place(
    core: &Arc<Core>,
    coming: &Coming,
    records: &Records,
    prepare: &Prepare,
    before: Option<(Session, work::Work)>,
) -> anyhow::Result<LandingPlace> {
    if let Some((older, last)) = before {
        let mut at_work = false;
        for other in check::sharing(core, &older).await? {
            at_work |= !core
                .threads
                .running(core, &other.id, None)
                .await?
                .is_empty();
        }
        if !at_work {
            return Ok(LandingPlace::Back {
                folder: older.workdir.into(),
                last,
            });
        }
    }
    let branch = &prepare.work.branch;
    Ok(LandingPlace::New {
        branch: match records.session.worktree {
            Some(_) => branch.clone(),
            None => format!("{branch}-from-{}", in_a_branch(&coming.plan.device)),
        },
    })
}

/// A device's name as part of a branch's.
fn in_a_branch(device: &str) -> String {
    let plain = |c: char| if c.is_alphanumeric() { c } else { ' ' };
    let device: String = device.to_lowercase().chars().map(plain).collect();
    let words: Vec<_> = device.split_whitespace().collect();
    match words[..] {
        [] => "another-device".into(),
        _ => words.join("-"),
    }
}

/// Has Claude Code open the conversation and end again. It gets no message, no turn to carry on
/// and none of Feresa's tools, so it cannot do anything.
async fn prove(
    core: &Core,
    chat: &feresa_protocol::Thread,
    conversation: &str,
    folder: &Path,
) -> anyhow::Result<()> {
    let driver = core.config.drivers.find(chat.agent).await;
    let driver = driver.context("the chat's agent is not installed")?;
    let start = ThreadStart {
        cwd: dunce::simplified(folder).to_path_buf(),
        resume: Some(conversation.to_owned()),
        model: None,
        effort: None,
        mode: None,
        continue_interrupted: false,
        mcp: None,
        rules: None,
        temp: None,
        sets_progress: false,
    };
    let mut running = driver.start(start, &chat.id.0).await?;
    let opened = timeout(OPENING, async {
        loop {
            match running.output.recv().await {
                Some(Output::Program(_) | Output::Commands(_)) => return Ok(()),
                Some(Output::Exited(exit)) => {
                    anyhow::bail!("it ended ({:?}) before it was ready", exit.code)
                }
                None => anyhow::bail!("it ended before it was ready"),
                Some(_) => {}
            }
        }
    })
    .await
    .unwrap_or_else(|_| Err(anyhow::anyhow!("it did not get ready in time")));
    if opened
        .as_ref()
        .err()
        .is_none_or(|_| !running.output.is_closed())
        && running.input.try_send(Input::Kill).is_err()
        && let Some(link) = &running.link
    {
        link.control.kill();
    }
    let ended = timeout(ENDING, async {
        while let Some(output) = running.output.recv().await {
            if matches!(output, Output::Exited(_)) {
                return;
            }
        }
    });
    let ended = ended.await;
    opened?;
    ended.context("it did not end in time")
}

pub(super) async fn go(core: &Arc<Core>, from: &DeviceId, id: &MoveId) -> Answer {
    let arriving = core.moving.arriving(id);
    let _held = arriving.held.lock().await;
    let coming = match coming(core, from, id).await {
        Ok(Some(coming)) if !coming.plan.undoing => coming,
        Ok(_) => return unknown(),
        Err(err) => {
            tracing::error!("cannot look up a move: {err:#}");
            return Answer::MoveIs(MoveState::Ready);
        }
    };
    match coming.state {
        MoveState::Live => return Answer::Live,
        MoveState::Ready => {}
        _ => return unknown(),
    }
    match arrive(core, coming, 0).await {
        Ok(()) => Answer::Live,
        // The session is this device's by now, so the other one asks until it is live.
        Err(err) => {
            tracing::error!("a session could not go live yet: {err:#}");
            Answer::MoveIs(MoveState::Ready)
        }
    }
}

/// Makes the session this device's own and starts it. `above` is how much newer its copy here is
/// than what was handed over. The caller holds the move.
pub(super) async fn arrive(core: &Arc<Core>, coming: Coming, above: u64) -> anyhow::Result<()> {
    let prepare = coming.plan.prepare.clone();
    let mut prepare = prepare.context("the move was never prepared")?;
    prepare.epoch += above;
    let landed = coming.plan.landed.clone();
    let landed = landed.context("the session never landed")?;
    let target = coming.plan.target.clone();
    let target = target.context("the session has no project")?;
    let staging = staging(&core.config.data_dir, &coming.id).context("a move with a bad id")?;
    let reading = staging.clone();
    let record = blocking(move || Record::read(&reading)).await?;
    let records = cleared(core, &staging, &prepare).await?;
    let records = records.map_err(|Stopped(why)| anyhow::anyhow!(why))?;

    let chats: Vec<_> = records
        .threads
        .iter()
        .map(|it| it.thread.id.clone())
        .collect();
    core.threads.arriving(&chats);
    // Its history would otherwise be written over the one that arrives.
    core.terminals.let_go(&coming.session_id);
    let installed = async {
        let (all, data_dir, aside) = (
            records.clone(),
            core.config.data_dir.clone(),
            staging.join(ASIDE),
        );
        let (kept, from) = (record.clone(), staging.clone());
        blocking(move || {
            // An earlier go that did not get to its end.
            if let Some(files) = kept.get().files {
                files.undo()?;
            }
            let keep = |undo: &FilesUndo| kept.keep(|it| it.files = Some(undo.clone()));
            records::install_files(&from, &all, &data_dir, &aside, keep)
        })
        .await?;
        let new_project = match &target {
            Target::Here { .. } => None,
            Target::New { folder } => Some(new_project(folder).await?),
        };
        let landed = work::Landed {
            folder: landed.folder,
            branch: landed.branch,
            made_branch: landed.made_branch,
            left: landed.left,
            undo: record.get().work.context("the landing left no record")?,
        };
        let to_wake = coming.clone();
        write(core, to_wake, prepare, records, landed, target, new_project).await
    }
    .await;
    // Those of the older copy when it did not get that far.
    let taken_in = core.terminals.take_in(core, &coming.session_id).await;
    installed?;
    if let Err(err) = taken_in {
        tracing::error!("cannot show the terminals of a session that moved here: {err:#}");
    }

    core.store.back_up().await;
    forget_way_back(core, &coming.id, &staging, &record).await;
    wake(core, coming.session_id);
    Ok(())
}

pub(super) fn wake(core: &Arc<Core>, session: SessionId) {
    let waking = core.clone();
    core.moving.spawn(async move {
        waking.threads.wake(&waking, &session).await;
    });
}

async fn new_project(folder: &Path) -> anyhow::Result<NewProject> {
    let made = worktrees::path_text(folder)?.to_owned();
    let made = blocking(move || {
        project_folder(&made).map_err(|_| anyhow::anyhow!("the new project's folder is gone"))
    })
    .await?;
    Ok(NewProject {
        name: made.name,
        path: made.path,
        path_key: made.key,
        is_git: true,
        github: git::github_origin(folder).await,
    })
}

/// The one write that makes the session live here.
async fn write(
    core: &Arc<Core>,
    mut coming: Coming,
    prepare: Prepare,
    records: Cleared,
    landed: work::Landed,
    target: Target,
    new_project: Option<NewProject>,
) -> anyhow::Result<()> {
    let mut records = (*records).clone();
    let told = arrival::tell(&mut records, &prepare, &coming.plan, &landed);
    core.commit(move |db, out| {
        let tx = db.transaction()?;
        let project = match (new_project, target) {
            (Some(new), Target::New { .. }) => {
                let key = new.path_key.clone();
                if let Some(project) = projects::insert(&tx, new)? {
                    out.broadcast::<OnProjectChanged>(&project);
                    project.id
                } else {
                    // The owner added the folder meanwhile.
                    let mut all = projects::list(&tx)?.into_iter();
                    let there = all.find(|it| path_key(Path::new(&it.path)) == key);
                    there.context("the project is neither new nor there")?.id
                }
            }
            (_, Target::Here { id, .. }) => id,
            (None, Target::New { .. }) => anyhow::bail!("the new project was not read"),
        };
        for chat in &mut records.threads {
            // A window that has the older copy open sees a gap, and opens the chat again.
            chat.seq = chat.seq.max(items::seq(&tx, &chat.thread.id)? + 1);
        }
        let session = records::write(&tx, &records, &landed, &project, prepare.epoch)?;
        for (chat, note) in &told {
            prefs::keep_note(&tx, chat, note)?;
        }
        out.broadcast::<OnSessionChanged>(&session);
        for thread in threads::list(&tx, &session.id)? {
            out.broadcast::<OnThreadChanged>(&thread);
        }
        coming.state = MoveState::Live;
        coming.plan.project_id = Some(project);
        save_from(&tx, out, &mut coming, MoveState::Ready)?;
        Ok(tx.commit()?)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_names_a_branch() {
        for (device, part) in [
            ("PC", "pc"),
            ("KaiC's  Laptop!", "kaic-s-laptop"),
            ("..", "another-device"),
        ] {
            assert_eq!(in_a_branch(device), part);
        }
    }
}
