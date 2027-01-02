//! The commands that wait for the owner, each read by a separate Claude meanwhile.

use feresa_agents::driver::{HookAsk, HookPoint};
use feresa_protocol::{
    Approval, Decision, Empty, HeldCheck, HeldCommand, Item, ItemBody, ItemId, RpcError,
    ThreadEvent,
};
use serde_json::json;
use tokio::task::JoinError;

use super::ThreadTask;
use crate::outside::code::Held;
use crate::outside::held::{self, Waiting};
use crate::router::conflict;
use crate::store::outside as store;

/// How many of the owner's messages tell what the work is about, as the newest can be a mere "yes".
const MOST_ASKED: usize = 4;

impl ThreadTask {
    /// The driver, which knows nothing of the check, sends the card each time as it first was.
    pub(super) fn keep_check(&self, item: &mut Item) {
        let ItemBody::Approval(Approval {
            held: Some(held), ..
        }) = &mut item.body
        else {
            return;
        };
        if let Some(known) = self.item(&item.id).and_then(held_in) {
            held.check.clone_from(&known.check);
        }
    }

    /// Has each card that nobody has read yet read, also one an earlier core left.
    pub(super) async fn check_held(&mut self) {
        let unread = self.state.items.iter().filter(|item| {
            let is_unread = held_in(item).is_some_and(|held| held.check == HeldCheck::Reading);
            is_unread && is_open(item) && !self.checks.contains_key(&item.id)
        });
        let unread: Vec<Item> = unread.cloned().collect();
        for item in unread {
            let Some(waiting) = self.waiting(&item).await else {
                continue;
            };
            let (core, session, id) = (self.core.clone(), self.session_id.clone(), item.id.clone());
            let check = self.checking.spawn(async move {
                let made = held::check(&core, &session, waiting).await;
                (id, made)
            });
            self.checks.insert(item.id, check);
        }
    }

    /// Which of the held calls the card asks about.
    pub(super) fn call_held(&self, card: &Approval) -> Option<usize> {
        if let Some(call) = &card.tool_item_id {
            let is_its = |ask: &HookAsk| ask.call.as_deref() == Some(&*call.0);
            let of_call = |held: &Held| held.asks.iter().any(is_its);
            return self.held_calls.iter().rposition(of_call);
        }
        // The driver begins such a question with why the command was held. An older one with the
        // same words can be of a command whose card is gone.
        let detail = card.detail.as_deref().unwrap_or_default();
        let said = |held: &Held| detail.starts_with(&held.why);
        self.held_calls.iter().rposition(said)
    }

    /// For the next core, which takes the agent over with its cards open.
    pub(super) async fn keep_held(&self) {
        let (id, held) = (self.id.clone(), self.held_calls.clone());
        let kept = self
            .core
            .store
            .call(move |db| store::keep_waiting(db, &id, &held));
        self.logged("keeping the held commands", kept.await);
    }

    pub(super) async fn recall_held(&mut self) {
        let id = self.id.clone();
        let kept = self.core.store.call(move |db| store::waiting(db, &id));
        let kept = self.logged("reading the held commands", kept.await);
        self.held_calls = kept.unwrap_or_default();
    }

    async fn waiting(&self, item: &Item) -> Option<Waiting> {
        let ItemBody::Approval(card) = &item.body else {
            return None;
        };
        let why = card.held.as_ref()?.why.clone();
        let (asks, code) = match self.call_held(card) {
            Some(at) => {
                let known = &self.held_calls[at];
                (known.asks.clone(), known.code.clone())
            }
            None => (vec![self.ask_shown(card, &why)], Vec::new()),
        };

        let session = self.session_id.clone();
        let calls = self
            .core
            .store
            .call(move |db| store::calls_that_gave(db, &session));
        let calls = self.logged("reading which calls gave a stranger's text", calls.await);
        let mut calls = calls.unwrap_or_default();
        let own = self.state.items.iter().rev().filter(|item| {
            let is_strangers =
                matches!(&item.body, ItemBody::ToolStep(step) if held::is_strangers(step));
            is_strangers || calls.contains(&item.id.0)
        });
        let own: Vec<&Item> = own.collect();
        let texts = own.iter().filter_map(|item| held::given(item)).collect();
        calls.retain(|call| !own.iter().any(|item| item.id.0 == *call));

        let asked = self
            .state
            .items
            .iter()
            .rev()
            .filter_map(|item| match &item.body {
                ItemBody::UserMessage { text, queued, .. } if !queued => Some(text.clone()),
                _ => None,
            });
        let mut asked: Vec<String> = asked.take(MOST_ASKED).collect();
        asked.reverse();
        Some(Waiting {
            asks,
            why,
            code,
            asked,
            texts,
            calls,
        })
    }

