//! Whether a session may work on this device, and the work done for one outside its chats and
//! shells: posting an issue, opening a pull request, changing its folder. That work is begun
//! under the database lock, where the session's place is written too, so once the session is
//! locked all that is still under way is known here and nothing more begins.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use feresa_protocol::{RpcError, Session, SessionId, SessionPlace};
use tokio::sync::watch;

use crate::Core;
use crate::router::{conflict, internal, not_found};
use crate::store::sessions;

#[derive(Clone, Default)]
pub(crate) struct SessionWork {
    under_way: Arc<watch::Sender<HashMap<SessionId, usize>>>,
    /// Sessions being deleted, in which nothing may start.
    going: Arc<watch::Sender<HashSet<SessionId>>>,
}

/// Keeps all work from starting in a session that is being deleted, until it is dropped.
pub(crate) struct Going {
    work: SessionWork,
    session: SessionId,
}

impl Drop for Going {
    fn drop(&mut self) {
        self.work.going.send_modify(|all| {
            all.remove(&self.session);
        });
    }
}

/// How long work already under way gets before a delete gives up.
const WORK_GRACE: Duration = Duration::from_secs(20);

/// Work under way in a session, until it is dropped.
pub(crate) struct Working {
    work: SessionWork,
    session: SessionId,
}

impl SessionWork {
    /// For a caller that holds the database and has seen there that the session may work.
    pub(crate) fn begin(&self, session: &SessionId) -> Working {
        self.under_way
            .send_modify(|all| *all.entry(session.clone()).or_default() += 1);
        Working {
            work: self.clone(),
            session: session.clone(),
        }
    }

    /// For a caller that holds the database; `None` while another delete has it.
    fn let_go(&self, session: &SessionId) -> Option<Going> {
        let is_first = |all: &mut HashSet<SessionId>| all.insert(session.clone());
        self.going.send_if_modified(is_first).then(|| Going {
            work: self.clone(),
            session: session.clone(),
        })
    }

    /// Why nothing may start in the session now, wherever it is; `None` when it may.
    pub(crate) fn is_going(&self, session: &SessionId) -> Option<RpcError> {
        self.unless_going(session, || ()).err()
    }

    /// Does `work`, which must be short, unless the session is being deleted. A delete that begins
    /// meanwhile waits for it.
    pub(crate) fn unless_going<T>(
        &self,
        session: &SessionId,
        work: impl FnOnce() -> T,
    ) -> Result<T, RpcError> {
        let going = self.going.borrow();
        if going.contains(session) {
            return Err(conflict("This session is being deleted."));
        }
        Ok(work())
    }

    /// As [`not_here`], and also refuses for a session that is being deleted.
    pub(crate) fn refuses(&self, session: &Session) -> Option<RpcError> {
        not_here(&session.place).or_else(|| self.is_going(&session.id))
    }

    /// Returns once no work is under way in the session.
    pub(crate) async fn finished(&self, session: &SessionId) {
        let mut under_way = self.under_way.subscribe();
        // Fails only when the sender is gone, and `self` holds it.
        let _ = under_way.wait_for(|all| !all.contains_key(session)).await;
    }
}

impl Drop for Working {
    fn drop(&mut self) {
        self.work.under_way.send_modify(|all| {
            if let Some(count) = all.get_mut(&self.session) {
                *count -= 1;
                if *count == 0 {
                    all.remove(&self.session);
                }
            }
        });
    }
}

/// The answer to anything that would work in a session with this place; `None` when it is here.
pub(crate) fn not_here(place: &SessionPlace) -> Option<RpcError> {
    let message = match place {
        SessionPlace::Here => return None,
        SessionPlace::Moving { device } => format!("This session is moving to {device}."),
        SessionPlace::Moved { device, .. } => format!("This session runs on {device} now."),
        SessionPlace::Arriving { device, .. } => {
            format!("This session is still arriving from {device}.")
        }
    };
    Some(conflict(message))
}

/// As [`not_here`], but a session that has moved away for good is let through.
pub(crate) fn on_the_move(place: &SessionPlace) -> Option<RpcError> {
    match place {
        SessionPlace::Here | SessionPlace::Moved { .. } => None,
        SessionPlace::Moving { .. } | SessionPlace::Arriving { .. } => not_here(place),
    }
}

impl Core {
    /// The session, when it runs on this device. What the caller then does can overlap with the
    /// session being locked; work that must not takes [`Core::work_in`].
    pub(crate) async fn session_here(&self, id: &SessionId) -> Result<Session, RpcError> {
        let session = self.session(id).await?;
        self.session_work.refuses(&session).map_or(Ok(session), Err)
    }

    /// The session, when it runs on this device, and a hold that a freeze of it waits for.
    pub(crate) async fn work_in(&self, id: &SessionId) -> Result<(Session, Working), RpcError> {
        self.work_unless(id, not_here).await
    }

    /// As [`Core::work_in`], with `refuse` saying which places the work cannot be done in.
    pub(crate) async fn work_unless(
        &self,
        id: &SessionId,
        refuse: fn(&SessionPlace) -> Option<RpcError>,
    ) -> Result<(Session, Working), RpcError> {
        self.begin_work(id, refuse, false).await
    }

    /// The session to delete, which may be held for that already.
    pub(crate) async fn work_to_delete(
        &self,
        id: &SessionId,
    ) -> Result<(Session, Working), RpcError> {
        self.begin_work(id, on_the_move, true).await
    }

    /// Keeps anything new from starting in the session, and returns once what was under way is
    /// over. A delete that has it already is waited for.
    pub(crate) async fn hold_to_delete(&self, id: &SessionId) -> Result<Going, RpcError> {
        let work = &self.session_work;
        let going = loop {
            // Fails only when the sender is gone, and `self` holds it.
            let mut others = work.going.subscribe();
            let _ = others.wait_for(|all| !all.contains(id)).await;
            let (work, id) = (work.clone(), id.clone());
            let held = self.store.call(move |_| Ok(work.let_go(&id))).await;
            if let Some(going) = held.map_err(internal)? {
                break going;
            }
        };
        if tokio::time::timeout(WORK_GRACE, work.finished(id))
            .await
            .is_err()
        {
            return Err(conflict(
                "Feresa is still doing something for it. Try again in a moment.",
            ));
        }
        Ok(going)
    }

    async fn begin_work(
        &self,
        id: &SessionId,
        refuse: fn(&SessionPlace) -> Option<RpcError>,
        to_delete: bool,
    ) -> Result<(Session, Working), RpcError> {
        let id = id.clone();
        let work = self.session_work.clone();
        self.store
            .call(move |db| {
                let Some(session) = sessions::get(db, &id)? else {
                    return Ok(Err(not_found("That session does not exist.")));
                };
                let going = || work.is_going(&session.id).filter(|_| !to_delete);
                Ok(match refuse(&session.place).or_else(going) {
                    Some(refused) => Err(refused),
                    None => {
                        let working = work.begin(&session.id);
                        Ok((session, working))
                    }
                })
            })
            .await
            .map_err(internal)?
    }
}
