//! Which push each change on Home calls for: the Live card, or an ordinary notification.

use std::collections::BTreeSet;

use feresa_phone_protocol::card::{self, Card};
use feresa_phone_protocol::{Ask, CardToken, HomeSession, PushSetup};
use serde::{Deserialize, Serialize};

use super::push::{Alert, Push, PushError};

/// How long a card started by push has to send its token before a notification takes over.
pub const TOKEN_WAIT_MS: i64 = 10_000;
/// iOS allows a card only so many changes, so what an agent is doing does not get them all.
const LINE_PAUSE_MS: i64 = 30_000;
/// iOS ends a card after 8 hours.
const CARD_LIFE_MS: i64 = (7 * 60 + 45) * 60_000;

/// What one phone has been told and shows, kept over a restart so nothing alerts twice.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Plan {
    /// Items that need no alert any more: the owner had one, or had notifications off.
    told: BTreeSet<String>,
    card: Option<Shown>,
    /// The phone goes on naming a card for a while after it was ended.
    ended: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Shown {
    id: String,
    started_ms: i64,
    /// Without it the card cannot be changed, and may not be on screen at all.
    token: Option<String>,
    /// Items only its start has told of, while no token shows that it arrived.
    unproven: Vec<String>,
    /// What it says; `None` when that is not known.
    content: Option<Card>,
    sent_ms: i64,
}

#[derive(Default)]
pub struct Next {
    /// To be sent in this order.
    pub send: Vec<Outgoing>,
    /// When to ask again although nothing changed.
    pub wake_ms: Option<i64>,
}

pub struct Outgoing {
    /// Which of the phone's tokens to send it to.
    pub token: String,
    pub message: Message,
    /// The items it alerts to.
    tells: Vec<String>,
}

pub enum Message {
    Start {
        card_id: String,
        card: Card,
        alert: Alert,
    },
    Update {
        card: Card,
        alert: Option<Alert>,
    },
    End {
        card_id: String,
    },
    Note {
        ask: Ask,
        alert: Alert,
    },
}

impl Outgoing {
    /// `key` is the phone's own, which scrambles the text.
    pub fn push(&self, key: &[u8; 32], now_ms: i64) -> Push {
        match &self.message {
            Message::Start {
                card_id,
                card,
                alert,
            } => Push::start(card_id, card, *alert, key, now_ms),
            Message::Update { card, alert } => Push::update(card, *alert, key, now_ms),
            Message::End { .. } => Push::end(key, now_ms),
            Message::Note { ask, alert } => Push::note(ask, *alert, key),
        }
    }
}

impl Plan {
    /// What to send now that Home or the phone's setup is this, or that `wake_ms` has come.
    pub fn next(&mut self, home: &[HomeSession], phone: &PushSetup, now_ms: i64) -> Next {
        let mut next = Next::default();
        let mut waiting: Vec<&Ask> = home.iter().flat_map(HomeSession::waiting).collect();
        waiting.sort_by_key(|ask| ask.at_ms);
        let listed: BTreeSet<&str> = home
            .iter()
            .flat_map(|session| &session.asks)
            .map(|ask| ask.item_id.as_str())
            .collect();
        self.told.retain(|item| listed.contains(item.as_str()));

        self.meet(phone.card.as_ref(), now_ms, &mut next.send);
        let cards_on = phone.show_card && phone.cards_allowed;
        let content = card::content(home).filter(|_| cards_on);
        if content.is_none()
            && let Some(card) = self.card.take()
        {
            self.give_up(card, &mut next.send);
        }
        self.stop_waiting_for_token(&waiting, phone, now_ms);

        let alert = match phone.sound {
            true => Alert::BannerAndSound,
            false => Alert::Banner,
        };
        let mut fresh = waiting;
        fresh.retain(|ask| !self.told.contains(&ask.item_id));
        if !phone.notify {
            self.told.extend(items(&fresh));
            fresh.clear();
        }
        if !fresh.is_empty() {
            self.alert(
                &fresh,
                content.as_ref(),
                phone,
                alert,
                now_ms,
                &mut next.send,
            );
        }
        if let Some(content) = content {
            self.refresh(content, now_ms, &mut next);
        }
        next
    }

