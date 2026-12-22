//! Freezing a session, so nothing of it runs on this device while its work is packed, and what
//! would be stopped by it.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use feresa_agents::ChildLink;
use feresa_agents::driver::Output;
use feresa_protocol::{RunningKind, RunningThing, SessionId, TaskKind, Thread, ThreadId};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use super::{Command, Doing, Leaving, Threads, lock, runtime};
use crate::Core;
use crate::store::{sessions, threads};

/// How long a post or a pull request already on its way gets before a freeze gives up: as long
/// as `gh` itself does.
const WORK_GRACE: Duration = Duration::from_secs(30);
/// How long a session's agents and shells get to end.
const FREEZE_GRACE: Duration = Duration::from_secs(10);
/// A chat that says nothing for this long is busy starting its agent.
const DOING_GRACE: Duration = Duration::from_secs(2);

/// A chat of a frozen session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frozen {
    pub thread_id: ThreadId,
    /// The freeze ended it in the middle of a turn, which is stored as under way: it carries on
    /// when the chat loads where the session runs.
    pub cut_off: bool,
}

/// The session may still be changing; `why` is for the owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StillRunning {
    pub why: String,
}

fn still_running(why: impl Into<String>) -> StillRunning {
    StillRunning { why: why.into() }
}

impl Threads {
    /// Saves the session's chats, ends its agents and shells, and returns once every one has
    /// exited and nothing else is under way in it. The session must be locked already: whatever
    /// saw it unlocked is waited for or ended here, and nothing starts after that.
    pub async fn freeze(
        &self,
        core: &Arc<Core>,
        id: &SessionId,
    ) -> Result<Vec<Frozen>, StillRunning> {
        let (here, _) = chats(core, id).await?;
        if here {
            tracing::error!(session = %id.0, "a session was to be frozen without being locked");
            return Err(still_running("This session still runs here."));
        }
        // First, so nothing has been stopped when this gives up.
        if tokio::time::timeout(WORK_GRACE, core.session_work.finished(id))
            .await
            .is_err()
        {
            return Err(still_running(
                "Something Feresa was doing for this session, such as posting to GitHub, did not finish in time.",
            ));
        }
        let (_, threads) = chats(core, id).await?;
        let deadline = Instant::now() + FREEZE_GRACE;
        let (agents, shells) = tokio::join!(
            self.end_agents(core, &threads, deadline),
            core.terminals.end_session(core, id)
        );
        agents?;
        shells.map_err(|err| still_running(err.message))?;
        if self.registry.stopping.load(Ordering::SeqCst) {
            // A stopping core lets go of its chats, and may leave their agents to the next one.
            return Err(still_running("Feresa is stopping."));
        }
        let (here, threads) = chats(core, id).await?;
        if here {
            return Err(still_running("This session still runs here."));
        }
        Ok(threads
            .into_iter()
            .map(|thread| Frozen {
                cut_off: threads::UNDER_WAY.contains(&thread.status),
                thread_id: thread.id,
            })
            .collect())
    }

    async fn end_agents(
        &self,
        core: &Arc<Core>,
        threads: &[Thread],
        deadline: Instant,
    ) -> Result<(), StillRunning> {
        let asked: Vec<_> = threads
            .iter()
            .filter_map(|thread| {
                // Read before the loaded ones, which a chat joins before it takes its agent
                // back. An agent nobody has taken back yet is ended by loading its chat.
                let live = lock(&core.live)
                    .as_ref()
                    .is_some_and(|live| live.chats.contains_key(&thread.id));
                let (done, frozen) = oneshot::channel();
                let command = Command::Freeze { done };
                let sent = if live {
                    self.send(core, &thread.id, command)
                } else {
                    let loaded = lock(&self.registry.loaded);
                    loaded.get(&thread.id)?.commands.send(command).is_ok()
                };
                sent.then_some((thread, frozen))
            })
            .collect();
        for (thread, frozen) in asked {
            match tokio::time::timeout_at(deadline, frozen).await {
                // A task that ended without answering has let go of its agent, watched below.
                Ok(Ok(true) | Err(_)) => {}
                Ok(Ok(false)) => {
                    return Err(still_running(format!(
                        "The chat \"{}\" could not be saved.",
                        thread.title
                    )));
                }
                Err(_) => {
                    return Err(still_running(format!(
                        "The chat \"{}\" did not close in time.",
                        thread.title
                    )));
                }
            }
        }
        let mut leaving = self.registry.leaving.subscribe();
        for agent in leaving.borrow().values() {
            if let Some(link) = &agent.link
                && threads.iter().any(|thread| thread.id == agent.thread)
            {
                link.control.kill();
            }
        }
        for thread in threads {
            let exited = leaving.wait_for(|all| all.values().all(|a| a.thread != thread.id));
            if tokio::time::timeout_at(deadline, exited).await.is_err() {
                return Err(still_running(format!(
                    "The agent of the chat \"{}\" did not end in time.",
                    thread.title
                )));
            }
        }
        Ok(())
    }

