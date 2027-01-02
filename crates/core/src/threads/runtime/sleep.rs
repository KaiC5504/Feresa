//! The part of a chat's task that stops it when its session does not run on this device, and
//! says what the chat is doing.

use std::time::Duration;

use feresa_agents::Input;
use feresa_agents::driver::Output;
use feresa_protocol::{
    BackgroundTask, ItemBody, ItemId, RpcError, RunningKind, TaskKind, ThreadEvent, ThreadStatus,
};
use tokio::time::Instant;

use super::{KILL_WAIT, ThreadTask, Work, is_waiting, now_ms};
use crate::live::Owner;
use crate::moves;
use crate::prefs;
use crate::router::{internal, no_such_chat, not_found};
use crate::session_work::not_here;
use crate::store::sessions;
use crate::threads::store as thread_store;
use crate::threads::{Doing, Lifted, lock, notices};

impl ThreadTask {
    /// The session runs on another device: an agent the host still runs for this chat is ended,
    /// and a cut-off turn is left as it is.
    pub(super) async fn stay_asleep(&mut self) {
        self.asleep = true;
        self.core.end_left(&Owner::Chat(self.id.clone())).await;
    }

    /// The session runs here again. The chat went on elsewhere if it moved in between, so it is
    /// read anew; a window that has it open is told, sees a gap, and opens it again.
    pub(super) async fn wake(&mut self) -> Result<(), RpcError> {
        // What could not be saved as the chat was stopped is all there is of it. Anything else
        // must not be written over a copy that arrived from another device.
        if self.storage.unsaved(self.state.seq) {
            self.save().await;
        }
        let loaded = match thread_store::load(&self.core, &self.id).await {
            Ok(Some(loaded)) => loaded,
            Ok(None) => {
                self.over = Some(no_such_chat());
                return Err(no_such_chat());
            }
            Err(err) => return Err(internal(err.context("loading a chat"))),
        };
        let moved = loaded.stored.seq != self.state.seq;
        let mut read = ThreadTask::new(self.core.clone(), loaded);
        read.subscribers = std::mem::take(&mut self.subscribers);
        read.watchers = std::mem::take(&mut self.watchers);
        read.told = std::mem::take(&mut self.told);
        read.editing = self.editing.take();
        *self = read;
        if moved {
            let meta = self.state.meta.clone();
            self.emit(ThreadEvent::Meta { meta }).await;
        }
        Ok(())
    }

    /// The owner says something in the session, so a move that waits for it to come to rest is
    /// off.
    pub(super) async fn stays_for_the_owner(&mut self) {
        if let Err(err) = moves::call_off(&self.core, &self.session_id).await {
            tracing::error!(thread = %self.id.0, "cannot call off a waiting move: {err:#}");
        }
    }

    /// The message as the agent gets it: with what it has to know of a move ahead of it, until a
    /// message with that has been read. A command must stay the first thing Claude Code sees.
    pub(super) async fn with_note(&mut self, id: &ItemId, text: String) -> String {
        if text.starts_with('/') || self.noted.is_some() {
            return text;
        }
        let chat = self.id.clone();
        match self.core.store.call(move |db| prefs::note(db, &chat)).await {
            Ok(Some(note)) => {
                self.noted = Some(id.clone());
                format!("{note}\n\n{text}")
            }
            Ok(None) => text,
            Err(err) => {
                tracing::error!(thread = %self.id.0, "cannot read what the agent is to know: {err:#}");
                text
            }
        }
    }

    pub(super) async fn note_read(&mut self, id: &ItemId) {
        if self.noted.as_ref() != Some(id) {
            return;
        }
        self.noted = None;
        let chat = self.id.clone();
        let forgotten = self
            .core
            .store
            .call(move |db| prefs::forget_note(db, &chat));
        if let Err(err) = forgotten.await {
            tracing::error!(thread = %self.id.0, "cannot forget what the agent knows: {err:#}");
        }
    }

    /// Why the chat cannot work on this device now; `None` when it can, and an error when where
    /// its session runs cannot be read.
    pub(super) async fn not_here(&self) -> Result<Option<RpcError>, RpcError> {
        let id = self.session_id.clone();
        match self
            .core
            .store
            .call(move |db| sessions::place(db, &id))
            .await
        {
            Ok(Some((place, _))) => {
                let going = || self.core.session_work.is_going(&self.session_id);
                Ok(not_here(&place).or_else(going))
            }
            Ok(None) => Ok(Some(not_found("That session does not exist."))),
            Err(err) => Err(internal(err.context("reading where a session runs"))),
        }
    }

