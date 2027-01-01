//! The device a session leaves. It drives the move, and owns the session until the one write
//! that hands it over.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use feresa_protocol::{
    Empty, Move, MoveId, MoveRunning, NoticeKind, OnSessionChanged, RpcError, RunningKind,
    RunningThing, Session, SessionId, SessionMoveParams, SessionPlace, ThreadId,
};
use tokio::time::sleep;

use super::check::{self, Looked, Ready};
use super::plan::{Kept, Leaving, Outgoing};
use super::recover::meet;
use super::undo::blocking;
use super::wire::{Announced, Answer, Ask, Found, Note, Part, Prepare, Reply};
use super::{
    Stopped, broke, conversations, delete_folder, ignored, records, stopped, videos, work,
};
use crate::Core;
use crate::git;
use crate::router::{bad_request, conflict, internal, not_found, refuse};
use crate::store::moves::{self as store, MoveState};
use crate::store::{devices, new_id, projects, sessions, threads};
use crate::worktrees::{self, Sent};

/// How often a waiting move looks whether the session is quiet; most of what ends in it tells.
const LOOK_AGAIN: Duration = Duration::from_secs(2);
/// How long the other device is left alone before it is asked the same again.
const ASK_AGAIN: Duration = Duration::from_secs(5);
pub(super) const OUTGOING_DIR: &str = "outgoing";
const BUNDLE: &str = "work.bundle";
pub(super) const PARTS: [&str; 8] = [
    BUNDLE,
    "records.json",
    "files.json",
    "files.data",
    "ignored.json",
    "ignored.data",
    "conversations.json",
    "conversations.data",
];

const NOT_SAVED: &str = "Feresa could not save how far the move had come.";

pub(crate) async fn start(core: &Arc<Core>, params: SessionMoveParams) -> Result<Move, RpcError> {
    let params = as_last_time(core, params).await.map_err(internal)?;
    let looked = check::look(
        core,
        &params.session_id,
        &params.device_id,
        params.thread_id.as_ref(),
        params.project_folder.clone(),
    )
    .await?;
    settled(&looked, &params)?;
    let mut leaving = Kept {
        id: MoveId(new_id()),
        session_id: params.session_id,
        device_id: params.device_id,
        state: MoveState::Waiting,
        since_ms: 0,
        bytes: (0, 0),
        plan: Outgoing {
            device: looked.device.name.clone(),
            thread_id: params.thread_id,
            running: params.running,
            project_folder: params.project_folder,
            continue_with: params.continue_with,
            ..Outgoing::default()
        },
    };
    let held_up = held_up(core, &looked.session, &leaving.plan)
        .await
        .map_err(internal)?;
    if !held_up {
        leaving.state = MoveState::Closing;
    }
    let leaving = begin(core, leaving).await?;
    let shown = leaving.shown();
    if held_up {
        core.moving.spawn(wait(core.clone(), leaving));
    } else {
        core.moving.spawn(go(core.clone(), leaving, looked));
    }
    Ok(shown)
}

/// Trying again after a move to the same device failed goes on with what that one was to.
async fn as_last_time(
    core: &Core,
    mut params: SessionMoveParams,
) -> anyhow::Result<SessionMoveParams> {
    if params.thread_id.is_some() || params.continue_with.is_some() {
        return Ok(params);
    }
    let session = params.session_id.clone();
    let last = core
        .store
        .call(move |db| {
            let all = store::latest(db)?;
            let last = all.into_iter().find(|row| row.session_id == session);
            last.map_or(Ok(None), Leaving::read)
        })
        .await?;
    if let Some(last) = last
        && last.device_id == params.device_id
        && last.plan.why.is_some()
    {
        params.thread_id = last.plan.thread_id;
        params.continue_with = last.plan.continue_with;
    }
    Ok(params)
}