    /// Takes back what a push that never went was to do, so the next `next` does it again or
    /// another way, and drops the phone's token if it leads nowhere.
    pub fn not_sent(&mut self, out: &Outgoing, error: &PushError, phone: &mut PushSetup) {
        if *error == PushError::Gone {
            let gone = Some(&out.token);
            if phone.device_token.as_ref() == gone {
                phone.device_token = None;
            }
            if phone.start_token.as_ref() == gone {
                phone.start_token = None;
            }
            phone.card.take_if(|card| card.token == out.token);
        }
        for item in &out.tells {
            self.told.remove(item);
        }
        match &out.message {
            Message::Start { card_id, .. } => {
                self.card.take_if(|card| card.id == *card_id);
            }
            Message::Update { .. } => {
                if let Some(card) = &mut self.card
                    && card.token.as_ref() == Some(&out.token)
                {
                    card.content = None;
                }
            }
            // With another card in its place the old one is left for iOS to end.
            Message::End { card_id } => {
                if self.card.is_none() {
                    self.ended.take_if(|ended| ended == card_id);
                }
            }
            Message::Note { .. } => {}
        }
    }

    /// Takes in which card the phone says is on screen.
    fn meet(&mut self, reported: Option<&CardToken>, now_ms: i64, send: &mut Vec<Outgoing>) {
        let ended = self.ended.as_ref();
        let Some(reported) = reported.filter(|card| Some(&card.card_id) != ended) else {
            self.card.take_if(|card| card.token.is_some());
            return;
        };
        if let Some(other) = self.card.take_if(|card| card.id != reported.card_id) {
            self.give_up(other, send);
        }
        let card = self.card.get_or_insert_with(|| Shown {
            id: reported.card_id.clone(),
            started_ms: reported.started_ms.min(now_ms),
            token: None,
            unproven: Vec::new(),
            content: None,
            sent_ms: now_ms,
        });
        card.token = Some(reported.token.clone());
        card.unproven.clear();
    }

    /// Ends the card, or if it never came, takes back what it was to tell.
    fn give_up(&mut self, card: Shown, send: &mut Vec<Outgoing>) {
        match card.token {
            Some(token) => {
                self.ended = Some(card.id.clone());
                send.push(Outgoing {
                    token,
                    message: Message::End { card_id: card.id },
                    tells: Vec::new(),
                });
            }
            None => {
                for item in &card.unproven {
                    self.told.remove(item);
                }
            }
        }
    }

    fn stop_waiting_for_token(&mut self, waiting: &[&Ask], phone: &PushSetup, now_ms: i64) {
        let Some(card) = &mut self.card else { return };
        card.unproven
            .retain(|item| waiting.iter().any(|ask| ask.item_id == *item));
        if passed(card.started_ms, now_ms, TOKEN_WAIT_MS) {
            let unproven = std::mem::take(&mut card.unproven);
            // With no other way to tell, an alert once the token comes would be the second.
            if phone.device_token.is_some() {
                for item in &unproven {
                    self.told.remove(item);
                }
            }
        }
    }

    /// Alerts to `fresh` the best way there is, or leaves them until there is one.
    fn alert(
        &mut self,
        fresh: &[&Ask],
        content: Option<&Card>,
        phone: &PushSetup,
        alert: Alert,
        now_ms: i64,
        send: &mut Vec<Outgoing>,
    ) {
        // A card that has sent no token yet may still be on its way, so no second one starts.
        let old = |card: &Shown| now_ms - card.started_ms >= CARD_LIFE_MS;
        let room = self.card.as_ref().is_none_or(old);
        if let (Some(content), Some(token), true) = (content, &phone.start_token, room) {
            let card_id = format!("card-{now_ms}");
            send.push(Outgoing {
                token: token.clone(),
                message: Message::Start {
                    card_id: card_id.clone(),
                    card: content.clone(),
                    alert,
                },
                tells: items(fresh),
            });
            let before = self.card.replace(Shown {
                id: card_id,
                started_ms: now_ms,
                token: None,
                unproven: items(fresh),
                content: Some(content.clone()),
                sent_ms: now_ms,
            });
            if let Some(before) = before {
                self.give_up(before, send);
            }
        } else if let (Some(content), Some(card)) = (content, &mut self.card)
            && let Some(token) = &card.token
            && !old(card)
        {
            send.push(Outgoing {
                token: token.clone(),
                message: Message::Update {
                    card: content.clone(),
                    alert: Some(alert),
                },
                tells: items(fresh),
            });
            card.content = Some(content.clone());
            card.sent_ms = now_ms;
        } else if let Some(token) = &phone.device_token {
            send.extend(fresh.iter().map(|ask| Outgoing {
                token: token.clone(),
                message: Message::Note {
                    ask: (*ask).clone(),
                    alert,
                },
                tells: vec![ask.item_id.clone()],
            }));
        } else {
            return;
        }
        self.told.extend(items(fresh));
    }

