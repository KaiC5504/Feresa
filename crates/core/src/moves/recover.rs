//! Moves that a core left unfinished, and which of two devices keeps a session that both have.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use feresa_protocol::{
    DeviceId, NoticeKind, OnSessionChanged, RpcError, Session, SessionId, SessionPlace, ThreadId,
};
use rusqlite::Connection;
use tokio::time::sleep;

use super::plan::{Coming, Kept, Leaving, Side};
use super::receive::{arrive, go, wake};
use super::send::{self, OUTGOING_DIR, call_off, goes_on, tell_of_the_end, tell_to_go};
use super::undo::{give_up, keep_undoing, tidy};
use super::wire::{Answer, Ask};
use super::{delete_folder, plan, work};
use crate::Core;
use crate::git;
use crate::router::{conflict, internal, not_found};
use crate::session_work::not_here;
use crate::store::moves::{self as store, MoveRow, MoveState};
use crate::store::{devices, now_ms, sessions, threads};

const CLOSED: &str = "Feresa was closed before the move was done.";
/// The pauses before a session that must not run here is frozen once more.
const FREEZE_AGAIN: Duration = Duration::from_secs(5);

/// Takes up or ends what the last core left of its moves. Before any chat is resumed, so none is
/// that belongs to another device.
pub(crate) async fn recover(core: &Arc<Core>) {
    delete_folder(&core.config.data_dir.join(OUTGOING_DIR)).await;
    let left = core.store.call(|db| {
        let mut all = store::unfinished(db)?;
        all.extend(store::cancelled(db)?);
        Ok(all)
    });
    let left = left.await.unwrap_or_else(|err| {
        tracing::error!("cannot read the moves that were not finished: {err:#}");
        Vec::new()
    });
    for row in left {
        if row.outgoing {
            if let Some(leaving) = read::<plan::Outgoing>(row) {
                take_up(core, leaving).await;
            }
        } else if let Some(coming) = read::<plan::Incoming>(row) {
            if let Some(target) = &coming.plan.target {
                clear_locks(target.repo()).await;
            }
            // Before it is ready here the other device cannot have handed the session over.
            if coming.state == MoveState::Receiving || coming.plan.undoing {
                keep_undoing(core, &coming.id);
            }
        }
    }
    if let Err(err) = tidy(core).await {
        tracing::error!("cannot clear what is left of earlier moves: {err:#}");
    }
}

/// Gives git back what a landing cut off had locked.
async fn clear_locks(repo: &Path) {
    if !git::is_repo(repo) {
        return;
    }
    match work::clear_locks(repo).await {
        Ok(left) if left.is_empty() => {}
        Ok(left) => tracing::warn!("a move left {}", left.join(", ")),
        Err(err) => tracing::warn!("cannot look for what a move locked: {err:#}"),
    }
}

fn read<P: Side>(row: MoveRow) -> Option<Kept<P>> {
    let id = row.id.clone();
    Kept::read(row).unwrap_or_else(|err| {
        tracing::error!("cannot read the move {}: {err:#}", id.0);
        None
    })
}

async fn take_up(core: &Arc<Core>, leaving: Leaving) {
    let at_work = core.clone();
    match leaving.state {
        MoveState::Moved => core
            .moving
            .spawn(async move { tell_to_go(&at_work, leaving).await }),
        MoveState::Cancelled if leaving.plan.announced => {
            core.moving
                .spawn(async move { tell_of_the_end(&at_work, leaving).await });
        }
        MoveState::Cancelled => {}
        _ => {
            if let Some(leaving) = send::unlock(core, leaving, CLOSED).await {
                core.moving
                    .spawn(async move { send::failed(&at_work, leaving, CLOSED).await });
            }
        }
    }
}

/// Makes a session run here that moved away or that never got its go. The other device's copy
/// gives way when the two meet.
pub(crate) async fn take(core: &Arc<Core>, id: &SessionId) -> Result<Session, RpcError> {
    let session = id.clone();
    let coming = core
        .store
        .call(move |db| {
            let mut all = store::unfinished(db)?.into_iter();
            let row = all.find(|row| !row.outgoing && row.session_id == session);
            row.map_or(Ok(None), Coming::read)
        })
        .await
        .map_err(internal)?;
    if let Some(coming) = coming {
        return carry_on_here(core, coming).await;
    }
    use_here_again(core, id).await
}