/// Refuses while the check still leaves something open, naming it.
fn settled(looked: &Looked, params: &SessionMoveParams) -> Result<(), RpcError> {
    if let Some(problem) = &looked.problem {
        return Err(bad_request(problem));
    }
    let open = |wanted: fn(&RunningThing) -> bool| {
        let left: Vec<_> = looked.running.iter().filter(|it| wanted(it)).collect();
        (!left.is_empty()).then(|| named(left))
    };
    let refused = match params.running {
        None => open(|_| true)
            .map(|what| format!("Still running: {what}. Say whether to wait or to stop.")),
        Some(MoveRunning::Wait) => {
            open(|it| !it.can_wait).map(|what| format!("This never ends by itself: {what}."))
        }
        Some(MoveRunning::Stop) => open(|it| !it.can_wait && !it.can_stop)
            .map(|what| format!("This needs your answer first: {what}.")),
    };
    if let Some(refused) = refused {
        return Err(bad_request(refused));
    }
    if let Some(missing) = looked.ready.as_ref().and_then(Ready::missing)
        && params.project_folder.is_none()
    {
        return Err(bad_request(format!(
            "The project is not on {}. Say which folder to put it in, such as {}.",
            looked.device.name, missing.folder
        )));
    }
    Ok(())
}

fn named(things: Vec<&RunningThing>) -> String {
    let named: Vec<_> = things.into_iter().map(name_of).collect();
    named.join(", ")
}

fn name_of(thing: &RunningThing) -> String {
    let name = &thing.name;
    match thing.kind {
        RunningKind::Chat => format!("the answer in the chat \"{name}\""),
        RunningKind::Question => format!("the chat \"{name}\", which asked a question"),
        RunningKind::BackgroundAgent => format!("the background agent \"{name}\""),
        RunningKind::BackgroundCommand => format!("the background command \"{name}\""),
        RunningKind::Terminal => format!("the program in the terminal \"{name}\""),
        RunningKind::OtherSession => format!("the session \"{name}\" in the same folder"),
    }
}

/// What locking the session now stops.
fn stopped_by_it(running: &[RunningThing]) -> Vec<String> {
    let own = running
        .iter()
        .filter(|it| it.kind != RunningKind::OtherSession);
    own.map(name_of).collect()
}

/// Saves a new move, with the session locked for it unless it has to wait.
async fn begin(core: &Arc<Core>, mut leaving: Leaving) -> Result<Leaving, RpcError> {
    core.change(move |db, out| {
        const MOVING: &str = "That session is already moving or has moved.";
        let tx = db.transaction()?;
        if devices::get(&tx, &leaving.device_id)?.is_none() {
            return Err(refuse(not_found("That device is not paired.")));
        }
        let Some((place, epoch)) = sessions::place(&tx, &leaving.session_id)? else {
            return Err(refuse(not_found("That session does not exist.")));
        };
        let under_way = store::unfinished(&tx)?;
        if !place.is_here()
            || under_way
                .iter()
                .any(|it| it.session_id == leaving.session_id)
        {
            return Err(refuse(conflict(MOVING)));
        }
        leaving.save(&tx, out)?;
        if leaving.state != MoveState::Waiting {
            lock(&tx, out, &leaving, epoch)?;
        }
        tx.commit()?;
        Ok(leaving)
    })
    .await
}

fn lock(
    db: &rusqlite::Connection,
    out: &mut crate::events::Outbox,
    leaving: &Leaving,
    epoch: u64,
) -> anyhow::Result<()> {
    let place = SessionPlace::Moving {
        device: leaving.plan.device.clone(),
    };
    if let Some(session) = sessions::set_place(db, &leaving.session_id, &place, epoch)? {
        out.broadcast::<OnSessionChanged>(&session);
    }
    Ok(())
}

/// Whether something goes on that the move is to wait for: with `stop` the turn of the chat that
/// asked and what only another session can end, and everything otherwise.
async fn held_up(core: &Arc<Core>, session: &Session, plan: &Outgoing) -> anyhow::Result<bool> {
    let running = check::running(core, session, None).await?;
    if plan.running != Some(MoveRunning::Stop) {
        return Ok(!running.is_empty());
    }
    if running.iter().any(|it| !it.can_stop) {
        return Ok(true);
    }
    Ok(match &plan.thread_id {
        Some(chat) => core.threads.in_turn(core, chat).await,
        None => false,
    })
}

/// Something in a session came to rest, so a move that waits for that looks again.
pub(crate) fn turn_ended(core: &Arc<Core>, _session: &SessionId) {
    // Whichever session it was: one can wait for another in its folder.
    core.moving.quiet.notify_waiters();
}

