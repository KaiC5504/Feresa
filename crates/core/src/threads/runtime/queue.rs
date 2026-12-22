//! The part of a chat's task that keeps the owner's messages no agent has taken in yet.

use std::sync::Arc;
use std::time::Duration;

use feresa_agents::{AgentDriver, Input};
use feresa_protocol::{
    ImageRef, Item, ItemBody, ItemId, NoticeKind, ThreadEvent, ThreadStatus, TurnOutcome,
};
use tokio::time::Instant;

use super::{Cut, Halted, KILL_WAIT, ThreadTask, Work, images};
use crate::threads::notices;

/// How soon an agent that did not take a message is offered it again.
const CLOGGED_WAIT: Duration = Duration::from_millis(250);

/// The owner's message as it is given to an agent: its text and the images stored with it.
type Message = (ItemId, String, Vec<ImageRef>);

fn message(item: &Item) -> Option<Message> {
    match &item.body {
        ItemBody::UserMessage { text, images, .. } => {
            Some((item.id.clone(), text.clone(), images.clone()))
        }
        _ => None,
    }
}

impl ThreadTask {
    /// Starts the agent on queued messages, oldest first. They stay queued until it runs, so a
    /// core that stops during the start leaves them to the next.
    pub(super) async fn send_again(
        &mut self,
        driver: &Arc<dyn AgentDriver>,
        messages: Vec<ItemId>,
    ) {
        let inputs = self.inputs(&messages).await;
        self.work = messages.first().cloned().map_or(Work::None, Work::Asked);
        self.unread = messages.clone();
        if !self.launch(driver, false).await {
            return;
        }
        if messages.is_empty() {
            self.set_status(ThreadStatus::Idle).await;
            self.set_idle(true);
            return;
        }
        // The first starts the turn; the rest wait behind it, as when they were sent.
        for (place, id) in messages.iter().enumerate() {
            self.set_waiting(id, place > 0, false).await;
        }
        for input in inputs {
            if let Err(err) = self.pass(input) {
                tracing::warn!(thread = %self.id.0, "the agent did not take a message sent again: {}", err.message);
                self.kill_agent().await;
                self.fail(notices::not_taken(self.kind), false).await;
                break;
            }
        }
    }

    /// Gives the agent the queued messages it has not been given, oldest first, once it can have
    /// them. Each stays queued until the agent starts on it.
    pub(super) async fn pass_waiting(&mut self) {
        self.clogged = None;
        if self.asleep || self.agent.is_none() || self.carrying_on() {
            return;
        }
        for id in self.ungiven() {
            for input in self.inputs(std::slice::from_ref(&id)).await {
                if let Err(err) = self.pass(input) {
                    tracing::warn!(thread = %self.id.0, "the agent did not take a queued message: {}", err.message);
                    self.clogged = Some(Instant::now() + CLOGGED_WAIT);
                    self.set_idle(false);
                    return;
                }
            }
            self.unread.push(id.clone());
            let starts = self.work == Work::None;
            self.set_waiting(&id, !starts, false).await;
            if starts {
                self.work = Work::Asked(self.unread[0].clone());
                self.set_idle(false);
            }
        }
    }

    /// The agent started to carry a turn on has none: Claude Code starts on it before it lists
    /// its commands. A message of that turn which got no answer waits for the owner, since the
    /// agent before may have done part of it.
    pub(super) async fn nothing_to_carry_on(&mut self) {
        let unanswered = match &self.work {
            Work::CarryOn(unanswered) => unanswered.clone(),
            _ => None,
        };
        if let Some(id) = unanswered {
            if self.asleep {
                // The device that runs the session next finds it so again.
                return;
            }
            self.set_waiting(&id, true, false).await;
            return self.fail(notices::not_answered(self.kind), false).await;
        }
        self.work = Work::None;
        self.pass_waiting().await;
        if !self.busy() && self.unread.is_empty() && self.clogged.is_none() {
            self.set_status(ThreadStatus::Idle).await;
            self.set_idle(true);
        }
    }

    pub(super) async fn taken(&mut self, id: &ItemId) {
        self.unread.retain(|unread| unread != id);
        self.started_on(id);
        self.note_read(id).await;
        self.unqueue(Some(id)).await;
    }

    pub(super) fn started_on(&mut self, id: &ItemId) {
        match &self.work {
            Work::Asked(_) | Work::Turn(None) => self.work = Work::Turn(Some(id.clone())),
            // Another in its place is not what the owner stopped.
            Work::Stopped(Halted::Before(stopped)) => {
                self.work = if stopped == id {
                    Work::Stopped(Halted::Turn)
                } else {
                    Work::Turn(Some(id.clone()))
                };
            }
            _ => {}
        }
    }