async fn use_here_again(core: &Arc<Core>, id: &SessionId) -> Result<Session, RpcError> {
    let id = id.clone();
    let taken = core
        .commit(move |db, out| {
            let tx = db.transaction()?;
            let Some((place, epoch)) = sessions::place(&tx, &id)? else {
                return Ok(Err(not_found("That session does not exist.")));
            };
            let SessionPlace::Moved { device_id, .. } = &place else {
                let refused = not_here(&place);
                return Ok(Err(refused.unwrap_or_else(|| {
                    conflict("That session runs on this device already.")
                })));
            };
            let mut all = store::unfinished(&tx)?.into_iter();
            let row = all.find(|row| row.outgoing && row.session_id == id);
            let mut ended = None;
            if let Some(mut leaving) = row.map(Leaving::read).transpose()?.flatten() {
                store::take_back(&tx, &leaving.id)?;
                leaving.state = MoveState::Cancelled;
                leaving.since_ms = now_ms();
                leaving.save(&tx, out)?;
                ended = Some(leaving);
            }
            let session = sessions::set_place(&tx, &id, &SessionPlace::Here, epoch + 1)?;
            let session = session.context("the session is gone")?;
            out.broadcast::<OnSessionChanged>(&session);
            tx.commit()?;
            Ok(Ok((session, device_id.clone(), ended)))
        })
        .await
        .map_err(internal)?;
    let (session, device, ended) = taken?;
    core.store.back_up().await;
    wake(core, session.id.clone());
    let at_work = core.clone();
    core.moving.spawn(async move {
        match ended {
            Some(leaving) => tell_of_the_end(&at_work, leaving).await,
            None => meet(&at_work, &device).await,
        }
    });
    Ok(session)
}

/// Does what the go would have done, for a session whose other device does not say it.
async fn carry_on_here(core: &Arc<Core>, coming: Coming) -> Result<Session, RpcError> {
    let device = core.devices.name_of(&coming.device_id);
    let what_of = Ask::WhatOf {
        move_id: coming.id.clone(),
    };
    // One that can be asked knows better than the owner whether the session is still its own.
    let above = match core.devices.ask(&coming.device_id, what_of).await {
        Ok(Answer::MoveIs(MoveState::Moved)) => 0,
        Ok(_) => {
            return Err(conflict(format!(
                "That session is still moving from {device}."
            )));
        }
        Err(_) => 1,
    };
    let arriving = core.moving.arriving(&coming.id);
    let _held = arriving.held.lock().await;
    let (id, session) = (coming.id.clone(), coming.session_id.clone());
    let now = core.store.call(move |db| Coming::get(db, &id)).await;
    let now = now.map_err(internal)?;
    if let Some(coming) = now.filter(|it| it.state == MoveState::Ready && !it.plan.undoing) {
        arrive(core, coming, above).await.map_err(internal)?;
    }
    let there = core.store.call(move |db| sessions::get(db, &session)).await;
    match there.map_err(internal)? {
        Some(session) if session.place.is_here() => Ok(session),
        _ => Err(conflict(format!(
            "That session has not arrived whole. Turn {device} on to go on with it."
        ))),
    }
}

/// Settles with a device that is back what the two left open.
pub(crate) async fn meet(core: &Arc<Core>, peer: &DeviceId) {
    let from = peer.clone();
    let read = core.store.call(move |db| {
        let mut waiting = store::unfinished(db)?;
        waiting.retain(|row| row.device_id == from && row.state == MoveState::Ready);
        Ok((waiting, sessions::running_here(db)?))
    });
    let (waiting, ours) = match read.await {
        Ok(read) => read,
        Err(err) => return tracing::error!("cannot compare sessions with a device: {err:#}"),
    };
    for row in waiting {
        let move_id = row.id.clone();
        match core.devices.ask(peer, Ask::WhatOf { move_id }).await {
            Ok(Answer::MoveIs(MoveState::Moved)) => {
                go(core, peer, &row.id).await;
            }
            Ok(Answer::MoveIs(MoveState::Cancelled)) => {
                if let Err(err) = give_up(core, &row.id).await {
                    tracing::error!("cannot undo a cancelled move yet: {err:#}");
                    keep_undoing(core, &row.id);
                }
            }
            Ok(_) => {}
            Err(err) => tracing::warn!("a device did not say how a move stands: {err}"),
        }
    }
    match core.devices.ask(peer, Ask::Epochs(ours)).await {
        Ok(Answer::Epochs(theirs)) => give_way(core, peer, theirs).await,
        Ok(_) => tracing::warn!("a device did not compare its sessions"),
        Err(err) => tracing::warn!("a device did not compare its sessions: {err}"),
    }
}