pub(crate) async fn cancel(core: &Arc<Core>, session: &SessionId) -> Result<Empty, RpcError> {
    match call_off(core, session).await.map_err(internal)? {
        true => Ok(Empty {}),
        false => Err(conflict("That session is not waiting to move.")),
    }
}

/// Ends a move of the session that is still waiting; `false` when there is none. A message of
/// the owner's does this before a chat gets it.
pub(crate) async fn call_off(core: &Arc<Core>, session: &SessionId) -> anyhow::Result<bool> {
    let session = session.clone();
    let called_off = core
        .commit(move |db, out| {
            let mut all = store::unfinished(db)?.into_iter();
            let waiting = all.find(|it| it.session_id == session && it.state == MoveState::Waiting);
            let Some(mut leaving) = waiting.map(Leaving::read).transpose()?.flatten() else {
                return Ok(false);
            };
            leaving.state = MoveState::Cancelled;
            leaving.save(db, out)?;
            Ok(true)
        })
        .await?;
    core.moving.quiet.notify_waiters();
    Ok(called_off)
}

async fn wait(core: Arc<Core>, leaving: Leaving) {
    loop {
        let rested = core.moving.quiet.notified();
        let (id, session) = (leaving.id.clone(), leaving.session_id.clone());
        let now = core
            .store
            .call(move |db| {
                let row = store::get(db, &id)?;
                let waiting = row.is_some_and(|it| it.state == MoveState::Waiting);
                Ok((waiting, sessions::get(db, &session)?))
            })
            .await;
        match now {
            Ok((true, Some(session))) => match held_up(&core, &session, &leaving.plan).await {
                Ok(false) => break,
                Ok(true) => {}
                Err(err) => tracing::error!("cannot tell what runs in a session: {err:#}"),
            },
            Ok((true, None)) => {
                // The session was deleted.
                if let Err(err) = call_off(&core, &leaving.session_id).await {
                    tracing::error!("cannot end the move of a deleted session: {err:#}");
                }
                return;
            }
            Ok((false, _)) => return,
            Err(err) => tracing::error!("cannot read a waiting move: {err:#}"),
        }
        tokio::select! {
            () = rested => {}
            () = sleep(LOOK_AGAIN) => {}
        }
    }
    // The other device may have changed since the owner asked.
    let looked = check::look(
        &core,
        &leaving.session_id,
        &leaving.device_id,
        None,
        leaving.plan.project_folder.clone(),
    )
    .await;
    let looked = match looked {
        Ok(looked) if looked.problem.is_none() => looked,
        Ok(looked) => return fail(&core, leaving, looked.problem.unwrap_or_default()).await,
        Err(err) => return fail(&core, leaving, err.message).await,
    };
    match closing(&core, leaving.clone()).await {
        Ok(Some(leaving)) => go(core, leaving, looked).await,
        Ok(None) => {}
        Err(err) => {
            tracing::error!("cannot lock a session for its move: {err:#}");
            fail(&core, leaving, NOT_SAVED.into()).await;
        }
    }
}

/// Locks the session of a move that waited; `None` when the owner called it off meanwhile.
async fn closing(core: &Arc<Core>, mut leaving: Leaving) -> anyhow::Result<Option<Leaving>> {
    core.commit(move |db, out| {
        let tx = db.transaction()?;
        let row = store::get(&tx, &leaving.id)?;
        let place = sessions::place(&tx, &leaving.session_id)?;
        let (Some(row), Some((SessionPlace::Here, epoch))) = (row, place) else {
            return Ok(None);
        };
        if row.state != MoveState::Waiting {
            return Ok(None);
        }
        leaving.state = MoveState::Closing;
        leaving.save(&tx, out)?;
        lock(&tx, out, &leaving, epoch)?;
        tx.commit()?;
        Ok(Some(leaving))
    })
    .await
}

/// The move from the moment its session is locked.
async fn go(core: Arc<Core>, mut leaving: Leaving, looked: Looked) {
    let staging = outgoing_dir(&core.config.data_dir, &leaving.id);
    let carried = carry(&core, &mut leaving, &looked, &staging).await;
    // They hold copies of files such as `.env`, and the other device has them now or never will.
    delete_folder(&staging).await;
    match carried {
        Ok(()) => tell_to_go(&core, leaving).await,
        Err(Stopped(why)) => fail(&core, leaving, why).await,
    }
}