    /// Brings the card on screen up to date without a sound, or says when to try again.
    fn refresh(&mut self, content: Card, now_ms: i64, next: &mut Next) {
        let Some(card) = &mut self.card else { return };
        let Some(token) = &card.token else {
            if !card.unproven.is_empty() {
                next.wake_ms = Some(card.started_ms + TOKEN_WAIT_MS);
            }
            return;
        };
        if let Some(shown) = &card.content {
            if *shown == content {
                return;
            }
            let only_lines = without_lines(shown) == without_lines(&content);
            if only_lines && !passed(card.sent_ms, now_ms, LINE_PAUSE_MS) {
                next.wake_ms = Some(card.sent_ms + LINE_PAUSE_MS);
                return;
            }
        }
        next.send.push(Outgoing {
            token: token.clone(),
            message: Message::Update {
                card: content.clone(),
                alert: None,
            },
            tells: Vec::new(),
        });
        card.content = Some(content);
        card.sent_ms = now_ms;
    }
}

fn items(asks: &[&Ask]) -> Vec<String> {
    asks.iter().map(|ask| ask.item_id.clone()).collect()
}

fn without_lines(card: &Card) -> Card {
    let mut card = card.clone();
    for session in &mut card.text.sessions {
        session.line.clear();
    }
    card
}

/// A clock set back counts as passed, or the wait would last until it has caught up.
fn passed(since_ms: i64, now_ms: i64, span_ms: i64) -> bool {
    !(0..span_ms).contains(&(now_ms - since_ms))
}

#[cfg(test)]
pub(super) mod samples {
    use feresa_phone_protocol::{Ask, AskKind, AskState, Group, HomeSession, Mark};

    pub fn ask(item: &str, at_ms: i64, kind: AskKind) -> Ask {
        Ask {
            session_id: "s".into(),
            thread_id: "t".into(),
            item_id: item.into(),
            session_title: "Queue".into(),
            project: "Feresa".into(),
            at_ms,
            state: AskState::Pending,
            kind,
        }
    }

    pub fn permission(item: &str, at_ms: i64, command: &str) -> Ask {
        let kind = AskKind::Permission {
            title: "Run a command".into(),
            detail: Some(command.into()),
            command: true,
            can_allow_for_session: false,
        };
        ask(item, at_ms, kind)
    }

