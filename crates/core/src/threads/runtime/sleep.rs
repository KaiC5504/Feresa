//! The part of a chat's task that stops it when its session does not run on this device, and
//! says what the chat is doing.

use feresa_agents::host::{ChildKey, tape_path};
use feresa_protocol::{RpcError, RunningKind, ThreadStatus};

use super::{ThreadTask, is_waiting};
use crate::router::{internal, not_found};
use crate::session_work::not_here;
use crate::store::sessions;
use crate::threads::{Doing, lock};

impl ThreadTask {
    /// The session runs on another device: an agent the host still runs for this chat is ended,
    /// and a cut-off turn is left as it is.
    pub(super) async fn stay_asleep(&mut self) {
        self.asleep = true;
        let live = lock(&self.core.live)
            .as_mut()
            .and_then(|live| live.chats.remove(&self.id));
        if let Some((info, _)) = live {
            let tape = tape_path(&self.core.config.tapes_dir(), &ChildKey(info.key.clone()));
            self.end_child(info, tape).await;
        }
    }

    /// Why the chat cannot work on this device now; `None` when it can.
    pub(super) async fn not_here(&self) -> Option<RpcError> {
        let id = self.session_id.clone();
        match self
            .core
            .store
            .call(move |db| sessions::place(db, &id))
            .await
        {
            Ok(Some((place, _))) => not_here(&place),
            Ok(None) => Some(not_found("That session does not exist.")),
            Err(err) => Some(internal(err.context("reading where a session runs"))),
        }
    }

    /// Saves the chat and ends its agent, leaving a turn this cuts off for whichever device runs
    /// the session next. False when the chat could not be saved.
    pub(super) async fn freeze(&mut self) -> bool {
        self.settle().await;
        // What the agent has said already may end the turn, or take in a message behind it.
        let said = self.agent.as_ref().map_or(0, |agent| agent.output.len());
        for _ in 0..said {
            let Some(agent) = &mut self.agent else { break };
            let output = agent.output.recv().await;
            self.output(output).await;
        }
        self.settle().await;
        let mid_turn = self.busy || self.cut_off;
        self.kill_agent().await;
        self.set_idle(false);
        self.agent_state_ended().await;
        if mid_turn {
            self.lay_aside().await;
        } else if !self.asleep
            && !matches!(self.state.status, ThreadStatus::Idle | ThreadStatus::Failed)
        {
            self.set_status(ThreadStatus::Idle).await;
        }
        self.asleep = true;
        self.save().await
    }

    /// Leaves the cut-off turn, and the messages behind it, stored as under way.
    pub(super) async fn lay_aside(&mut self) {
        self.busy = false;
        self.cut_off = false;
        self.asleep = true;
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