    pub(super) fn answered(&mut self, event: &ThreadEvent) {
        if let ThreadEvent::Upsert { item } = event
            && !matches!(item.body, ItemBody::Notice { .. })
            && let Work::Turn(unanswered) = &mut self.work
        {
            *unanswered = None;
        }
    }

    pub(super) async fn dropped(&mut self, id: &ItemId) {
        if !self.unread.contains(id) {
            // Stopped by the owner meanwhile.
            return;
        }
        self.unread.retain(|unread| unread != id);
        self.set_waiting(id, true, false).await;
        if !self.busy() {
            self.pass_waiting().await;
        }
    }

    /// The owner stops what the agent is at. Whichever way the agent ends, no other goes on with it.
    pub(super) async fn stop_work(&mut self) {
        if self.carrying_on() {
            self.unqueue(None).await;
        }
        let asked = match &self.work {
            Work::Asked(id) => Some(id.clone()),
            _ => None,
        };
        self.stopped(asked).await;
    }

    /// The agent has the owner's stop, which was for this message when it had not started on it.
    /// A stop that found the turn over is for nothing the agent was asked since.
    pub(super) async fn stopped(&mut self, message: Option<ItemId>) {
        if let Some(id) = message {
            self.unread.retain(|unread| *unread != id);
            self.unqueue(Some(&id)).await;
            if self.work == Work::Asked(id.clone()) {
                self.work = Work::Stopped(Halted::Before(id));
            }
        } else if matches!(self.work, Work::Turn(_)) {
            self.work = Work::Stopped(Halted::Turn);
        } else if matches!(self.work, Work::CarryOn(_)) {
            self.work = Work::Stopped(Halted::CarryOn);
        }
    }

    /// The turn is over and its agent lives on, with the messages behind it.
    pub(super) async fn turn_over(&mut self, outcome: TurnOutcome) {
        let work = std::mem::replace(&mut self.work, Work::None);
        if self.asleep {
            return;
        }
        // An interrupted turn with others behind it was to get on to one of them, so the agent
        // gets the message it dropped for that again. Dropped otherwise, it could be without end.
        let made_way = outcome == TurnOutcome::Stopped && !self.unread.is_empty();
        if let Work::Asked(id) = work
            && !self.unread.contains(&id)
            && !made_way
        {
            return self.fail(notices::not_taken(self.kind), false).await;
        }
        for id in self.unread.clone() {
            self.set_waiting(&id, false, false).await;
        }
        self.pass_waiting().await;
    }

    /// The agent is gone, or about to be: what it had not started on is the chat's again, and so
    /// is what it had, when it leaves no conversation to resume. True when there was any.
    pub(super) async fn take_back(&mut self) -> bool {
        let mut back = std::mem::take(&mut self.unread);
        let asked = match &self.work {
            Work::Asked(id) => Some(id),
            Work::Turn(Some(id)) if self.agent_session_id.is_none() => Some(id),
            _ => None,
        };
        if let Some(id) = asked
            && !back.contains(id)
        {
            back.insert(0, id.clone());
        }
        for id in &back {
            self.set_waiting(id, true, false).await;
        }
        !back.is_empty()
    }

    /// The agent a previous core left running, going by the chat as it was saved: the messages it
    /// had not started on by then, and what it was at. One of them shows as sent only when its turn
    /// was to come next.
    pub(super) async fn taken_over(&mut self, given: Vec<ItemId>) {
        self.unread = given
            .into_iter()
            .filter(|id| self.state.items.iter().any(|item| item.id == *id))
            .collect();
        let status = self.state.status;
        let first = self.unread.first();
        let sent = first.filter(|id| !self.queued().contains(id)).cloned();
        match (&self.work, status, sent) {
            // What has been said to it since is in the chat alone.
            (Work::Turn(Some(_)), ..) => self.work = Work::Turn(self.unanswered()),
            (Work::Turn(None), _, Some(id))
            | (Work::None, ThreadStatus::Starting | ThreadStatus::Resuming, Some(id)) => {
                self.work = Work::Asked(id);
            }
            (Work::None, ThreadStatus::Resuming, None) => {
                self.work = Work::CarryOn(self.unanswered());
            }
            _ => {}
        }
        if status == ThreadStatus::Starting && self.unread.is_empty() && !self.busy() {
            self.put_back_last(false).await;
        }
    }

    /// When messages the agent has shown no sign of starting on are given up on; `None` while it
    /// has something else to do.
    pub(super) fn unread_due(&mut self) -> Option<Instant> {
        if self.agent.is_none() || self.unread.is_empty() || !self.resting() {
            self.unread_since = None;
            return None;
        }
        let since = *self.unread_since.get_or_insert_with(Instant::now);
        Some(since + self.core.config.policy.unread_timeout)
    }