    /// Saves the chat and ends its agent, leaving a turn this cuts off, and the messages the agent
    /// had not started on, for whichever device runs the session next. False when the chat could
    /// not be saved.
    pub(super) async fn freeze(&mut self) -> bool {
        let asleep = std::mem::replace(&mut self.asleep, true);
        self.taking.shutdown().await;
        // The way back stays on this device.
        self.keep_rewound().await;
        let had_agent = self.agent.is_some();
        self.end_agent(KILL_WAIT).await;
        self.set_idle(false);
        self.agent_state_ended().await;
        let resumable = self.mid_turn() && self.agent_session_id.is_some();
        self.take_back().await;
        if resumable {
            self.lay_aside().await;
        } else if self.state.status == ThreadStatus::Failed {
            self.work = Work::None;
        } else if had_agent {
            self.wait_for_session().await;
        } else if !asleep {
            self.set_status(ThreadStatus::Idle).await;
        }
        self.save().await
    }

    /// Kills the agent and takes in all it says until it has exited: what it did up to then is
    /// part of the work that is packed.
    pub(super) async fn end_agent(&mut self, wait: Duration) {
        let Some(agent) = &self.agent else {
            return;
        };
        if agent.input.try_send(Input::Kill).is_err()
            && let Some(link) = &self.link
        {
            link.control.kill();
        }
        let deadline = Instant::now() + wait;
        let mut exited = false;
        while let Some(agent) = &mut self.agent {
            match tokio::time::timeout_at(deadline, agent.output.recv()).await {
                Ok(None | Some(Output::Exited(_))) => {
                    exited = true;
                    break;
                }
                Ok(output) => self.output(output).await,
                Err(_) => break,
            }
        }
        self.answer_context_waiting();
        if exited {
            self.agent = None;
        } else {
            tracing::warn!(thread = %self.id.0, "the agent did not end in time");
            self.let_go();
        }
    }

    /// The lock keeps the queued messages from an agent: they are sent once the session runs here.
    pub(super) async fn wait_for_session(&mut self) {
        self.work = Work::None;
        self.cut_off = false;
        self.clogged = None;
        self.asleep = true;
        self.turn_closed().await;
        for id in self.queued() {
            self.set_waiting(&id, true, true).await;
        }
        self.set_status(ThreadStatus::Idle).await;
        self.save().await;
    }

    /// Only by the mark: a message queued without one is the owner's to send again.
    fn held_back(&self) -> Vec<ItemId> {
        self.state
            .items
            .iter()
            .filter(|item| {
                matches!(
                    item.body,
                    ItemBody::UserMessage {
                        held_back: true,
                        ..
                    }
                )
            })
            .map(|item| item.id.clone())
            .collect()
    }

    pub(super) async fn take_back_held(&mut self) {
        for id in self.held_back() {
            self.unqueue(Some(&id)).await;
        }
    }

    pub(super) async fn send_held_back(&mut self) {
        let held = self.held_back();
        if held.is_empty() || self.state.status != ThreadStatus::Idle {
            return;
        }
        let Ok(driver) = self.driver().await else {
            return;
        };
        self.resumes = 0;
        self.send_again(&driver, held).await;
    }

    /// Leaves the cut-off turn, and the messages behind it, stored as under way.
    pub(super) async fn lay_aside(&mut self) {
        self.work = Work::None;
        self.cut_off = false;
        self.clogged = None;
        self.asleep = true;
        self.clock_off(now_ms(), None).await;
        lock(&self.core.threads.lifted).insert(self.id.clone(), Lifted::Unlocked);
        self.set_status(ThreadStatus::Running).await;
        self.save().await;
    }

    pub(super) fn doing(&self) -> Doing {
        let unsent = !self.queued().is_empty();
        if self.asleep {
            return Doing {
                unsent,
                ..Doing::default()
            };
        }
        let meta = &self.state.meta;
        let turn = if self.state.items.iter().any(|item| is_waiting(&item.body)) {
            Some(RunningKind::Question)
        } else if self.busy()
            || !self.unread.is_empty()
            || self.clogged.is_some()
            || meta.compacting.is_some()
        {
            Some(RunningKind::Chat)
        } else {
            None
        };
        // They end with the agent like the rest.
        let wake_ups = meta.wake_ups.iter().map(|it| BackgroundTask {
            id: it.id.clone(),
            kind: TaskKind::Other,
            name: notices::wake_up(it),
            detail: None,
            by_subagent: false,
            for_good: false,
            item_id: None,
            started_ms: now_ms(),
            ended: None,
        });
        Doing {
            turn,
            background: self.tasks_running().cloned().chain(wake_ups).collect(),
            unsent,
        }
    }
}