fn outgoing_dir(data_dir: &Path, id: &MoveId) -> PathBuf {
    data_dir.join(OUTGOING_DIR).join(&id.0)
}

/// Everything up to the hand-over, which it ends with.
async fn carry(
    core: &Arc<Core>,
    leaving: &mut Leaving,
    looked: &Looked,
    staging: &Path,
) -> Result<(), Stopped> {
    let Some(ready) = &looked.ready else {
        return stopped("Feresa could not tell whether the session can move.");
    };
    let frozen = core.threads.freeze(core, &leaving.session_id).await;
    frozen.map_err(|still| Stopped(still.why))?;

    leaving.state = MoveState::Sending;
    save(core, leaving).await?;
    let name = leaving.plan.device.clone();
    let (prepare, parts) = pack(core, leaving, looked, ready, staging).await?;
    leaving.bytes = (0, parts.iter().map(|it| it.bytes).sum());
    leaving.plan.announced = true;
    save(core, leaving).await?;
    core.moving.track(leaving.shown());

    match ask(core, leaving, Ask::Prepare(Box::new(prepare))).await? {
        Answer::Prepared(_) => {}
        other => return stopped(Reply::Answer(other).refusal(&name)),
    }
    for part in &parts {
        let progress = |sent| core.moving.progress(core, &leaving.id, &part.name, sent);
        let file = staging.join(&part.name);
        let sent = core
            .devices
            .send_part(&leaving.device_id, part.clone(), &file, progress);
        sent.await.map_err(|err| Stopped(err.to_string()))?;
    }

    core.moving.untrack(&leaving.id);
    leaving.state = MoveState::Installing;
    save(core, leaving).await?;
    let install = Ask::Install {
        move_id: leaving.id.clone(),
    };
    match ask(core, leaving, install).await? {
        Answer::Installed { left_out, latest } => {
            leaving.plan.left_out.extend(left_out);
            leaving.plan.notes.extend(latest);
        }
        other => return stopped(Reply::Answer(other).refusal(&name)),
    }
    hand_over(core, leaving).await
}

async fn save(core: &Arc<Core>, leaving: &mut Leaving) -> Result<(), Stopped> {
    let mut saving = leaving.clone();
    let saved = core.commit(move |db, out| {
        saving.save(db, out)?;
        Ok(saving)
    });
    *leaving = saved.await.map_err(broke(NOT_SAVED))?;
    Ok(())
}

async fn ask(core: &Core, leaving: &Leaving, ask: Ask) -> Result<Answer, Stopped> {
    core.devices
        .ask(&leaving.device_id, ask)
        .await
        .map_err(|err| {
            tracing::warn!("a move got no answer: {err}");
            Stopped(format!("{} stopped answering.", leaving.plan.device))
        })
}

const NOT_PACKED: &str = "The session's work could not be packed.";