    /// From then on no session is frozen, since its agents may be left to the next core.
    pub(crate) fn refuse_freezes(&self) {
        self.registry.stopping.store(true, Ordering::SeqCst);
    }

    /// What the session's chats are doing: turns, unanswered questions, and work in the
    /// background. The turn of `except`, the chat that asks, is left out.
    pub async fn running(
        &self,
        core: &Arc<Core>,
        id: &SessionId,
        except: Option<&ThreadId>,
    ) -> Vec<RunningThing> {
        let Ok((_, threads)) = chats(core, id).await else {
            return Vec::new();
        };
        let asked: Vec<_> = {
            let loaded = lock(&self.registry.loaded);
            threads
                .iter()
                .filter_map(|thread| {
                    let (reply, doing) = oneshot::channel();
                    let sent = loaded
                        .get(&thread.id)?
                        .commands
                        .send(Command::Doing { reply });
                    sent.is_ok().then_some((thread, doing))
                })
                .collect()
        };
        let deadline = Instant::now() + DOING_GRACE;
        let mut running = Vec::new();
        for (thread, doing) in asked {
            let doing = match tokio::time::timeout_at(deadline, doing).await {
                Ok(doing) => doing.unwrap_or_default(),
                Err(_) => Doing {
                    turn: Some(RunningKind::Chat),
                    background: Vec::new(),
                },
            };
            if let Some(kind) = doing.turn.filter(|_| Some(&thread.id) != except) {
                running.push(RunningThing {
                    kind,
                    name: thread.title.clone(),
                    can_wait: kind != RunningKind::Question,
                    can_stop: true,
                    started_ms: None,
                });
            }
            running.extend(doing.background.into_iter().map(|task| RunningThing {
                kind: match task.kind {
                    TaskKind::Agent | TaskKind::Workflow => RunningKind::BackgroundAgent,
                    TaskKind::Command | TaskKind::Monitor | TaskKind::Other => {
                        RunningKind::BackgroundCommand
                    }
                },
                name: task.name,
                can_wait: true,
                can_stop: true,
                started_ms: Some(task.started_ms),
            }));
        }
        running
    }

    /// Watches an agent its task let go of until it has exited, and tells the host to forget its
    /// child then.
    pub(super) fn leave(
        &self,
        id: &ThreadId,
        mut output: mpsc::Receiver<Output>,
        link: Option<ChildLink>,
    ) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let key = NEXT.fetch_add(1, Ordering::Relaxed);
        let agent = Leaving {
            thread: id.clone(),
            link: link.clone(),
        };
        self.registry.leaving.send_modify(|all| {
            all.insert(key, agent);
        });
        let registry = self.registry.clone();
        tokio::spawn(async move {
            let last = runtime::until_exited(&mut output).await;
            if let (Some(link), Some(seq)) = (link, last) {
                link.control.saved(seq);
            }
            registry.leaving.send_modify(|all| {
                all.remove(&key);
            });
        });
    }
}

/// Whether the session runs here, and its chats.
async fn chats(core: &Core, id: &SessionId) -> Result<(bool, Vec<Thread>), StillRunning> {
    let id = id.clone();
    core.store
        .call(move |db| Ok((sessions::runs_here(db, &id)?, threads::list(db, &id)?)))
        .await
        .map_err(|err| {
            tracing::error!("reading a session's chats failed: {err:#}");
            still_running("Feresa could not read this session's chats.")
        })
}