    pub fn session(group: Group, asks: Vec<Ask>) -> HomeSession {
        HomeSession {
            session_id: "s".into(),
            thread_id: "t".into(),
            title: "Queue".into(),
            project: "Feresa".into(),
            group,
            mark: Mark::Idle,
            line: None,
            asks,
            at_ms: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use feresa_phone_protocol::{AskState, CardToken, Group};

    use super::samples::{permission, session};
    use super::*;

    const T0: i64 = 1_800_000_000_000;
    const SECOND: i64 = 1000;
    const MINUTE: i64 = 60 * SECOND;

    fn phone() -> PushSetup {
        PushSetup {
            device_token: Some("de".into()),
            start_token: Some("5a".into()),
            card: None,
            cards_allowed: true,
            notify: true,
            sound: false,
            show_card: true,
        }
    }

    fn waits(items: &[&str]) -> HomeSession {
        let asks = items
            .iter()
            .enumerate()
            .map(|(at, item)| permission(item, at as i64, "cargo test"))
            .collect();
        session(Group::NeedsYou, asks)
    }

    fn works(line: &str) -> HomeSession {
        HomeSession {
            line: Some(line.into()),
            ..session(Group::Working, vec![])
        }
    }

    /// Each push in short: what it is, `!` when it alerts, and the token it goes to.
    fn told(next: &Next) -> Vec<String> {
        next.send
            .iter()
            .map(|out| {
                let what = match &out.message {
                    Message::Start { .. } => "start!".to_owned(),
                    Message::Update { alert: Some(_), .. } => "update!".to_owned(),
                    Message::Update { alert: None, .. } => "update".to_owned(),
                    Message::End { .. } => "end".to_owned(),
                    Message::Note { ask, .. } => format!("note! {}", ask.item_id),
                };
                format!("{what} > {}", out.token)
            })
            .collect()
    }

    fn started(next: &Next) -> String {
        next.send
            .iter()
            .find_map(|out| match &out.message {
                Message::Start { card_id, .. } => Some(card_id.clone()),
                _ => None,
            })
            .expect("a card starts")
    }

    fn report(phone: &mut PushSetup, card_id: &str, token: &str, started_ms: i64) {
        phone.card = Some(CardToken {
            card_id: card_id.into(),
            token: token.into(),
            started_ms,
        });
    }

    /// A plan whose card shows `home` and has its token, `ca`.
    fn live(home: &[HomeSession]) -> (Plan, PushSetup) {
        let (mut plan, mut phone) = (Plan::default(), phone());
        let id = started(&plan.next(home, &phone, T0));
        report(&mut phone, &id, "ca", T0);
        let next = plan.next(home, &phone, T0 + SECOND);
        assert!(next.send.is_empty() && next.wake_ms.is_none());
        (plan, phone)
    }

    #[test]
    fn only_what_needs_the_owner_alerts() {
        for show_card in [true, false] {
            let phone = PushSetup {
                show_card,
                ..phone()
            };
            let mut plan = Plan::default();
            for group in [Group::Working, Group::Unread, Group::Quiet] {
                let next = plan.next(&[session(group, vec![])], &phone, T0);
                assert!(next.send.is_empty() && next.wake_ms.is_none());
            }
            let mut answered = permission("a", 1, "ls");
            answered.state = AskState::Allowed;
            let home = [session(Group::Working, vec![answered])];
            assert!(plan.next(&home, &phone, T0).send.is_empty());
        }
        let (mut plan, phone) = live(&[waits(&["a"])]);
        for group in [Group::Working, Group::Unread] {
            let next = plan.next(
                &[works("Reading"), session(group, vec![])],
                &phone,
                T0 + MINUTE,
            );
            assert!(told(&next).iter().all(|push| !push.contains('!')));
        }
    }

    #[test]
    fn a_new_ask_starts_a_card_with_an_alert() {
        let mut plan = Plan::default();
        let next = plan.next(&[waits(&["a"])], &phone(), T0);
        assert_eq!(told(&next), ["start! > 5a"]);
        assert_eq!(next.wake_ms, Some(T0 + 10 * SECOND));
        assert!(matches!(
            next.send[0].message,
            Message::Start {
                alert: Alert::Banner,
                ..
            }
        ));
        let loud = PushSetup {
            sound: true,
            ..phone()
        };
        let next = Plan::default().next(&[waits(&["a"])], &loud, T0);
        assert!(matches!(
            next.send[0].message,
            Message::Start {
                alert: Alert::BannerAndSound,
                ..
            }
        ));
    }

    #[test]
    fn a_card_without_its_token_after_10_s_becomes_a_notification() {
        let mut plan = Plan::default();
        let home = [waits(&["a"])];
        plan.next(&home, &phone(), T0);
        let early = plan.next(&home, &phone(), T0 + 9 * SECOND);
        assert!(early.send.is_empty());
        assert_eq!(early.wake_ms, Some(T0 + 10 * SECOND));
        let due = plan.next(&home, &phone(), T0 + 10 * SECOND);
        assert_eq!(told(&due), ["note! a > de"]);
        assert_eq!(due.wake_ms, None);
        let after = plan.next(&home, &phone(), T0 + 20 * SECOND);
        assert!(after.send.is_empty() && after.wake_ms.is_none());
    }

    #[test]
    fn what_was_answered_within_the_10_s_is_not_notified() {
        let mut plan = Plan::default();
        plan.next(&[waits(&["a"])], &phone(), T0);
        let next = plan.next(&[works("Reading")], &phone(), T0 + 5 * SECOND);
        assert!(next.send.is_empty() && next.wake_ms.is_none());
        let next = plan.next(&[works("Reading")], &phone(), T0 + 10 * SECOND);
        assert!(next.send.is_empty());
    }

    #[test]
    fn a_second_ask_does_not_wait_for_the_first_ones_card() {
        let mut plan = Plan::default();
        plan.next(&[waits(&["a"])], &phone(), T0);
        let home = [waits(&["a", "b"])];
        let next = plan.next(&home, &phone(), T0 + SECOND);
        assert_eq!(told(&next), ["note! b > de"]);
        assert_eq!(next.wake_ms, Some(T0 + 10 * SECOND));
        let next = plan.next(&home, &phone(), T0 + 10 * SECOND);
        assert_eq!(told(&next), ["note! a > de"]);
    }

    #[test]
    fn a_card_whose_token_comes_late_is_brought_up_to_date() {
        let (mut plan, mut phone) = (Plan::default(), phone());
        let id = started(&plan.next(&[waits(&["a"])], &phone, T0));
        plan.next(&[waits(&["a"])], &phone, T0 + 10 * SECOND);
        plan.next(&[waits(&["a", "b"])], &phone, T0 + 11 * SECOND);
        report(&mut phone, &id, "ca", T0);
        let next = plan.next(&[waits(&["a", "b"])], &phone, T0 + 12 * SECOND);
        assert_eq!(told(&next), ["update > ca"]);
    }

    #[test]
    fn a_card_that_shows_up_after_all_is_done_is_ended() {
        let (mut plan, mut phone) = (Plan::default(), phone());
        let id = started(&plan.next(&[waits(&["a"])], &phone, T0));
        assert!(plan.next(&[], &phone, T0 + SECOND).send.is_empty());
        report(&mut phone, &id, "ca", T0);
        let next = plan.next(&[], &phone, T0 + 3 * SECOND);
        assert_eq!(told(&next), ["end > ca"]);
        assert!(plan.next(&[], &phone, T0 + 4 * SECOND).send.is_empty());
    }

    #[test]
    fn cards_switched_off_use_notifications() {
        let without = [
            PushSetup {
                show_card: false,
                ..phone()
            },
            PushSetup {
                cards_allowed: false,
                ..phone()
            },
            PushSetup {
                start_token: None,
                ..phone()
            },
        ];
        for phone in without {
            let next = Plan::default().next(&[waits(&["a", "b"])], &phone, T0);
            assert_eq!(told(&next), ["note! a > de", "note! b > de"]);
            assert_eq!(next.wake_ms, None);
        }
    }

    #[test]
    fn switching_cards_off_ends_the_one_on_screen() {
        let home = [waits(&["a"])];
        let (mut plan, mut phone) = live(&home);
        phone.show_card = false;
        assert_eq!(told(&plan.next(&home, &phone, T0 + MINUTE)), ["end > ca"]);
        assert!(plan.next(&home, &phone, T0 + MINUTE).send.is_empty());

        // One still on its way tells nobody any more.
        let (mut plan, mut phone) = (Plan::default(), self::phone());
        plan.next(&home, &phone, T0);
        phone.show_card = false;
        let next = plan.next(&home, &phone, T0 + SECOND);
        assert_eq!(told(&next), ["note! a > de"]);
    }

    #[test]
    fn with_notify_off_nothing_alerts_but_the_card_keeps_up() {
        let (mut plan, mut phone) = live(&[waits(&["a"])]);
        phone.notify = false;
        let home = [waits(&["a", "b"])];
        assert_eq!(
            told(&plan.next(&home, &phone, T0 + MINUTE)),
            ["update > ca"]
        );
        phone.notify = true;
        assert!(plan.next(&home, &phone, T0 + MINUTE).send.is_empty());

        phone.card = None;
        phone.notify = false;
        assert!(Plan::default().next(&home, &phone, T0).send.is_empty());
    }

    #[test]
    fn an_ask_nobody_could_be_told_of_alerts_once_it_can() {
        let mut plan = Plan::default();
        let home = [waits(&["a"])];
        let nowhere = PushSetup {
            device_token: None,
            start_token: None,
            ..phone()
        };
        assert!(plan.next(&home, &nowhere, T0).send.is_empty());
        assert_eq!(told(&plan.next(&home, &phone(), T0)), ["start! > 5a"]);
    }

    #[test]
    fn a_new_ask_updates_the_card_with_an_alert() {
        let (mut plan, phone) = live(&[waits(&["a"])]);
        let next = plan.next(&[waits(&["a", "b"])], &phone, T0 + 2 * SECOND);
        assert_eq!(told(&next), ["update! > ca"]);
    }

    #[test]
    fn an_answer_updates_silently() {
        let (mut plan, phone) = live(&[waits(&["a", "b"])]);
        let next = plan.next(&[waits(&["b"])], &phone, T0 + 2 * SECOND);
        assert_eq!(told(&next), ["update > ca"]);
        let next = plan.next(&[works("Reading")], &phone, T0 + 3 * SECOND);
        assert_eq!(told(&next), ["update > ca"]);
        let next = plan.next(&[works("Reading")], &phone, T0 + 4 * SECOND);
        assert!(next.send.is_empty());
    }

    #[test]
    fn what_an_agent_is_doing_changes_the_card_every_30_s_at_most() {
        let (mut plan, phone) = live(&[waits(&["a"]), works("Reading")]);
        let home = |line: &str| [waits(&["a"]), works(line)];
        let next = plan.next(&home("Editing"), &phone, T0 + 5 * SECOND);
        assert!(next.send.is_empty());
        assert_eq!(next.wake_ms, Some(T0 + 30 * SECOND));
        let next = plan.next(&home("Testing"), &phone, T0 + 30 * SECOND);
        assert_eq!(told(&next), ["update > ca"]);
        let next = plan.next(&home("Editing"), &phone, T0 + 31 * SECOND);
        assert!(next.send.is_empty());
        assert_eq!(next.wake_ms, Some(T0 + 60 * SECOND));
        // A session that starts is news, whatever the lines say.
        let more = [waits(&["a"]), works("Editing"), works("Reading")];
        let next = plan.next(&more, &phone, T0 + 32 * SECOND);
        assert_eq!(told(&next), ["update > ca"]);
    }

    #[test]
    fn the_last_agent_done_ends_the_card() {
        let (mut plan, phone) = live(&[waits(&["a"])]);
        let next = plan.next(&[session(Group::Unread, vec![])], &phone, T0 + MINUTE);
        assert_eq!(told(&next), ["end > ca"]);
        assert!(plan.next(&[], &phone, T0 + MINUTE).send.is_empty());
        // The phone still names the card that was ended.
        let next = plan.next(&[waits(&["b"])], &phone, T0 + 2 * MINUTE);
        assert_eq!(told(&next), ["start! > 5a"]);
    }

    #[test]
    fn an_old_card_is_replaced_by_the_next_ask() {
        let (mut plan, mut phone) = live(&[waits(&["a"])]);
        let old = T0 + 7 * 60 * MINUTE + 45 * MINUTE;
        let next = plan.next(&[works("Reading")], &phone, old);
        assert_eq!(told(&next), ["update > ca"]);
        let home = [waits(&["b"])];
        let next = plan.next(&home, &phone, old + SECOND);
        assert_eq!(told(&next), ["start! > 5a", "end > ca"]);
        let id = started(&next);
        assert_eq!(plan.next(&home, &phone, old + 2 * SECOND).send.len(), 0);
        report(&mut phone, &id, "cb", old);
        let next = plan.next(&[waits(&["b", "c"])], &phone, old + 3 * SECOND);
        assert_eq!(told(&next), ["update! > cb"]);
    }

    #[test]
    fn an_old_card_that_cannot_be_replaced_leaves_the_alert_to_a_notification() {
        let (mut plan, mut phone) = live(&[waits(&["a"])]);
        phone.start_token = None;
        let old = T0 + 8 * 60 * MINUTE;
        let next = plan.next(&[waits(&["a", "b"])], &phone, old);
        assert_eq!(told(&next), ["note! b > de", "update > ca"]);
    }

    #[test]
    fn a_card_the_app_started_is_used_like_our_own() {
        let mut phone = phone();
        report(&mut phone, "from-the-app", "aa", T0);
        let mut plan = Plan::default();
        let next = plan.next(&[works("Reading")], &phone, T0 + SECOND);
        assert_eq!(told(&next), ["update > aa"]);
        let next = plan.next(&[waits(&["a"])], &phone, T0 + 2 * SECOND);
        assert_eq!(told(&next), ["update! > aa"]);
    }

    #[test]
    fn of_two_cards_only_the_reported_one_stays() {
        let (mut plan, mut phone) = live(&[waits(&["a"])]);
        report(&mut phone, "from-the-app", "aa", T0);
        let next = plan.next(&[waits(&["a"])], &phone, T0 + MINUTE);
        assert_eq!(told(&next), ["end > ca", "update > aa"]);
    }

    #[test]
    fn a_card_swiped_away_stays_away_until_the_next_ask() {
        let (mut plan, mut phone) = live(&[waits(&["a"])]);
        phone.card = None;
        assert!(
            plan.next(&[waits(&["a"])], &phone, T0 + MINUTE)
                .send
                .is_empty()
        );
        let next = plan.next(&[waits(&["a", "b"])], &phone, T0 + MINUTE);
        assert_eq!(told(&next), ["start! > 5a"]);
    }

    #[test]
    fn the_same_ask_alerts_once() {
        let home = [waits(&["a"])];
        let (plan, phone) = live(&home);
        let stored = serde_json::to_string(&plan).unwrap();
        let mut plan: Plan = serde_json::from_str(&stored).unwrap();
        assert!(plan.next(&home, &phone, T0 + MINUTE).send.is_empty());

        // An answered item stays known while its chat still lists it, then is forgotten.
        let mut answered = home.clone();
        answered[0].asks[0].state = AskState::Allowed;
        plan.next(&answered, &phone, T0 + MINUTE);
        assert_eq!(plan.told.len(), 1);
        plan.next(&[], &phone, T0 + MINUTE);
        assert!(plan.told.is_empty());
    }

    #[test]
    fn a_gone_token_is_dropped() {
        // The card's: the ask it was to tell of starts a new card.
        let (mut plan, mut phone) = live(&[waits(&["a"])]);
        let home = [waits(&["a", "b"])];
        let next = plan.next(&home, &phone, T0 + MINUTE);
        plan.not_sent(&next.send[0], &PushError::Gone, &mut phone);
        assert_eq!(phone.card, None);
        let next = plan.next(&home, &phone, T0 + MINUTE);
        assert_eq!(told(&next), ["start! > 5a"]);

        // The one that starts cards: a notification takes over at once.
        plan.not_sent(&next.send[0], &PushError::Gone, &mut phone);
        assert_eq!(phone.start_token, None);
        let next = plan.next(&home, &phone, T0 + MINUTE);
        assert_eq!(told(&next), ["note! b > de"]);

        plan.not_sent(&next.send[0], &PushError::Gone, &mut phone);
        assert_eq!(phone.device_token, None);
        assert!(plan.next(&home, &phone, T0 + MINUTE).send.is_empty());
    }

    #[test]
    fn what_could_not_be_sent_is_sent_again() {
        let away = PushError::Unreachable(String::new());
        let (mut plan, mut phone) = live(&[waits(&["a"])]);
        for (home, push) in [
            (vec![waits(&["a", "b"])], "update! > ca"),
            (vec![waits(&["b"])], "update > ca"),
            (vec![], "end > ca"),
        ] {
            let next = plan.next(&home, &phone, T0 + MINUTE);
            assert_eq!(told(&next), [push]);
            plan.not_sent(&next.send[0], &away, &mut phone);
            let again = plan.next(&home, &phone, T0 + MINUTE);
            assert_eq!(told(&again), [push]);
        }
        assert!(phone.card.is_some());
    }

    #[test]
    fn each_message_becomes_its_push() {
        let home = [waits(&["a"])];
        let (mut plan, mut phone) = (Plan::default(), phone());
        let start = plan.next(&home, &phone, T0);
        report(&mut phone, &started(&start), "ca", T0);
        let update = plan.next(&[waits(&["a", "b"])], &phone, T0 + SECOND);
        let end = plan.next(&[], &phone, T0 + SECOND);
        phone.show_card = false;
        let note = Plan::default().next(&home, &phone, T0);
        let event = |next: &Next| {
            let push = next.send.last().unwrap().push(&[7; 32], T0);
            let body: serde_json::Value = serde_json::from_slice(&push.body).unwrap();
            let name = body["aps"]["event"].as_str().or(body["item"].as_str());
            name.unwrap().to_owned()
        };
        assert_eq!(
            [&start, &update, &end, &note].map(event),
            ["start", "update", "end", "a"]
        );
    }
}
