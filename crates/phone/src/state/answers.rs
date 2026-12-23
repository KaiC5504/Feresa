//! The owner's answers, kept until the PC confirms them.

use feresa_phone_protocol::{Answer, Answered, AskState, Group, LogLevel, Mark};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::{Due, KEPT_FOR_MS, Kept, State, tell};
use crate::saved::SavedAnswer;
use crate::{PhoneError, UnsentAnswer, home};

impl State {
    /// Keeps the answer until the PC confirms it. The same answer to the same item again waits
    /// for the first; another one takes its place.
    pub fn keep_answer(
        &mut self,
        thread_id: String,
        item_id: String,
        answer: Answer,
        now_ms: i64,
    ) -> oneshot::Receiver<Result<Answered, PhoneError>> {
        let (tx, rx) = oneshot::channel();
        let of_item = item_id.clone();
        let same_item = |kept: &Kept| kept.saved.item_id == item_id;
        match self.outbox.iter().position(same_item) {
            Some(at) if self.outbox[at].saved.answer == answer => {
                self.outbox[at].waiters.push(tx);
                if let Due::After(_) = self.outbox[at].due {
                    self.outbox[at].due = Due::Now;
                }
            }
            place => {
                if let Some(at) = place {
                    let replaced = Err(PhoneError::Failed {
                        message: "You gave another answer after this one.".into(),
                    });
                    tell(self.outbox.remove(at).waiters, &replaced);
                }
                self.outbox.push(Kept {
                    saved: SavedAnswer {
                        answer_id: Uuid::now_v7().to_string(),
                        thread_id,
                        item_id,
                        answer,
                        at_ms: now_ms,
                    },
                    due: Due::Now,
                    sent: false,
                    waiters: vec![tx],
                });
                self.unsaved.outbox = true;
                self.unsaved.urgent = true;
                self.note(LogLevel::Info, "answer", &format!("kept for {of_item}"));
            }
        }
        self.drop_settled_answers();
        self.send_due();
        rx
    }

    pub fn unsent(&self) -> Vec<UnsentAnswer> {
        self.outbox
            .iter()
            .map(|kept| UnsentAnswer {
                thread_id: kept.saved.thread_id.clone(),
                item_id: kept.saved.item_id.clone(),
                answer: kept.saved.answer.clone(),
            })
            .collect()
    }

    pub(super) fn settle(&mut self, answer_id: &str, result: Result<Answered, PhoneError>) {
        let of_it = |kept: &Kept| kept.saved.answer_id == answer_id;
        let Some(at) = self.outbox.iter().position(of_it) else {
            return;
        };
        let kept = self.outbox.remove(at);
        self.unsaved.outbox = true;
        self.unsaved.urgent = true;
        let item = &kept.saved.item_id;
        match &result {
            Ok(Answered { state, yours }) => {
                let text = format!("settled {item}: {state:?}, ours: {yours}");
                self.note(LogLevel::Info, "answer", &text);
            }
            Err(error) => {
                let text = format!("refused {item}: {}", error.name());
                self.note(LogLevel::Warn, "answer", &text);
            }
        }
        if let Ok(answered) = &result {
            self.set_ask_state(&kept.saved.item_id, answered.state);
        }
        if let Err(error) = &result
            && kept.waiters.iter().all(oneshot::Sender::is_closed)
        {
            let SavedAnswer {
                thread_id, item_id, ..
            } = kept.saved;
            self.news.refused.push((thread_id, item_id, error.clone()));
        }
        tell(kept.waiters, &result);
    }

    pub(super) fn drop_old_answers(&mut self, now_ms: i64) {
        let old =
            |kept: &mut Kept| kept.waiters.is_empty() && now_ms - kept.saved.at_ms >= KEPT_FOR_MS;
        if self.outbox.extract_if(.., old).count() > 0 {
            self.unsaved.outbox = true;
        }
    }

    /// Answers that never went out, to items that somebody else has answered since.
    pub(super) fn drop_settled_answers(&mut self) {
        let settled: Vec<(String, AskState)> = self
            .outbox
            .iter()
            .filter(|kept| !kept.sent)
            .filter_map(|kept| {
                let state = self.ask_state(&kept.saved.item_id)?;
                (state != AskState::Pending).then(|| (kept.saved.answer_id.clone(), state))
            })
            .collect();
        for (answer_id, state) in settled {
            let answered = Answered {
                state,
                yours: false,
            };
            self.settle(&answer_id, Ok(answered));
        }
    }

    pub(super) fn ask_state(&self, item_id: &str) -> Option<AskState> {
        let on_home = self
            .home
            .iter()
            .flat_map(|session| &session.asks)
            .find(|ask| ask.item_id == item_id)
            .map(|ask| ask.state);
        let in_chats = || self.chats.values().find_map(|chat| chat.ask_state(item_id));
        on_home
            .filter(|state| *state != AskState::Pending)
            .or_else(in_chats)
            .or(on_home)
    }

    /// The PC's own event says the same a moment later, but a card is drawn from this before.
    pub(super) fn set_ask_state(&mut self, item_id: &str, state: AskState) {
        if state == AskState::Pending {
            return;
        }
        for session in &mut self.home {
            let Some(ask) = session.asks.iter_mut().find(|ask| ask.item_id == item_id) else {
                continue;
            };
            ask.state = state;
            if state != AskState::Expired && session.waiting().next().is_none() {
                session.group = Group::Working;
                session.mark = Mark::Running;
            }
            self.news.home = true;
            self.unsaved.home = true;
        }
        home::sort(&mut self.home);
        for (thread_id, chat) in &mut self.chats {
            if chat.set_ask_state(item_id, state) {
                self.news.chat(thread_id);
                self.unsaved.chat(thread_id);
            }
        }
    }
}
