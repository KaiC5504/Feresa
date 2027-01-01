//! The part of a chat's task that keeps the owner's messages no agent has taken in yet.

use std::sync::Arc;
use std::time::Duration;

use feresa_agents::{AgentDriver, Input};
use feresa_protocol::{
    Empty, ImageRef, Item, ItemBody, ItemId, NoticeKind, RpcError, ThreadEvent, ThreadStatus,
};
use tokio::time::Instant;

use super::{Cut, Halted, KILL_WAIT, ThreadTask, Work, images};
use crate::events::ConnId;
use crate::router::{agent_busy, conflict};
use crate::store::now_ms;
use crate::threads::{Change, notices};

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
    /// Starts the agent on the first of these messages; the others go out after it, one a turn.
    /// None goes out while the first is open to change. The first stays queued until the agent runs,
    /// so a core that stops during the start leaves it to the next.
    pub(super) async fn send_again(
        &mut self,
        driver: &Arc<dyn AgentDriver>,
        messages: Vec<ItemId>,
    ) {
        let open = self.waits_for_edit();
        let first = messages.first().filter(|_| !open).cloned();
        let inputs = self.inputs(first.as_slice()).await;
        self.unread = first.iter().cloned().collect();
        self.work = first.clone().map_or(Work::None, Work::Asked);
        if !self.launch(driver, false).await {
            return;
        }
        if first.is_none() {
            self.set_status(ThreadStatus::Idle).await;
            self.set_idle(true);
            return;
        }
        for (place, id) in messages.iter().enumerate() {
            self.set_waiting(id, place > 0, false).await;
        }
        for input in inputs {
            if let Err(err) = self.pass(input) {
                tracing::warn!(thread = %self.id.0, "the agent did not take a message sent again: {}", err.message);
                self.kill_agent().await;
                self.fail(notices::not_taken(self.name()), false).await;
                break;
            }
        }
    }

    /// Gives the agent the next queued message once it has nothing else to do.
    pub(super) async fn pass_waiting(&mut self) {
        self.clogged = None;
        if self.asleep
            || self.agent.is_none()
            || self.busy()
            || !self.unread.is_empty()
            || self.waits_for_edit()
        {
            return;
        }
        let Some(id) = self.ungiven().into_iter().next() else {
            return;
        };
        if let Err(err) = self.give(&id).await {
            self.clog(&err);
            return;
        }
        self.work = Work::Asked(id.clone());
        self.set_idle(false);
        self.set_waiting(&id, false, false).await;
    }

    /// The agent did not take a message, which waits in the queue to be offered again. When the
    /// agent has just closed its input, its exit comes first and the next agent gets the message.
    pub(super) fn clog(&mut self, err: &RpcError) {
        tracing::warn!(thread = %self.id.0, "the agent did not take a message: {}", err.message);
        self.clogged = Some(Instant::now() + CLOGGED_WAIT);
        self.set_idle(false);
    }

    async fn give(&mut self, id: &ItemId) -> Result<(), RpcError> {
        for input in self.inputs(std::slice::from_ref(id)).await {
            self.pass(input)?;
        }
        self.unread.push(id.clone());
        Ok(())
    }

    /// The next message to go out is open to change.
    pub(super) fn waits_for_edit(&self) -> bool {
        self.editing
            .as_ref()
            .is_some_and(|(_, id)| self.ungiven().first() == Some(id))
    }

    pub(super) fn being_edited(&self) -> bool {
        self.editing
            .as_ref()
            .is_some_and(|(_, id)| self.ungiven().contains(id))
    }

    pub(super) async fn change_queue(
        &mut self,
        item_id: ItemId,
        change: Change,
    ) -> Result<Empty, RpcError> {
        if !self.queued().contains(&item_id) {
            // It went out by itself just before.
            if matches!(change, Change::SendNow) && self.went_out(&item_id) {
                return Ok(Empty {});
            }
            return Err(conflict("That message is not waiting any more."));
        }
        if self.unread.contains(&item_id) {
            return match change {
                Change::SendNow => {
                    self.make_way_for(item_id);
                    Ok(Empty {})
                }
                _ => Err(conflict("Claude already has that message.")),
            };
        }
        let send = matches!(change, Change::SendNow);
        let held_up = !self.busy() && self.waits_for_edit();
        let of_this = |(_, id): &mut (ConnId, ItemId)| *id == item_id;
        match change {
            Change::SendNow => {
                if self.carrying_on() {
                    return Err(agent_busy(
                        "Claude is still starting. Try again in a moment.",
                    ));
                }
                if self.state.status == ThreadStatus::Failed {
                    return Err(conflict("This chat has stopped. Retry sends the message."));
                }
                self.editing.take_if(of_this);
                self.put_before(&item_id, self.ungiven().into_iter().next())
                    .await;
                if self.busy() || !self.unread.is_empty() {
                    self.give(&item_id).await?;
                    self.show_given().await;
                    self.make_way_for(item_id);
                    return Ok(Empty {});
                }
            }
            Change::Hold { conn, hold: true } => self.editing = Some((conn, item_id)),
            Change::Hold { conn, hold: false } => {
                self.editing
                    .take_if(|(by, id)| *by == conn && *id == item_id);
            }
            Change::Remove => {
                self.editing.take_if(of_this);
                self.emit(ThreadEvent::Removed { item_id }).await;
            }
            Change::Move(before) => {
                let mut others = self.ungiven();
                others.retain(|id| *id != item_id);
                // The one it was to go in front of may have gone out by now: then it goes first.
                let before = match before {
                    Some(before) if others.contains(&before) => Some(before),
                    Some(_) => others.first().cloned(),
                    None => None,
                };
                self.emit(ThreadEvent::Moved { item_id, before }).await;
            }
            Change::Edit(said) => {
                let (dir, images) = (&self.core.config.data_dir, &said.images);
                let images = images::store(dir, &self.id, images).await?;
                self.editing.take_if(of_this);
                if let Some(mut item) = self.item(&item_id).cloned() {
                    item.body = ItemBody::UserMessage {
                        text: said.text,
                        images,
                        mentions: said.mentions,
                        attachments: said.attachments,
                        queued: true,
                        held_back: false,
                        given: false,
                        worked: None,
                    };
                    self.emit(ThreadEvent::Upsert { item }).await;
                }
            }
        }
        if send || held_up {
            self.go_on().await;
        }
        Ok(Empty {})
    }

    /// The agent has the message, and reads it after its next step without this too.
    fn make_way_for(&self, item_id: ItemId) {
        if let Err(err) = self.pass(Input::SendNow { item_id }) {
            tracing::warn!(thread = %self.id.0, "the agent was not asked to make way: {}", err.message);
        }
    }

    pub(super) async fn no_longer_editing(&mut self, conn: ConnId) {
        let held_up = !self.busy() && self.waits_for_edit();
        if self.editing.take_if(|(by, _)| *by == conn).is_some() && held_up {
            self.go_on().await;
        }
    }

    /// Gets on with the queue an open message held up, with a new agent where the last has gone.
    async fn go_on(&mut self) {
        if self.waits_for_edit() {
            return;
        }
        if self.agent.is_some() {
            self.pass_waiting().await;
        } else if !self.asleep
            && self.state.status == ThreadStatus::Idle
            && let Ok(driver) = self.driver().await
        {
            let waiting = self.ungiven();
            if !waiting.is_empty() {
                self.resumes = 0;
                self.send_again(&driver, waiting).await;
            }
        }
        self.set_idle(true);
    }

    pub(super) async fn put_before(&mut self, id: &ItemId, other: Option<ItemId>) {
        let before = other.filter(|other| other != id);
        if before.is_some() {
            let item_id = id.clone();
            self.emit(ThreadEvent::Moved { item_id, before }).await;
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
            return self.fail(notices::not_answered(self.name()), false).await;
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
        self.keep_before(id);
        self.note_read(id).await;
        // A message the agent took in ahead of others goes above them.
        let queued = self.queued();
        if queued.contains(id) {
            self.put_before(id, queued.into_iter().next()).await;
        }
        self.unqueue(Some(id)).await;
        if self.turn.is_some() {
            self.clock_on().await;
        }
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
    pub(super) async fn turn_over(&mut self) {
        let work = std::mem::replace(&mut self.work, Work::None);
        if self.asleep {
            return;
        }
        if let Work::Asked(id) = work
            && !self.unread.contains(&id)
        {
            return self.fail(notices::not_taken(self.name()), false).await;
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
            .filter(|id| self.item(id).is_some())
            .collect();
        self.show_given().await;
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
            return self.fail(notices::not_taken(self.name()), false).await;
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
            let uuid = uuid::Uuid::now_v7().to_string();
            self.note_given(&item_id, &uuid).await;
            inputs.push(Input::Send {
                text: self.with_note(&item_id, text).await,
                item_id,
                images,
                uuid,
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

    fn went_out(&self, id: &ItemId) -> bool {
        self.item(id).is_some_and(|item| {
            let ItemBody::UserMessage {
                queued, held_back, ..
            } = item.body
            else {
                return false;
            };
            !queued && !held_back
        })
    }

    /// Shows which of the queued messages the agent has.
    pub(super) async fn show_given(&mut self) {
        for id in self.queued() {
            let Some(mut item) = self.item(&id).cloned() else {
                continue;
            };
            let has = self.unread.contains(&id);
            if let ItemBody::UserMessage { given, .. } = &mut item.body
                && *given != has
            {
                *given = has;
                self.emit(ThreadEvent::Upsert { item }).await;
            }
        }
    }

    /// Whether the message waits for an agent to be given it, and whether that is for a session
    /// that does not run here.
    pub(super) async fn set_waiting(&mut self, id: &ItemId, queue: bool, hold: bool) {
        let Some(mut item) = self.item(id).cloned() else {
            return;
        };
        if let ItemBody::UserMessage {
            queued,
            held_back,
            given,
            ..
        } = &mut item.body
            && (*queued, *held_back, *given) != (queue, hold, false)
        {
            if *queued && !queue {
                // It goes out now, whenever it was written.
                item.at_ms = now_ms();
            }
            (*queued, *held_back, *given) = (queue, hold, false);
            self.emit(ThreadEvent::Upsert { item }).await;
        }
    }
}