    /// The command as the card and its step tell it, when nothing more is known of it.
    fn ask_shown(&self, card: &Approval, why: &str) -> HookAsk {
        let step = card.tool_item_id.as_ref().and_then(|id| self.item(id));
        let input = step.and_then(|item| match &item.body {
            ItemBody::ToolStep(step) => Some(step.input.clone()),
            _ => None,
        });
        let detail = card.detail.as_deref().unwrap_or_default();
        let shown = detail.strip_prefix(why).unwrap_or(detail).trim_start();
        HookAsk {
            id: String::new(),
            point: HookPoint::BeforeShell,
            tool: "Bash".into(),
            call: card.tool_item_id.as_ref().map(|id| id.0.clone()),
            input: input
                .filter(|input| input["command"].is_string())
                .unwrap_or_else(|| json!({"command": shown})),
            output: serde_json::Value::Null,
            cwd: self.workdir.clone().into(),
            agent_id: None,
        }
    }

    pub(super) async fn checked(&mut self, done: Result<(ItemId, HeldCheck), JoinError>) {
        match done {
            // Feresa is closing: the next core has it read, so this one must not begin again.
            Ok((_, HeldCheck::Reading)) => {}
            Ok((id, check)) => {
                // One that was settled meanwhile is no longer among them.
                if self.checks.remove(&id).is_some() {
                    self.set_check(&id, check).await;
                }
            }
            Err(err) if err.is_cancelled() => {}
            Err(err) => {
                tracing::error!(thread = %self.id.0, "checking a held command failed: {err}");
                let mut lost = self.checks.iter().filter(|(_, it)| it.id() == err.id());
                if let Some(id) = lost.next().map(|(id, _)| id.clone()) {
                    self.checks.remove(&id);
                    let problem = "Something went wrong in Feresa.".to_owned();
                    self.set_check(&id, HeldCheck::Failed { problem }).await;
                }
            }
        }
    }

    pub(super) async fn check_again(&mut self, id: &ItemId) -> Result<Empty, RpcError> {
        let card = self.item(id).filter(|item| is_open(item));
        match card.and_then(held_in).map(|held| &held.check) {
            Some(HeldCheck::Failed { .. }) => {
                self.set_check(id, HeldCheck::Reading).await;
                self.check_held().await;
                Ok(Empty {})
            }
            Some(HeldCheck::Reading | HeldCheck::Said { .. }) => Ok(Empty {}),
            None => Err(conflict("That is not waiting for an answer any more.")),
        }
    }

    /// The card waits no longer, so nobody needs the check.
    pub(super) fn settled(&mut self, item: &Item) {
        let ItemBody::Approval(card) = &item.body else {
            return;
        };
        if let Some(check) = self.checks.remove(&item.id) {
            check.abort();
        }
        if card.held.is_some()
            && let Some(at) = self.call_held(card)
        {
            self.held_calls.remove(at);
        }
    }

    async fn set_check(&mut self, id: &ItemId, check: HeldCheck) {
        let Some(mut item) = self.item(id).filter(|item| is_open(item)).cloned() else {
            return;
        };
        if let ItemBody::Approval(Approval {
            held: Some(held), ..
        }) = &mut item.body
        {
            held.check = check;
            self.emit(ThreadEvent::Upsert { item }).await;
        }
    }
}

fn held_in(item: &Item) -> Option<&HeldCommand> {
    match &item.body {
        ItemBody::Approval(card) => card.held.as_ref(),
        _ => None,
    }
}

fn is_open(item: &Item) -> bool {
    matches!(&item.body, ItemBody::Approval(card) if card.state == Decision::Pending)
}