    /// Ends an agent that never started on what it was given, so the next one gets it; the second
    /// time for the same message, it waits for the owner.
    pub(super) async fn passed_over(&mut self) {
        let first = self.unread.first().cloned();
        tracing::warn!(thread = %self.id.0, "the agent did not start on a message it was given; ending it");
        self.end_agent(KILL_WAIT).await;
        // It can start on the message in its last moments.
        let again = self.passed_over == first && self.unread.first() == first.as_ref();
        self.passed_over = first;
        if again {
            return self.fail(notices::not_taken(self.kind), false).await;
        }
        self.agent_ended(Cut::PassedOver, false).await;
    }

    async fn inputs(&mut self, ids: &[ItemId]) -> Vec<Input> {
        let messages: Vec<Message> = {
            let items = self.state.items.iter();
            items
                .filter(|item| ids.contains(&item.id))
                .filter_map(message)
                .collect()
        };
        let mut inputs = Vec::new();
        // Whatever had the note before is gone, or it would not be given again.
        if self
            .noted
            .as_ref()
            .is_some_and(|id| !self.unread.contains(id))
        {
            self.noted = None;
        }
        for (item_id, text, refs) in messages {
            let images = images::load(&self.core.config.data_dir, &self.id, &refs)
                .await
                .unwrap_or_else(|err| {
                    tracing::warn!(thread = %self.id.0, "reading the images of a message failed: {}", err.message);
                    Vec::new()
                });
            if images.len() < refs.len() {
                self.notice(NoticeKind::Info, notices::image_missing())
                    .await;
            }
            inputs.push(Input::Send {
                text: self.with_note(&item_id, text).await,
                item_id,
                images,
                uuid: uuid::Uuid::now_v7().to_string(),
            });
        }
        inputs
    }

    /// The owner's messages that only notices follow, newest first, and whether each is queued.
    fn last_messages(&self) -> impl Iterator<Item = (&Item, bool)> {
        self.state
            .items
            .iter()
            .rev()
            .take_while(|item| {
                matches!(
                    item.body,
                    ItemBody::UserMessage { .. } | ItemBody::Notice { .. }
                )
            })
            .filter_map(|item| match item.body {
                ItemBody::UserMessage { queued, .. } => Some((item, queued)),
                _ => None,
            })
    }

    /// The message the agent's turn has said nothing to yet, going by the chat.
    pub(super) fn unanswered(&self) -> Option<ItemId> {
        self.last_messages()
            .find(|(item, queued)| !queued && !self.unread.contains(&item.id))
            .map(|(item, _)| item.id.clone())
    }

    /// Queues the last message no agent answered, which was being given to one as the core stopped.
    /// Those `behind` it are passed over.
    pub(super) async fn put_back_last(&mut self, behind: bool) {
        let sent = self
            .last_messages()
            .take(if behind { usize::MAX } else { 1 })
            .find(|(_, queued)| !queued)
            .map(|(item, _)| item.id.clone());
        if let Some(id) = sent {
            self.set_waiting(&id, true, false).await;
        }
    }

    /// Shows every message as waiting no longer, or `only` one.
    pub(super) async fn unqueue(&mut self, only: Option<&ItemId>) {
        let mut waiting = self.queued();
        waiting.retain(|id| only.is_none_or(|only| id == only));
        for id in waiting {
            self.set_waiting(&id, false, false).await;
        }
    }

    /// The queued messages the agent has not been given, which a message of the owner's that starts
    /// over leaves behind.
    pub(super) fn ungiven(&self) -> Vec<ItemId> {
        let mut ids = self.queued();
        ids.retain(|id| !self.unread.contains(id));
        ids
    }

    pub(super) async fn leave_out(&mut self) {
        for id in self.ungiven() {
            self.set_waiting(&id, false, false).await;
        }
    }

    pub(super) fn queued(&self) -> Vec<ItemId> {
        self.state
            .items
            .iter()
            .filter(|item| matches!(item.body, ItemBody::UserMessage { queued: true, .. }))
            .map(|item| item.id.clone())
            .collect()
    }

    /// Whether the message waits for the agent, and whether that is for a session that does not
    /// run here.
    pub(super) async fn set_waiting(&mut self, id: &ItemId, queue: bool, hold: bool) {
        let Some(mut item) = self
            .state
            .items
            .iter()
            .rfind(|item| item.id == *id)
            .cloned()
        else {
            return;
        };
        if let ItemBody::UserMessage {
            queued, held_back, ..
        } = &mut item.body
            && (*queued, *held_back) != (queue, hold)
        {
            (*queued, *held_back) = (queue, hold);
            self.emit(ThreadEvent::Upsert { item }).await;
        }
    }
}
