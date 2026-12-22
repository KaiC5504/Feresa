//! The part of a chat's task that stops it when its session does not run on this device, and
//! says what the chat is doing.

use feresa_agents::Input;
use feresa_agents::driver::Output;
use feresa_protocol::{ItemBody, ItemId, RpcError, RunningKind, ThreadStatus};
use tokio::time::Instant;

use super::queue::{Message, message};
use super::{KILL_WAIT, ThreadTask, is_waiting};
use crate::live::Owner;
use crate::router::{internal, not_found};
use crate::session_work::not_here;
use crate::store::sessions;
use crate::threads::{Doing, lock};

impl ThreadTask {
    /// The session runs on another device: an agent the host still runs for this chat is ended,
    /// and a cut-off turn is left as it is.
    pub(super) async fn stay_asleep(&mut self) {
        self.asleep = true;
        self.core.end_left(&Owner::Chat(self.id.clone())).await;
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
            Ok(Some((place, _))) => Ok(not_here(&place)),
            Ok(None) => Ok(Some(not_found("That session does not exist."))),
            Err(err) => Err(internal(err.context("reading where a session runs"))),
        }
    }

    /// Saves the chat and ends its agent, leaving a turn this cuts off for whichever device runs
    /// the session next. False when the chat could not be saved.
    pub(super) async fn freeze(&mut self) -> bool {
        let asleep = std::mem::replace(&mut self.asleep, true);
        self.end_agent().await;
        let mid_turn = self.busy || self.cut_off;
        self.set_idle(false);
        self.agent_state_ended().await;
        if mid_turn {
            self.lay_aside().await;
        } else if !asleep && !matches!(self.state.status, ThreadStatus::Idle | ThreadStatus::Failed)
        {
            self.set_status(ThreadStatus::Idle).await;
        }
        self.save().await
    }

    /// Kills the agent and takes in all it says until it has exited: what it did up to then is
    /// part of the work that is packed.
    async fn end_agent(&mut self) {
        let Some(agent) = &self.agent else {
            return;
        };
        if agent.input.try_send(Input::Kill).is_err()
            && let Some(link) = &agent.link
        {
            link.control.kill();
        }
        let deadline = Instant::now() + KILL_WAIT;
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
        self.unmarked = false;
        self.answer_context_waiting();
        if exited {
            self.agent = None;
        } else {
            tracing::warn!(thread = %self.id.0, "the agent did not end in time");
            self.let_go();
        }
    }

    /// The lock kept `messages` from the agent: they are sent once the session runs here.
    pub(super) async fn wait_for_session(&mut self, messages: &[ItemId]) {
        self.busy = false;
        self.asleep = true;
        self.hold_back(messages).await;
        self.set_status(ThreadStatus::Idle).await;
        self.save().await;
    }

    async fn hold_back(&mut self, messages: &[ItemId]) {
        for id in messages {
            self.set_waiting(id, true, true).await;
        }
    }

    /// A turn is over, and its agent goes on with the messages behind it, unless a freeze is
    /// ending that agent.
    pub(super) async fn passed_on(&mut self) {
        if self.asleep {
            let behind = self.queued();
            self.hold_back(&behind).await;
        } else {
            self.unqueue(None).await;
        }
    }

    /// Only by the mark: a message queued without one is the owner's to send again.
    fn held_back(&self) -> Vec<Message> {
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
            .filter_map(message)
            .collect()
    }

    pub(super) async fn take_back_held(&mut self) {
        for (id, ..) in self.held_back() {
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
        if let Err(err) = self.send_again(&driver, held).await {
            tracing::warn!(thread = %self.id.0, "a message held back was not sent: {}", err.message);
        }
    }

    /// Leaves the cut-off turn, and the messages behind it, stored as under way.
    pub(super) async fn lay_aside(&mut self) {
        self.busy = false;
        self.cut_off = false;
        self.asleep = true;
        lock(&self.core.threads.registry.locked).insert(self.id.clone());
        self.set_status(ThreadStatus::Running).await;
        self.save().await;
    }

    pub(super) fn doing(&self) -> Doing {
        if self.asleep {
            return Doing::default();
        }
        let meta = &self.state.meta;
        let turn = if self.state.items.iter().any(|item| is_waiting(&item.body)) {
            Some(RunningKind::Question)
        } else if self.busy || self.cut_off || meta.compacting.is_some() {
            Some(RunningKind::Chat)
        } else {
            None
        };
        let background = meta
            .background_tasks
            .iter()
            .filter(|task| task.ended.is_none())
            .cloned()
            .collect();
        Doing { turn, background }
    }
}
