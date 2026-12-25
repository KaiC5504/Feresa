//! `LocalHost`: the helper's engine run in this process, for a core with no helper and as the
//! stand-in helper in tests. Its children live as long as it does, whichever core uses it. A
//! core reaches it through a session, the way it reaches the helper through a connection: one
//! task carries out the session's commands in order and hands each record to its child.

use std::collections::HashMap;
use std::io;
use std::mem;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use feresa_helper::engine::{Engine, EngineError, Limits, Outlet};
use feresa_helper_protocol::{ChildInfo, Spawn, TapeWriter, ToHelper};
use tokio::sync::{mpsc, oneshot};

use super::delivery::{Delivery, Event};
use super::{
    BoxFuture, Child, ChildKey, ChildShared, HostKind, Outbox, ProcessHost, Record, RecordBody,
    SpawnSpec, adopt, new_tape, remove_tape, spawn_message, started,
};

const SHUTDOWN_PER_TREE: Duration = Duration::from_secs(5);

pub struct LocalHost {
    engine: Arc<Engine>,
    tapes: Option<PathBuf>,
    session: Mutex<Option<Arc<Session>>>,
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
    fn session(&self) -> Arc<Session> {
        let mut slot = lock(&self.session);
        if let Some(session) = slot.as_ref()
            && session.is_open()
        {
            return session.clone();
        }
        let session = Session::start(&self.engine);
        *slot = Some(session.clone());
        session
    }

    async fn end_session(&self) {
        let session = lock(&self.session).take();
        if let Some(session) = session {
            session.close().await;
        }
    }
}

impl ProcessHost for LocalHost {
    fn kind(&self) -> HostKind {
        HostKind::Local
    }

    fn spawn(&self, spec: SpawnSpec) -> BoxFuture<'_, io::Result<Child>> {
        Box::pin(async move {
            let spawn = spawn_message(&spec)?;
            let tape = match &self.tapes {
                Some(tapes) if spec.tape => Some(new_tape(tapes, &spec)?),
                _ => None,
            };
            let tape_file = tape.as_ref().map(|(_, path)| path.clone());
            let (answer, answered) = oneshot::channel();
            let command = Command::Spawn {
                spawn,
                key: spec.key,
                tape,
                answer,
            };
            let made = if self.session().outbox.push(command) {
                answered.await.unwrap_or_else(|_| Err(ended()))
            } else {
                Err(ended())
            };
            if made.is_err()
                && let Some(path) = &tape_file
            {
                remove_tape(path);
            }
            made
        })
    }

    fn attach(&self, key: &ChildKey, from_seq: u64) -> BoxFuture<'_, io::Result<Child>> {
        let key = key.clone();
        Box::pin(async move {
            let info = self
                .engine
                .children()
                .into_iter()
                .find(|info| info.key == key.0)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("there is no child {key} to attach"),
                    )
                })?;
            let session = self.session();
            let mut state = session.state();
            if !state.open {
                return Err(ended());
            }
            if state.routes.contains_key(&info.child) {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("the child {key} is already attached"),
                ));
            }
            let (shared, delivery, made) = adopt(
                &info,
                key,
                from_seq,
                self.tapes.as_deref(),
                session.outbox.clone(),
            );
            state.routes.insert(
                info.child,
                Route {
                    delivery,
                    shared: shared.clone(),
                },
            );
            drop(state);
            shared.send(ToHelper::Replay {
                child: info.child,
                from_seq,
            });
            Ok(made)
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

/// One core's use of the host, from its first spawn or attach until it leaves.
struct Session {
    outbox: Arc<LocalOutbox>,
    state: Mutex<SessionState>,
}

struct SessionState {
    open: bool,
    routes: HashMap<u64, Route>,
}

struct Route {
    delivery: Delivery,
    shared: Arc<ChildShared>,
}

enum Command {
    Message(ToHelper),
    Spawn {
        spawn: Spawn,
        key: ChildKey,
        tape: Option<(TapeWriter, PathBuf)>,
        answer: oneshot::Sender<io::Result<Child>>,
    },
    Close(oneshot::Sender<()>),
}

/// The session task's queue. Taking the sender out closes it.
struct LocalOutbox {
    commands: Mutex<Option<mpsc::UnboundedSender<Command>>>,
}

impl LocalOutbox {
    fn push(&self, command: Command) -> bool {
        lock(&self.commands)
            .as_ref()
            .is_some_and(|commands| commands.send(command).is_ok())
    }
}

impl Outbox for LocalOutbox {
    fn send(&self, message: ToHelper) -> bool {
        self.push(Command::Message(message))
    }
}

impl Session {
    fn start(engine: &Arc<Engine>) -> Arc<Session> {
        let (commands, queued) = mpsc::unbounded_channel();
        let session = Arc::new(Session {
            outbox: Arc::new(LocalOutbox {
                commands: Mutex::new(Some(commands)),
            }),
            state: Mutex::new(SessionState {
                open: true,
                routes: HashMap::new(),
            }),
        });
        let outlet = engine.open_outlet();
        tokio::spawn(run(
            EndOnDrop(session.clone()),
            Arc::downgrade(engine),
            outlet,
            queued,
        ));
        session
    }