/// Writes the parts into the staging folder, and answers how the move is announced.
async fn pack(
    core: &Arc<Core>,
    leaving: &mut Leaving,
    looked: &Looked,
    ready: &Ready,
    staging: &Path,
) -> Result<(Prepare, Vec<Part>), Stopped> {
    let not_packed = || broke(NOT_PACKED);
    let making = staging.to_owned();
    let made = blocking(move || Ok(std::fs::create_dir_all(making)?)).await;
    made.map_err(not_packed())?;
    let folder = PathBuf::from(&looked.session.workdir);
    let (tips, whole) = match &ready.found {
        Found::Here { tips } => (&tips[..], false),
        Found::Missing { .. } => (&[][..], true),
    };
    let bundle = staging.join(BUNDLE);
    let work = work::pack(&folder, &leaving.session_id, tips, whole, &bundle)
        .await
        .map_err(not_packed())?;
    let picked = ignored::pick(&folder).await.map_err(not_packed())?;

    let id = leaving.session_id.clone();
    let base = work.base.clone();
    let (records, epoch, project) = core
        .store
        .call(move |db| {
            let mut records = records::read(db, &id)?;
            records.base = base;
            let (_, epoch) = sessions::place(db, &id)?.unwrap_or_default();
            let project = projects::path(db, &records.session.project_id)?;
            Ok((records, epoch, project))
        })
        .await
        .map_err(not_packed())?;
    let (origin, origin_head) = match project.filter(|_| whole) {
        Some(project) => origin_of(Path::new(&project)).await.map_err(not_packed())?,
        None => (None, None),
    };

    let (data_dir, projects_dir) = (
        core.config.data_dir.clone(),
        ready.home.projects_dir.clone(),
    );
    let (into, from, move_id) = (staging.to_owned(), folder, leaving.id.clone());
    let folders = picked.folders.clone();
    let (session, ignored, parts) = blocking(move || {
        let ignored = ignored::pack(&from, &picked, &into)?;
        let chats = records.threads.iter();
        let chats = chats.filter_map(|it| it.thread.agent_session_id.clone());
        let ids: Vec<_> = chats.collect();
        conversations::pack(&projects_dir, &ids, &into)?;
        records::pack(&records, &data_dir, &into)?;
        let mut names = PARTS.to_vec();
        if videos::pack(&records, &data_dir, &into)? {
            names.extend(videos::PARTS);
        }
        let parts = names
            .iter()
            .map(|name| Part::of(move_id.clone(), name, &into.join(name)))
            .collect::<std::io::Result<Vec<_>>>()?;
        Ok((records.session, ignored, parts))
    })
    .await
    .map_err(not_packed())?;

    leaving.plan.work = Some(work.clone());
    leaving.plan.left_out = ignored.left_out.clone();
    leaving.plan.ignored = ignored.sent;
    let announced = parts.iter().map(|part| Announced {
        name: part.name.clone(),
        bytes: part.bytes,
        sha256: part.sha256.clone(),
    });
    let prepare = Prepare {
        move_id: leaving.id.clone(),
        session_id: leaving.session_id.clone(),
        title: session.title,
        project: ready.marks.name.clone(),
        called: leaving.plan.device.clone(),
        epoch: epoch + 1,
        marks: ready.marks.clone(),
        folder: match &ready.found {
            Found::Missing { folder } => Some(folder.clone()),
            Found::Here { .. } => leaving.plan.project_folder.clone(),
        },
        origin,
        origin_head,
        work,
        parts: announced.collect(),
        note: Note {
            thread_id: leaving.plan.thread_id.clone(),
            old_folder: session.workdir,
            stopped: stopped_by_it(&looked.running),
            left_out: ignored.left_out,
            folders,
            continue_with: leaving.plan.continue_with.clone(),
        },
    };
    Ok((prepare, parts))
}

/// `origin`'s address without a login, and its default branch.
pub(crate) async fn origin_of(project: &Path) -> anyhow::Result<(Option<String>, Option<String>)> {
    let said = git::output(project, &["remote", "get-url", "origin"]).await?;
    let origin = said.status.success().then(|| {
        let address = String::from_utf8_lossy(&said.stdout);
        without_login(address.trim())
    });
    let head = worktrees::origin_head(project).await?;
    let head = head.and_then(|head| Some(head.strip_prefix("origin/")?.to_owned()));
    Ok((origin, head))
}

/// The address without what can hold a password or a token. The name `ssh` signs in with stays.
fn without_login(address: &str) -> String {
    let Some((scheme, rest)) = address.split_once("://") else {
        return address.to_owned();
    };
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let Some((login, host)) = host.rsplit_once('@') else {
        return address.to_owned();
    };
    let user = login.split(':').next().unwrap_or_default();
    if scheme.eq_ignore_ascii_case("ssh") && !user.is_empty() {
        format!("{scheme}://{user}@{host}{path}")
    } else {
        format!("{scheme}://{host}{path}")
    }
}

/// Gives the session away. Up to this write it is this device's.
async fn hand_over(core: &Arc<Core>, leaving: &mut Leaving) -> Result<(), Stopped> {
    let mut saving = leaving.clone();
    let handed_over = core.commit(move |db, out| {
        // With it, the names of what stayed on the other device.
        saving.save(db, out)?;
        let session = store::hand_over(db, &saving.id)?;
        out.broadcast::<OnSessionChanged>(&session);
        saving.state = MoveState::Moved;
        saving.since_ms = session.updated_ms.max(crate::store::now_ms());
        // The session is gone by now, whether or not its time can be saved.
        if let Err(err) = saving.save(db, out) {
            tracing::error!("cannot save when a session was handed over: {err:#}");
        }
        Ok(saving)
    });
    *leaving = handed_over.await.map_err(broke(NOT_SAVED))?;
    Ok(())
}

