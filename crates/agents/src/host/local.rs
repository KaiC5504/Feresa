//! `LocalHost`: the helper's engine run in this process, for a core with no helper and as the
//! stand-in helper in tests. Its children live as long as it does, whichever core uses it. A
//! core reaches it as it reaches the helper, with a task here in place of the helper's pipe.

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use feresa_helper::engine::{Engine, Limits, Outlet};
use feresa_helper_protocol::{ChildInfo, FromHelper, ToHelper};
use tokio::sync::mpsc;

use super::helper::{Conn, ConnShared, lock};
use super::{BoxFuture, Child, ChildKey, HostKind, ProcessHost, SpawnSpec};

const SHUTDOWN_PER_TREE: Duration = Duration::from_secs(5);

pub struct LocalHost {
    engine: Arc<Engine>,
    tapes: Option<PathBuf>,
    /// One core's use of the host, from its first spawn or attach until it leaves.
    session: Mutex<Option<Arc<Conn>>>,
}

impl LocalHost {
    /// Children spawned with `tape` keep one in `tapes`; with `None`, no child has a tape.
    pub fn new(tapes: Option<PathBuf>) -> Arc<LocalHost> {
        Arc::new(LocalHost {
            engine: Engine::new(Limits::default()),
            tapes,
            session: Mutex::new(None),
        })
    }

    /// The open session, or a new one when the last core has left.
    fn session(&self) -> Arc<Conn> {
        let mut slot = lock(&self.session);
        if let Some(session) = slot.as_ref()
            && session.shared.state().alive
        {
            return session.clone();
        }
        let (engine, outlet) = (Arc::downgrade(&self.engine), self.engine.open_outlet());
        let session = Conn::here(|core, queued| serve(EndOnDrop(core), engine, outlet, queued));
        *slot = Some(session.clone());
        session
    }

    async fn end_session(&self) {
        let session = lock(&self.session).take();
        if let Some(session) = session {
            session.leave(None).await;
        }
    }
}

impl ProcessHost for LocalHost {
    fn kind(&self) -> HostKind {
        HostKind::Local
    }

    fn spawn(&self, spec: SpawnSpec) -> BoxFuture<'_, io::Result<Child>> {
        Box::pin(async move { self.session().spawn(spec, self.tapes.as_deref()).await })
    }

    fn attach(&self, key: &ChildKey, from_seq: u64) -> BoxFuture<'_, io::Result<Child>> {
        let key = key.clone();
        Box::pin(async move {
            let mut children = self.engine.children().into_iter();
            let info = children.find(|info| info.key == key.0).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("there is no child {key} to attach"),
                )
            })?;
            let session = self.session();
            let mut state = session.shared.state();
            state.unattached.insert(info.key.clone(), info);
            drop(state);
            session.attach(key, from_seq, self.tapes.as_deref())
        })
    }

    /// Every child the engine holds now. There is no moment the host is reached, so each core
    /// asks once, at its start.
    fn children(&self) -> Vec<ChildInfo> {
        self.engine.children()
    }

    fn detach(&self) -> BoxFuture<'_, ()> {
        Box::pin(self.end_session())
    }

    fn leave(&self) -> BoxFuture<'_, ()> {
        Box::pin(self.end_session())
    }

    fn shutdown(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.end_session().await;
            self.engine.shutdown(SHUTDOWN_PER_TREE).await;
        })
    }
}

/// Ends the session however its task stops, a runtime dropped under it included.
struct EndOnDrop(Arc<ConnShared>);

impl Drop for EndOnDrop {
    fn drop(&mut self) {
        self.0.lost();
    }
}

/// The session's task: carries out the core's messages in order and hands it each record. It holds
/// the engine weakly, so the children end with the `LocalHost`; the outlet then yields nothing and
/// the task ends.
async fn serve(
    core: EndOnDrop,
    engine: Weak<Engine>,
    mut outlet: Outlet,
    mut queued: mpsc::UnboundedReceiver<ToHelper>,
) {
    let core = &core.0;
    loop {
        tokio::select! {
            message = queued.recv() => {
                let (Some(message), Some(engine)) = (message, engine.upgrade()) else {
                    return;
                };
                match message {
                    // Awaited before the next record is handed on, so the child's route is there
                    // for its first.
                    ToHelper::Spawn(spawn) => core.dispatch(engine.start(spawn).await),
                    message => {
                        if let Err((child, err)) = engine.carry_out(&mut outlet, message) {
                            tracing::warn!(child, %err, "the in-process host refused a command");
                            core.refused(child, err.code());
                        }
                    }
                }
            }
            record = outlet.recv() => match record {
                Some((child, record)) => core.dispatch(FromHelper::Record { child, record }),
                None => return,
            },
        }
    }
}