    fn state(&self) -> MutexGuard<'_, SessionState> {
        lock(&self.state)
    }

    fn is_open(&self) -> bool {
        self.state().open
    }

    /// Returns once every command queued before has been carried out.
    async fn close(&self) {
        let (done, closed) = oneshot::channel();
        if self.outbox.push(Command::Close(done)) {
            let _ = closed.await;
        }
        self.end();
    }

    /// The children run on; each one's records just end.
    fn end(&self) {
        let routes = {
            let mut state = self.state();
            state.open = false;
            mem::take(&mut state.routes)
        };
        lock(&self.outbox.commands).take();
        for route in routes.into_values() {
            route.delivery.push(Event::Left);
        }
    }

    fn apply(&self, engine: &Engine, outlet: &mut Outlet, message: ToHelper) {
        let (child, result) = match message {
            ToHelper::Write {
                child,
                after,
                tag,
                last,
                bytes,
            } => (child, engine.write(child, after, tag, last, bytes)),
            ToHelper::CloseStdin { child } => (child, engine.close_stdin(child)),
            ToHelper::Resize { child, cols, rows } => (child, engine.resize(child, cols, rows)),
            ToHelper::Kill { child } => (child, engine.kill(child)),
            ToHelper::Replay { child, from_seq } => (child, outlet.replay(child, from_seq)),
            // A child already forgotten needs no flow control and has nothing left to save.
            ToHelper::Consumed { child, seq } => {
                let _ = engine.consumed(child, seq);
                return;
            }
            ToHelper::Saved { child, seq } => {
                let _ = engine.saved(child, seq);
                return;
            }
            ToHelper::Hello(_)
            | ToHelper::Spawn(_)
            | ToHelper::Detach
            | ToHelper::Shutdown
            | ToHelper::HandOver
            | ToHelper::TakeMainName => return,
        };
        if let Err(err) = result {
            tracing::warn!(child, %err, "the in-process host refused a command");
            let shared = self
                .state()
                .routes
                .get(&child)
                .map(|route| route.shared.clone());
            if let Some(shared) = shared {
                let mut state = shared.state();
                match err {
                    EngineError::StdinQueueFull => state.queue_full = true,
                    EngineError::StdinClosed | EngineError::NoSuchChild => state.gone = true,
                }
            }
        }
    }

    fn dispatch(&self, child: u64, record: Record) {
        let last = matches!(record.body, RecordBody::Exit { .. });
        let mut state = self.state();
        match state.routes.get(&child) {
            Some(route) => route.delivery.push(Event::Record(record)),
            None => tracing::debug!(child, "a record for a child nobody holds"),
        }
        if last {
            state.routes.remove(&child);
        }
    }

    /// Awaited before the next record is handed on, so the child's route is there for its first.
    async fn spawn(
        &self,
        engine: Arc<Engine>,
        spawn: Spawn,
        key: ChildKey,
        tape: Option<(TapeWriter, PathBuf)>,
        answer: oneshot::Sender<io::Result<Child>>,
    ) {
        let started_child = match tokio::task::spawn_blocking(move || engine.spawn(spawn)).await {
            Ok(Ok(started)) => Ok(started),
            Ok(Err(err)) => Err(io::Error::new(
                if err.not_found {
                    io::ErrorKind::NotFound
                } else {
                    io::ErrorKind::Other
                },
                err.message,
            )),
            Err(err) => Err(io::Error::other(format!("the start failed: {err}"))),
        };
        let (child, pid) = match started_child {
            Ok(started) => started,
            Err(err) => {
                // The caller removes the tape.
                drop(tape);
                let _ = answer.send(Err(err));
                return;
            }
        };
        let (shared, delivery, made) = started(child, pid, key, tape, self.outbox.clone());
        self.state().routes.insert(
            child,
            Route {
                delivery,
                shared: shared.clone(),
            },
        );
        // Whoever asked for it is gone, so nobody else would ever end it.
        if answer.send(Ok(made)).is_err() {
            shared.control().kill();
        }
    }
}

/// Ends the session however its task stops, a runtime dropped under it included.
struct EndOnDrop(Arc<Session>);

impl Drop for EndOnDrop {
    fn drop(&mut self) {
        self.0.end();
    }
}

/// The session's task. It holds the engine weakly, so the children end with the `LocalHost`;
/// the outlet then yields nothing and the task ends.
async fn run(
    session: EndOnDrop,
    engine: Weak<Engine>,
    mut outlet: Outlet,
    mut queued: mpsc::UnboundedReceiver<Command>,
) {
    let host = &session.0;
    let closed = loop {
        tokio::select! {
            command = queued.recv() => match command {
                Some(Command::Message(message)) => {
                    let Some(engine) = engine.upgrade() else { break None };
                    host.apply(&engine, &mut outlet, message);
                }
                Some(Command::Spawn { spawn, key, tape, answer }) => {
                    let Some(engine) = engine.upgrade() else { break None };
                    host.spawn(engine, spawn, key, tape, answer).await;
                }
                Some(Command::Close(done)) => break Some(done),
                None => break None,
            },
            record = outlet.recv() => match record {
                Some((child, record)) => host.dispatch(child, record),
                None => break None,
            },
        }
    };
    drop(outlet);
    host.end();
    if let Some(done) = closed {
        let _ = done.send(());
    }
}

fn ended() -> io::Error {
    io::Error::new(
        io::ErrorKind::NotConnected,
        "the core has left its in-process host",
    )
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