/// Repeats the go until the other device has the session running.
pub(super) async fn tell_to_go(core: &Arc<Core>, mut leaving: Leaving) {
    let go = Ask::Go {
        move_id: leaving.id.clone(),
    };
    match until_answered(core, &leaving, go).await {
        Some(Answer::Live) => leaving.state = MoveState::Done,
        Some(answer) => {
            tracing::error!("a session that was handed over was not taken: {answer:?}");
            leaving.plan.notes.push(format!(
                "{} says it does not have this session. Press Use here again to go on here.",
                leaving.plan.device
            ));
        }
        None => return,
    }
    if let Err(Stopped(why)) = save(core, &mut leaving).await {
        tracing::error!("{why}");
    }
}

/// Asks until there is an answer that settles it; `None` when the device is not paired any more
/// or the move is not what it was.
async fn until_answered(core: &Core, leaving: &Leaving, ask: Ask) -> Option<Answer> {
    let mut pause = Duration::from_millis(500);
    loop {
        if core.devices.paired(&leaving.device_id).ok()?.online {
            match core.devices.ask(&leaving.device_id, ask.clone()).await {
                // Not yet done with it.
                Ok(Answer::MoveIs(_)) => {}
                Ok(answer) => return Some(answer),
                Err(err) => tracing::warn!("the end of a move got no answer: {err}"),
            }
        }
        sleep(pause).await;
        pause = (pause * 2).min(ASK_AGAIN);
        let id = leaving.id.clone();
        let now = core.store.call(move |db| store::get(db, &id)).await;
        if let Ok(now) = now
            && now.is_none_or(|it| it.state != leaving.state)
        {
            return None;
        }
    }
}

/// Ends a move that was not handed over: the session goes on here, and the owner hears why.
async fn fail(core: &Arc<Core>, leaving: Leaving, why: String) {
    core.moving.untrack(&leaving.id);
    if let Some(leaving) = unlock(core, leaving, &why).await {
        failed(core, leaving, &why).await;
    }
}

/// Saves that the move failed, which leaves the session with this device. `None` when that
/// cannot be saved: the session then stays locked until the next start.
pub(super) async fn unlock(core: &Arc<Core>, mut leaving: Leaving, why: &str) -> Option<Leaving> {
    leaving.state = MoveState::Cancelled;
    leaving.plan.why = Some(why.to_owned());
    let mut saving = leaving.clone();
    let saved = core.commit(move |db, out| {
        let tx = db.transaction()?;
        // First, as it is refused once the session is handed over.
        saving.save(&tx, out)?;
        if let Some((SessionPlace::Moving { .. }, epoch)) =
            sessions::place(&tx, &saving.session_id)?
            && let Some(session) =
                sessions::set_place(&tx, &saving.session_id, &SessionPlace::Here, epoch)?
        {
            out.broadcast::<OnSessionChanged>(&session);
        }
        tx.commit()?;
        Ok(saving)
    });
    let failed = |err| tracing::error!("cannot end a move that failed: {err:#}");
    saved.await.map_err(failed).ok()
}

/// Goes on here after a move that failed, and has the other device undo its part.
pub(super) async fn failed(core: &Arc<Core>, leaving: Leaving, why: &str) {
    let text = format!(
        "This session could not move to {}. {why} It stays here.",
        leaving.plan.device
    );
    tell_and_wake(core, &leaving, text).await;
    if leaving.plan.announced {
        tell_of_the_end(core, leaving).await;
    }
}

async fn tell_and_wake(core: &Arc<Core>, leaving: &Leaving, text: String) {
    let (session, asked) = (leaving.session_id.clone(), leaving.plan.thread_id.as_ref());
    if let Err(err) = say(core, session, asked, NoticeKind::Error, text).await {
        tracing::error!("cannot read the chats of a move that failed: {err:#}");
    }
    core.threads.wake(core, &leaving.session_id).await;
}

