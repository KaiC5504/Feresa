//! How long the agent worked on each of the owner's messages.

use feresa_protocol::{Item, ItemBody, ThreadEvent, TurnOutcome, Worked};

use super::{ThreadTask, now_ms};

fn worked(item: &Item) -> Option<Worked> {
    match &item.body {
        ItemBody::UserMessage { worked, .. } => *worked,
        _ => None,
    }
}

impl ThreadTask {
    /// Counts for the last message that went out. One taken in by a turn that already runs takes
    /// the clock over from the message before it.
    pub(super) async fn clock_on(&mut self) {
        let last = self.state.items.iter().rfind(|item| {
            let sent = matches!(item.body, ItemBody::UserMessage { queued: false, .. });
            sent && item.parent_id.is_none()
        });
        let Some(last) = last.cloned() else { return };
        let now = now_ms();
        let before = worked(&last).unwrap_or(Worked {
            ms: 0,
            since_ms: None,
            outcome: None,
        });
        if before.since_ms.is_some() {
            return;
        }
        self.clock_off(now, None).await;
        let since_ms = Some(now);
        self.set_worked(last, Worked { since_ms, ..before }).await;
    }

    pub(super) async fn clock_off(&mut self, now: i64, outcome: Option<TurnOutcome>) {
        let counting = |item: &&Item| worked(item).is_some_and(|worked| worked.since_ms.is_some());
        let Some(item) = self.state.items.iter().rfind(counting).cloned() else {
            return;
        };
        let Some(before) = worked(&item) else { return };
        let since = before.since_ms.unwrap_or(now);
        let stopped = Worked {
            ms: before.ms + u64::try_from(now - since).unwrap_or(0),
            since_ms: None,
            outcome: outcome.or(before.outcome),
        };
        self.set_worked(item, stopped).await;
    }

    /// The turn was cut off with the program that watched it, so it is counted up to the last
    /// thing it left in the chat.
    pub(super) async fn clock_cut_off(&mut self) {
        let last = self.state.items.iter().map(|item| item.at_ms).max();
        self.clock_off(last.unwrap_or(0), Some(TurnOutcome::Failed))
            .await;
    }

    async fn set_worked(&mut self, mut item: Item, now: Worked) {
        if let ItemBody::UserMessage { worked, .. } = &mut item.body {
            *worked = Some(now);
            self.emit(ThreadEvent::Upsert { item }).await;
        }
    }
}