/// Answers a device that says which sessions run there, with those that run here.
pub(super) async fn compare(
    core: &Arc<Core>,
    from: &DeviceId,
    theirs: Vec<(SessionId, u64)>,
) -> Answer {
    // Read first: one that gives way here is no news to the other device.
    let ours = core.store.call(|db| sessions::running_here(db)).await;
    let asked: std::collections::HashSet<_> = theirs.iter().map(|(id, _)| id.clone()).collect();
    give_way(core, from, theirs).await;
    match ours {
        Ok(mut ours) => {
            ours.retain(|(id, _)| asked.contains(id));
            Answer::Epochs(ours)
        }
        Err(err) => {
            tracing::error!("cannot compare sessions with a device: {err:#}");
            Answer::Refused("The other device could not read its sessions.".into())
        }
    }
}

/// Locks each session that also runs on that device in a newer copy. Of two that are as new, the
/// one on the device with the higher id stays, which both work out alike.
async fn give_way(core: &Arc<Core>, to: &DeviceId, theirs: Vec<(SessionId, u64)>) {
    let Some(own) = core.devices.own_id() else {
        return;
    };
    let device = to.clone();
    let lost = core.commit(move |db, out| {
        let tx = db.transaction()?;
        // It may have been unpaired since it said so.
        let Some(paired) = devices::get(&tx, &device)? else {
            return Ok(Vec::new());
        };
        let mut lost = Vec::new();
        for (id, there) in theirs {
            if !is_older(&tx, &id, there, own.0 < device.0)? {
                continue;
            }
            let place = SessionPlace::Moved {
                device_id: device.clone(),
                device: paired.name.clone(),
            };
            if let Some(session) = sessions::set_place(&tx, &id, &place, there)? {
                out.broadcast::<OnSessionChanged>(&session);
                lost.push(id);
            }
        }
        tx.commit()?;
        Ok(lost)
    });
    let lost = match lost.await {
        Ok(lost) => lost,
        Err(err) => return tracing::error!("cannot lock sessions that run elsewhere: {err:#}"),
    };
    let device = core.devices.name_of(to);
    for id in lost {
        core.moving.spawn(end(core.clone(), id, device.clone()));
    }
}

fn is_older(db: &Connection, id: &SessionId, there: u64, yields: bool) -> anyhow::Result<bool> {
    Ok(match sessions::place(db, id)? {
        // Neither copy ever moved when both are at zero, as in a data folder copied by hand.
        Some((SessionPlace::Here, here)) => here < there || (here == there && here > 0 && yields),
        _ => false,
    })
}

/// Ends what still works in a session that was just locked for good.
async fn end(core: Arc<Core>, id: SessionId, device: String) {
    if let Err(err) = call_off(&core, &id).await {
        tracing::error!("cannot call off the move of a session that runs elsewhere: {err:#}");
    }
    while let Err(still) = core.threads.freeze(&core, &id).await {
        tracing::warn!(
            "a session that runs elsewhere is not closed yet: {}",
            still.why
        );
        sleep(FREEZE_AGAIN).await;
    }
    let chats = core.store.call(move |db| threads::list(db, &id)).await;
    let last = chats.map(|chats| goes_on(&chats, None::<&ThreadId>));
    if let Ok(Some(chat)) = last {
        let text = format!(
            "This session goes on from its newer copy on {device}, so it stopped here. Its files here stay as they are."
        );
        core.threads.say(&core, &chat, NoticeKind::Info, text).await;
    }
}
