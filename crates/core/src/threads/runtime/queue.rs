//! The part of a chat's task that keeps the owner's messages no agent has taken in yet.

use std::sync::Arc;

use feresa_agents::{AgentDriver, Input};
use feresa_protocol::{ImageRef, Item, ItemBody, ItemId, NoticeKind, ThreadEvent, ThreadStatus};

use super::{ThreadTask, images};
use crate::threads::notices;

/// The owner's message as it is sent again: its text and the images stored with it.
pub(super) type Message = (ItemId, String, Vec<ImageRef>);

pub(super) fn message(item: &Item) -> Option<Message> {
    match &item.body {
        ItemBody::UserMessage { text, images, .. } => {
            Some((item.id.clone(), text.clone(), images.clone()))
        }
        _ => None,
    }
}

impl ThreadTask {
    /// Starts the agent on `messages`, oldest first, which no agent took in.
    pub(super) async fn send_again(
        &mut self,
        driver: &Arc<dyn AgentDriver>,
        messages: Vec<Message>,
    ) {
        let ids: Vec<ItemId> = messages.iter().map(|(id, ..)| id.clone()).collect();
        let waiting = self.inputs(messages).await;
        // The first starts the turn; the rest wait behind it, as when they were sent.
        for (place, id) in ids.iter().enumerate() {
            self.set_waiting(id, place > 0, false).await;
        }
        self.answering = Some(ids);
        if !self.launch(driver, false).await {
            return;
        }
        if waiting.is_empty() {
            self.set_status(ThreadStatus::Idle).await;
            self.set_idle(true);
            return;
        }
        self.busy = true;
        for input in waiting {
            if let Err(err) = self.pass(input) {
                tracing::warn!(thread = %self.id.0, "the agent did not take a message sent again: {}", err.message);
                self.kill_agent().await;
                self.fail(notices::not_taken(self.kind), false).await;
                break;
            }
        }
    }

    /// Gives a resumed agent, once, the messages queued behind the turn it carries on. Each stays
    /// queued until the agent takes it in, so should this one end first, the next gets it.
    pub(super) async fn send_behind(&mut self) {
        if self.asleep || !std::mem::take(&mut self.resend) {
            return;
        }
        let behind = self.queued();
        for id in &behind {
            self.set_waiting(id, true, false).await;
        }
        let messages = self.messages(&behind);
        for input in self.inputs(messages).await {
            if let Err(err) = self.pass(input) {
                tracing::warn!(thread = %self.id.0, "the resumed agent did not take a queued message: {}", err.message);
                break;
            }
        }
    }

    fn messages(&self, ids: &[ItemId]) -> Vec<Message> {
        let items = self.state.items.iter();
        items
            .filter(|item| ids.contains(&item.id))
            .filter_map(message)
            .collect()
    }

    async fn inputs(&mut self, messages: Vec<Message>) -> Vec<Input> {
        let mut inputs = Vec::new();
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
                item_id,
                text,
                images,
                uuid: uuid::Uuid::now_v7().to_string(),
            });
        }
        inputs
    }

    /// The messages no agent took in, oldest first. A turn that started is no answer: the Claude
    /// driver starts one the moment it is given a message, before Claude Code has read it.
    pub(super) fn waiting_messages(&self) -> Vec<Message> {
        let queued = self.queued();
        if queued.is_empty() && self.answering.is_none() {
            // A chat stored as failed with none of them marked has only the last to go by.
            let last = self.last_messages().next();
            return last
                .and_then(|(item, _)| message(item))
                .into_iter()
                .collect();
        }
        self.messages(&queued)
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

    /// Marks the messages whose turn has failed as queued again, when nothing answered them, so
    /// Retry sends them with those still behind them.
    pub(super) async fn requeue(&mut self) {
        let sent = self.answering.clone().unwrap_or_else(|| {
            let mut last = self.last_messages();
            let sent = last.find(|(_, queued)| !queued);
            sent.map(|(item, _)| item.id.clone()).into_iter().collect()
        });
        for id in sent {
            self.set_waiting(&id, true, false).await;
        }
    }

    /// Follow-ups sent during a turn have reached the agent once it ends, or `only` one has
    /// when the agent says it took it in.
    pub(super) async fn unqueue(&mut self, only: Option<&ItemId>) {
        let mut waiting = self.queued();
        waiting.retain(|id| only.is_none_or(|only| id == only));
        for id in waiting {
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
