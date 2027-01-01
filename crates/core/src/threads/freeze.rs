//! Freezing a session, so nothing of it runs on this device while its work is packed, and what
//! would be stopped by it.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use feresa_agents::ChildLink;
use feresa_protocol::{
    ItemBody, NoticeKind, RunningKind, RunningThing, SessionId, TaskKind, Thread, ThreadId,
};
use tokio::sync::oneshot;
use tokio::time::Instant;

use super::agents::Listed;
use super::{Command, Doing, Lifted, Threads, lock};
use crate::Core;
use crate::github::CREATE_PR_MAX;
use crate::live::Owner;
use crate::store::{items, sessions, threads};

/// How long work already on its way gets before a freeze gives up: as long as the longest of it,
/// a pull request, can take.
const WORK_GRACE: Duration = CREATE_PR_MAX;
/// How long a session's agents and shells get to end, and a lost host to be reached again.
const FREEZE_GRACE: Duration = Duration::from_secs(20);
/// A chat that says nothing for this long is busy starting its agent.
const DOING_GRACE: Duration = Duration::from_secs(2);

/// A chat of a frozen session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frozen {
    pub thread_id: ThreadId,
    /// It was ended in the middle of a turn that carries on when the chat loads where the session
    /// runs. A turn whose conversation had not begun cannot, and is not counted.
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
            core.terminals.end_session(core, id, deadline)
        );
        if self.stopping.load(Ordering::SeqCst) {
            // A stopping core lets go of its chats, and may leave their agents to the next one.
            return Err(still_running("Feresa is stopping."));
        }
        let (here, threads) = chats(core, id).await?;
        if here {
            return Err(still_running("This session still runs here."));
        }
        agents?;
        shells.map_err(|err| still_running(err.message))?;
        // Last, since a host lost any time before this has made up the exits seen above.
        let reached = tokio::time::timeout_at(deadline, core.host.lost_children_ended()).await;
        if let Ok(Err(err)) = &reached {
            tracing::warn!("the host cannot be reached to see its children end: {err}");
        }
        if !matches!(reached, Ok(Ok(()))) {
            return Err(still_running(
                "Feresa lost touch with the programs of this session and cannot tell whether they have ended.",
            ));
        }
        Ok(threads
            .into_iter()
            .map(|thread| Frozen {
                cut_off: threads::UNDER_WAY.contains(&thread.status)
                    && thread.agent_session_id.is_some(),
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
                let (done, frozen) = oneshot::channel();
                let sent = self.ask_if_working(core, &thread.id, Command::Freeze { done });
                sent.then_some((thread, frozen))
            })
            .collect();
        for (thread, frozen) in asked {
            let went = match tokio::time::timeout_at(deadline, frozen).await {
                Ok(Ok(true)) => continue,
                // It did not load, or broke: what its agent did last may not be saved.
                Ok(Err(_)) => "could not be opened",
                Ok(Ok(false)) => "could not be saved",
                Err(_) => "did not close in time",
            };
            let title = &thread.title;
            return Err(still_running(format!("The chat \"{title}\" {went}.")));
        }
        for thread in threads {
            let ended = async {
                self.agents.end(&thread.id).await;
                core.end_left(&Owner::Chat(thread.id.clone())).await
            };
            if !tokio::time::timeout_at(deadline, ended)
                .await
                .unwrap_or(false)
            {
                return Err(still_running(format!(
                    "The agent of the chat \"{}\" did not end in time.",
                    thread.title
                )));
            }
        }
        Ok(())
    }

    /// Sends the command to a chat that is loaded, or that an agent left running makes load; the
    /// others have nothing at work.
    fn ask_if_working(&self, core: &Arc<Core>, id: &ThreadId, command: Command) -> bool {
        // Read before the loaded ones, which a chat joins before it takes its agent back.
        let working =
            core.left_running(&Owner::Chat(id.clone())) || lock(&self.loaded).contains_key(id);
        working && self.send(core, id, command).is_none()
    }

    /// From then on no session is frozen, since its agents may be left to the next core.
    pub(crate) fn refuse_freezes(&self) {
        self.stopping.store(true, Ordering::SeqCst);
    }

    /// What the session's chats are doing: turns, unanswered questions, and work in the
    /// background. The turn of `except`, the chat that asks, is left out.
    pub async fn running(
        &self,
        core: &Arc<Core>,
        id: &SessionId,
        except: Option<&ThreadId>,
    ) -> anyhow::Result<Vec<RunningThing>> {
        let (_, threads) = read_chats(core, id).await?;
        let asked: Vec<_> = threads
            .iter()
            .filter_map(|thread| {
                let (reply, doing) = oneshot::channel();
                let sent = self.ask_if_working(core, &thread.id, Command::Doing { reply });
                sent.then_some((thread, doing))
            })
            .collect();
        let deadline = Instant::now() + DOING_GRACE;
        let mut running = Vec::new();
        for (thread, doing) in asked {
            let answer = tokio::time::timeout_at(deadline, doing).await;
            // An agent its chat does not hold is at work all the same: the chat does not load,
            // or could not end what an earlier core left.
            let unheld = core.left_running(&Owner::Chat(thread.id.clone()))
                || (matches!(answer, Ok(Err(_))) && self.agents.any(&thread.id));
            let mut doing = match answer {
                Ok(doing) => doing.unwrap_or_default(),
                Err(_) => Doing {
                    turn: Some(RunningKind::Chat),
                    ..Doing::default()
                },
            };
            doing.turn = doing.turn.or(unheld.then_some(RunningKind::Chat));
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
        Ok(running)
    }

    /// Whether a chat of the session has a message that waits for its agent.
    pub(crate) async fn has_unsent(&self, core: &Core, id: &SessionId) -> anyhow::Result<bool> {
        let (_, threads) = read_chats(core, id).await?;
        for thread in threads {
            let (reply, doing) = oneshot::channel();
            self.tell(&thread.id, Command::Doing { reply });
            let unsent = match doing.await {
                Ok(doing) => doing.unsent,
                // It is not loaded, so all it has is stored.
                Err(_) => {
                    let stored = move |db: &mut _| items::has_queued(db, &thread.id);
                    core.store.call(stored).await?
                }
            };
            if unsent {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Lists an agent that has started until it has exited.
    pub(super) fn started(&self, id: &ThreadId, link: Option<&ChildLink>) -> Option<Listed> {
        self.agents.list(id, link)
    }

    /// How the chat came to run here, when a lock cut it off while this core ran. Asking forgets
    /// it.
    pub(super) fn lifted(&self, id: &ThreadId) -> Option<Lifted> {
        lock(&self.lifted).remove(id)
    }

    /// These chats are about to move here.
    pub(crate) fn arriving(&self, ids: &[ThreadId]) {
        let arrived = ids.iter().map(|id| (id.clone(), Lifted::Arrived));
        lock(&self.lifted).extend(arrived);
    }

    /// A session that did not run here does now: loads each chat that was cut off or holds
    /// messages, so it carries on without being opened, and each one that a window shows, so it
    /// shows what happened elsewhere.
    pub(crate) async fn wake(&self, core: &Arc<Core>, id: &SessionId) {
        let session = id.clone();
        let read = core
            .store
            .call(move |db| Ok((threads::list(db, &session)?, items::holding(db, &session)?)));
        let (mut all, holding) = match read.await {
            Ok(read) => read,
            Err(err) => {
                return tracing::error!("cannot read the chats of a session to wake: {err:#}");
            }
        };
        let to_wake = {
            let loaded = lock(&self.loaded);
            all.retain(|thread| {
                threads::UNDER_WAY.contains(&thread.status)
                    || holding.contains(&thread.id)
                    || loaded.contains_key(&thread.id)
            });
            all.into_iter().map(|thread| thread.id).collect()
        };
        self.load_all(core, to_wake).await;
    }

    /// Whether the chat is in a turn, or has yet to start on what it was asked.
    pub(crate) async fn in_turn(&self, core: &Arc<Core>, id: &ThreadId) -> bool {
        let (reply, doing) = oneshot::channel();
        if !self.ask_if_working(core, id, Command::Doing { reply }) {
            return false;
        }
        match tokio::time::timeout(DOING_GRACE, doing).await {
            Ok(Ok(doing)) => doing.turn.is_some(),
            // It did not load, so nothing of it runs here.
            Ok(Err(_)) => false,
            Err(_) => true,
        }
    }

    /// Adds a line to the chat; an error is an alert too.
    pub(crate) async fn say(
        &self,
        core: &Arc<Core>,
        id: &ThreadId,
        kind: NoticeKind,
        text: String,
    ) {
        let compacted = None;
        let body = ItemBody::Notice {
            kind,
            text,
            compacted,
        };
        self.show(core, id, body).await;
    }

    /// Adds what the core made itself to the chat.
    pub(crate) async fn show(&self, core: &Arc<Core>, id: &ThreadId, body: ItemBody) {
        let body = Box::new(body);
        let said = self.ask(core, id, |reply| Command::Say { body, reply });
        if let Err(err) = said.await {
            tracing::warn!(thread = %id.0, "a chat could not be told something: {}", err.message);
        }
    }
}

async fn chats(core: &Core, id: &SessionId) -> Result<(bool, Vec<Thread>), StillRunning> {
    read_chats(core, id).await.map_err(|err| {
        tracing::error!("reading a session's chats failed: {err:#}");
        still_running("Feresa could not read this session's chats.")
    })
}

/// Whether the session runs here, and its chats.
async fn read_chats(core: &Core, id: &SessionId) -> anyhow::Result<(bool, Vec<Thread>)> {
    let id = id.clone();
    core.store
        .call(move |db| Ok((sessions::runs_here(db, &id)?, threads::list(db, &id)?)))
        .await
}