/// Says `text` in the chat that asked for the move, or in the one used last.
pub(super) async fn say(
    core: &Arc<Core>,
    session: SessionId,
    asked: Option<&ThreadId>,
    kind: NoticeKind,
    text: String,
) -> anyhow::Result<()> {
    let chats = core.store.call(move |db| threads::list(db, &session));
    if let Some(chat) = goes_on(&chats.await?, asked) {
        core.threads.say(core, &chat, kind, text).await;
    }
    Ok(())
}

/// The chat that asked for the move, or the one used last.
pub(super) fn goes_on(
    chats: &[feresa_protocol::Thread],
    asked: Option<&ThreadId>,
) -> Option<ThreadId> {
    let asked = chats.iter().find(|chat| Some(&chat.id) == asked);
    let last = || chats.iter().max_by_key(|chat| chat.updated_ms);
    asked.or_else(last).map(|chat| chat.id.clone())
}

/// Tells the other device to undo what it has of the move, and names what had to stay there.
pub(super) async fn tell_of_the_end(core: &Arc<Core>, mut leaving: Leaving) {
    let cancel = Ask::Cancel {
        move_id: leaving.id.clone(),
    };
    let Some(answer) = until_answered(core, &leaving, cancel).await else {
        return;
    };
    match answer {
        Answer::Cancelled { left } => leaving.plan.notes.extend(left),
        // It has the session running, so the two compare whose copy is the newer one.
        other => {
            tracing::warn!("a cancelled move was answered with {other:?}");
            meet(core, &leaving.device_id).await;
        }
    }
    leaving.plan.announced = false;
    if let Err(Stopped(why)) = save(core, &mut leaving).await {
        tracing::error!("{why}");
    }
}

/// How much of what is here of a session that moved away the other device has had.
pub(crate) async fn sent_of(core: &Core, session: &Session) -> anyhow::Result<Sent> {
    if !matches!(session.place, SessionPlace::Moved { .. }) {
        return Ok(Sent::Nothing);
    }
    let id = session.id.clone();
    let sent = core.store.call(move |db| last_sent(db, &id)).await?;
    let Some(work) = sent.and_then(|sent| sent.plan.work) else {
        return Ok(Sent::Nothing);
    };
    let saved = work::saved_as(Path::new(&session.workdir), &work).await;
    let whole = saved.unwrap_or_else(|err| {
        tracing::warn!("cannot tell whether a moved session is as it was sent: {err:#}");
        false
    });
    Ok(if whole {
        Sent::All(work.head)
    } else {
        Sent::UpTo(work.head)
    })
}

/// Lets go of the commits that keep the work of a session that is deleted.
pub(crate) async fn forget_work(core: &Core, session: &Session) {
    let project = session.project_id.clone();
    let forgotten = async {
        let path = core.store.call(move |db| projects::path(db, &project));
        if let Some(path) = path.await?
            && git::is_repo(Path::new(&path))
        {
            let reference = format!("{}{}", work::MOVE_REFS, session.id.0);
            git::run(Path::new(&path), &["update-ref", "-d", &reference]).await?;
        }
        anyhow::Ok(())
    };
    if let Err(err) = forgotten.await {
        tracing::warn!("cannot forget the work of a deleted session: {err:#}");
    }
}

/// The move that last took the session away from here.
pub(super) fn last_sent(
    db: &rusqlite::Connection,
    session: &SessionId,
) -> anyhow::Result<Option<Leaving>> {
    store::last_handed_over(db, session)?.map_or(Ok(None), Leaving::read)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_loses_its_login() {
        for (address, plain) in [
            (
                "https://me:token@example.com/a/b.git",
                "https://example.com/a/b.git",
            ),
            ("https://token@example.com/a", "https://example.com/a"),
            ("https://example.com/a@b", "https://example.com/a@b"),
            (
                "ssh://git:pw@example.com:22/a",
                "ssh://git@example.com:22/a",
            ),
            ("git@example.com:a/b.git", "git@example.com:a/b.git"),
            (r"C:\repos\a", r"C:\repos\a"),
        ] {
            assert_eq!(without_login(address), plain, "{address}");
        }
    }
}
