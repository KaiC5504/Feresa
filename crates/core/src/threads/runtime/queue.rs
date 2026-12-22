//! The part of a chat's task that keeps the owner's messages no agent has taken in yet.

use std::sync::Arc;

use feresa_agents::{AgentDriver, Input};
use feresa_protocol::{
    ImageRef, Item, ItemBody, ItemId, NoticeKind, RpcError, ThreadEvent, ThreadStatus,
};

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
    ) -> Result<(), RpcError> {
        let ids: Vec<ItemId> = messages.iter().map(|(id, ..)| id.clone()).collect();
        let mut waiting = Vec::new();
        for (item_id, text, refs) in messages {
            let loaded = images::load(&self.core.config.data_dir, &self.id, &refs).await?;
            if loaded.len() < refs.len() {
                self.notice(NoticeKind::Info, notices::image_missing())
                    .await;
            }
            waiting.push(Input::Send {
                item_id,
                text,
                images: loaded,
                uuid: uuid::Uuid::now_v7().to_string(),
            });
        }
        // The first starts the turn; the rest wait behind it, as when they were sent.
        for (place, id) in ids.iter().enumerate() {
            self.set_waiting(id, place > 0, false).await;
        }
        if !self.launch(driver, false, &ids).await {
            return Ok(());
        }
        if waiting.is_empty() {
            self.set_status(ThreadStatus::Idle).await;
            self.set_idle(true);
            return Ok(());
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
        Ok(())
    }

    /// The messages at the end of the chat, past any notices, that no agent took in, oldest
    /// first. A turn that started is no answer: the Claude driver starts one the moment it is
    /// given a message, before Claude Code has read it.
    pub(super) fn waiting_messages(&self) -> Vec<Message> {
        let mut last: Vec<_> = self.last_messages().collect();
        if last.iter().any(|(_, queued)| *queued) {
            last.retain(|(_, queued)| *queued);
        } else {
            // A chat stored as failed with none of them marked has only the last to go by.
            last.truncate(1);
        }
        last.iter()
            .rev()
            .filter_map(|(item, _)| message(item))
            .collect()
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

    /// Marks the message whose turn has failed as queued again, when nothing answered it, so
    /// Retry sends it with those still behind it.
    pub(super) async fn requeue(&mut self) {
        let sent = self
            .last_messages()
            .find(|(_, queued)| !queued)
            .map(|(item, _)| item.id.clone());
        if let Some(id) = sent {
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
