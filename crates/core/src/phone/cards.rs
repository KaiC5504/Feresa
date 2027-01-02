//! Which push each change on Home calls for: the Live card, or an ordinary notification.

use std::collections::{BTreeMap, BTreeSet};

use feresa_phone_protocol::card::{self, Card};
use feresa_phone_protocol::{Ask, CardToken, HomeSession, PushSetup};
use serde::{Deserialize, Serialize};

use super::home::Known;
use super::push::{Alert, Push, PushError, Sender};

/// How long a card started by push has to send its token before a notification takes over.
pub const TOKEN_WAIT_MS: i64 = 10_000;
/// iOS allows a card only so many changes, so what an agent is doing does not get them all.
const LINE_PAUSE_MS: i64 = 30_000;
/// iOS ends a card after 8 hours.
const CARD_LIFE_MS: i64 = (7 * 60 + 45) * 60_000;
/// How long notifications stand in for a card Apple would not take a push for.
const REFUSED_PAUSE_MS: i64 = 60_000;
/// Tells the cards started from here from those the app starts.
const CARD_ID: &str = "card-";

/// What one phone has been told and shows, kept over a restart so nothing alerts twice.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Plan {
    /// Items that need no alert any more, each with its chat: the owner had one, or had
    /// notifications off.
    told: BTreeMap<String, String>,
    card: Option<Shown>,
    /// The phone goes on naming a card for a while after it was ended.
    ended: Option<String>,
    /// When Apple last refused to start one.
    refused_ms: Option<i64>,
    /// The name of this device, when the phone has several.
    #[serde(skip)]
    pub device: Option<String>,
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
    /// When Apple refused a change to it, until one goes through.
    refused_ms: Option<i64>,
}

#[derive(Default)]
pub struct Next {
    /// To be sent in this order.
    pub send: Vec<Outgoing>,
    /// When to ask again although nothing changed.
    pub wake_ms: Option<i64>,
}

impl Next {
    fn wake(&mut self, at_ms: i64) {
        self.wake_ms = Some(self.wake_ms.map_or(at_ms, |other| other.min(at_ms)));
    }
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
    pub fn is_note(&self) -> bool {
        matches!(self.message, Message::Note { .. })
    }

    /// `key` is the phone's own, which scrambles the text.
    pub fn push(&self, from: &Sender, key: &[u8; 32], now_ms: i64) -> Push {
        match &self.message {
            Message::Start {
                card_id,
                card,
                alert,
            } => Push::start(card_id, card, *alert, from, key, now_ms),
            Message::Update { card, alert } => Push::update(card, *alert, key, now_ms),
            Message::End { .. } => Push::end(key, now_ms),
            Message::Note { ask, alert } => Push::note(ask, *alert, from, key),
        }
    }
}

impl Plan {
    /// What to send now that Home or the phone's setup is this, or that `wake_ms` has come.
    pub fn next(&mut self, known: &Known, phone: &PushSetup, now_ms: i64) -> Next {
        let Known {
            sessions: home,
            unheard,
        } = known;
        let mut next = Next::default();
        let mut waiting: Vec<&Ask> = home.iter().flat_map(HomeSession::waiting).collect();
        waiting.sort_by_key(|ask| ask.at_ms);
        let listed: BTreeSet<&str> = home
            .iter()
            .flat_map(|session| &session.asks)
            .map(|ask| ask.item_id.as_str())
            .collect();
        self.told
            .retain(|item, chat| listed.contains(item.as_str()) || unheard.contains(chat));

        self.meet(phone.card.as_ref(), now_ms, &mut next.send);
        let cards_on = phone.show_card && phone.cards_allowed;
        let content = card::content(home, self.device.as_deref()).filter(|_| cards_on);
        if content.is_none()
            && let Some(card) = self.card.take()
        {
            self.give_up(card, &mut next.send);
        }
        self.stop_waiting_for_token(&waiting, unheard, phone, now_ms);

        let alert = match phone.sound {
            true => Alert::BannerAndSound,
            false => Alert::Banner,
        };
        let mut fresh = waiting;
        fresh.retain(|ask| !self.told.contains_key(&ask.item_id));
        if !phone.notify {
            // One that has only just paired has yet to say whether it wants them.
            if *phone != PushSetup::default() {
                self.told.extend(told(&fresh));
            }
            fresh.clear();
        }
        if !fresh.is_empty() {
            self.alert(&fresh, content.as_ref(), phone, alert, now_ms, &mut next);
        }
        // What a card asks stays on it until its chat has said whether that still waits.
        let asks = |card: &Card| !card.item_id.is_empty() && unheard.contains(&card.thread_id);
        let shown = self.card.as_ref().and_then(|card| card.content.as_ref());
        let holds = shown.is_some_and(asks);
        if let Some(content) = content.filter(|_| !holds) {
            self.refresh(content, now_ms, &mut next);
        }
        next
    }

    /// Whether anything waits that the owner has not been told of.
    pub fn owes(&self, known: &Known) -> bool {
        let mut waiting = known.sessions.iter().flat_map(HomeSession::waiting);
        waiting.any(|ask| !self.told.contains_key(&ask.item_id))
    }

    /// Takes back what a push that never went was to do, so the next `next` does it again or
    /// another way, and drops the phone's token if it leads nowhere.
    pub fn not_sent(&mut self, out: &Outgoing, error: &PushError, phone: &mut PushSetup) {
        if *error == PushError::Gone {
            drop_token(phone, &out.token);
        }
        for item in &out.tells {
            self.told.remove(item);
        }
        let refused = error.is_refusal();
        match &out.message {
            Message::Start { card_id, .. } => {
                let card = self.card.take_if(|card| card.id == *card_id);
                if let Some(card) = card.filter(|_| refused) {
                    self.refused_ms = Some(card.started_ms);
                }
            }
            Message::Update { .. } => {
                if let Some(card) = &mut self.card
                    && card.token.as_ref() == Some(&out.token)
                {
                    card.content = None;
                    card.refused_ms = refused.then_some(card.sent_ms);
                }
            }
            // With another card in its place the old one is left for iOS to end, as is one Apple
            // takes no push for.
            Message::End { card_id } => {
                if self.card.is_none() && !refused {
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
            // One the app started shows what ours was to tell to an owner who has it open.
            let seen = other.token.is_none() && !reported.card_id.starts_with(CARD_ID);
            if !seen {
                self.give_up(other, send);
            }
        }
        let card = self.card.get_or_insert_with(|| Shown {
            id: reported.card_id.clone(),
            started_ms: reported.started_ms.min(now_ms),
            token: None,
            unproven: Vec::new(),
            content: None,
            sent_ms: now_ms,
            refused_ms: None,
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

    fn stop_waiting_for_token(
        &mut self,
        waiting: &[&Ask],
        unheard: &BTreeSet<String>,
        phone: &PushSetup,
        now_ms: i64,
    ) {
        let Some(card) = &mut self.card else { return };
        card.unproven.retain(|item| {
            waiting.iter().any(|ask| ask.item_id == *item)
                || self
                    .told
                    .get(item)
                    .is_some_and(|chat| unheard.contains(chat))
        });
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
        next: &mut Next,
    ) {
        let send = &mut next.send;
        // A card that has sent no token yet may still be on its way, so no second one starts.
        let old = |card: &Shown| now_ms - card.started_ms >= CARD_LIFE_MS;
        let room = self.card.as_ref().is_none_or(old);
        let started = phone.start_token.as_ref().filter(|_| room);
        if let (Some(content), Some(token), false) =
            (content, started, is_refused(self.refused_ms, now_ms))
        {
            self.refused_ms = None;
            let card_id = format!("{CARD_ID}{now_ms}");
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
                refused_ms: None,
            });
            if let Some(before) = before {
                self.give_up(before, send);
            }
        } else if let (Some(content), Some(card)) = (content, &mut self.card)
            && let Some(token) = &card.token
            && !old(card)
            && !is_refused(card.refused_ms, now_ms)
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
            card.refused_ms = None;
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
            if let Some(at) = self.refused_ms.filter(|_| started.is_some()) {
                next.wake(at + REFUSED_PAUSE_MS);
            }
            return;
        }
        self.told.extend(told(fresh));
    }

    /// Brings the card on screen up to date without a sound, or says when to try again.
    fn refresh(&mut self, content: Card, now_ms: i64, next: &mut Next) {
        let Some(card) = &mut self.card else { return };
        let Some(token) = &card.token else {
            if !card.unproven.is_empty() {
                next.wake(card.started_ms + TOKEN_WAIT_MS);
            }
            return;
        };
        if let Some(at) = card
            .refused_ms
            .filter(|_| is_refused(card.refused_ms, now_ms))
        {
            next.wake(at + REFUSED_PAUSE_MS);
            return;
        }
        if let Some(shown) = &card.content {
            if *shown == content {
                return;
            }
            let only_looks = without_looks(shown) == without_looks(&content);
            if only_looks && !passed(card.sent_ms, now_ms, LINE_PAUSE_MS) {
                next.wake(card.sent_ms + LINE_PAUSE_MS);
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
        card.refused_ms = None;
    }
}

pub(super) fn drop_token(phone: &mut PushSetup, token: &str) {
    for kept in [&mut phone.device_token, &mut phone.start_token] {
        kept.take_if(|kept| kept == token);
    }
    phone.card.take_if(|card| card.token == token);
}

fn items(asks: &[&Ask]) -> Vec<String> {
    asks.iter().map(|ask| ask.item_id.clone()).collect()
}

fn told(asks: &[&Ask]) -> impl Iterator<Item = (String, String)> {
    asks.iter()
        .map(|ask| (ask.item_id.clone(), ask.thread_id.clone()))
}

fn is_refused(refused_ms: Option<i64>, now_ms: i64) -> bool {
    refused_ms.is_some_and(|at| !passed(at, now_ms, REFUSED_PAUSE_MS))
}

fn without_looks(card: &Card) -> Card {
    let mut card = card.clone();
    let text = &mut card.text;
    for session in text.sessions.iter_mut().chain(&mut text.asks) {
        (session.plan, session.icon) = (None, None);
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
            held: None,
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
            ..HomeSession::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use feresa_phone_protocol::{
        AskKind, AskState, CardToken, Group, HeldCheck, HeldCommand, HeldVerdict, PlanProgress,
    };

    use super::samples::{permission, session};
    use super::*;

    const T0: i64 = 1_800_000_000_000;
    const SECOND: i64 = 1000;
    const MINUTE: i64 = 60 * SECOND;

    impl Plan {
        /// As `next`, with every chat heard.
        fn step(&mut self, home: &[HomeSession], phone: &PushSetup, now_ms: i64) -> Next {
            self.next(&known(home, &[]), phone, now_ms)
        }
    }

    fn known(home: &[HomeSession], unheard: &[&str]) -> Known {
        Known {
            sessions: home.to_vec(),
            unheard: unheard.iter().map(|chat| (*chat).to_owned()).collect(),
        }
    }

    fn phone() -> PushSetup {
        PushSetup {
            device_token: Some("de".into()),
            start_token: Some("5a".into()),
            card: None,
            cards_allowed: true,
            notify: true,
            sound: false,
            show_card: true,
            leave: None,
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
        let id = started(&plan.step(home, &phone, T0));
        report(&mut phone, &id, "ca", T0);
        let next = plan.step(home, &phone, T0 + SECOND);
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
                let next = plan.step(&[session(group, vec![])], &phone, T0);
                assert!(next.send.is_empty() && next.wake_ms.is_none());
            }
            let mut answered = permission("a", 1, "ls");
            answered.state = AskState::Allowed;
            let home = [session(Group::Working, vec![answered])];
            assert!(plan.step(&home, &phone, T0).send.is_empty());
        }
        let (mut plan, phone) = live(&[waits(&["a"])]);
        for group in [Group::Working, Group::Unread] {
            let next = plan.step(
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
        let next = plan.step(&[waits(&["a"])], &phone(), T0);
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
        let next = Plan::default().step(&[waits(&["a"])], &loud, T0);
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
        plan.step(&home, &phone(), T0);
        let early = plan.step(&home, &phone(), T0 + 9 * SECOND);
        assert!(early.send.is_empty());
        assert_eq!(early.wake_ms, Some(T0 + 10 * SECOND));
        let due = plan.step(&home, &phone(), T0 + 10 * SECOND);
        assert_eq!(told(&due), ["note! a > de"]);
        assert_eq!(due.wake_ms, None);
        let after = plan.step(&home, &phone(), T0 + 20 * SECOND);
        assert!(after.send.is_empty() && after.wake_ms.is_none());
    }

    #[test]
    fn what_was_answered_within_the_10_s_is_not_notified() {
        let mut plan = Plan::default();
        plan.step(&[waits(&["a"])], &phone(), T0);
        let next = plan.step(&[works("Reading")], &phone(), T0 + 5 * SECOND);
        assert!(next.send.is_empty() && next.wake_ms.is_none());
        let next = plan.step(&[works("Reading")], &phone(), T0 + 10 * SECOND);
        assert!(next.send.is_empty());
    }

    #[test]
    fn a_second_ask_does_not_wait_for_the_first_ones_card() {
        let mut plan = Plan::default();
        plan.step(&[waits(&["a"])], &phone(), T0);
        let home = [waits(&["a", "b"])];
        let next = plan.step(&home, &phone(), T0 + SECOND);
        assert_eq!(told(&next), ["note! b > de"]);
        assert_eq!(next.wake_ms, Some(T0 + 10 * SECOND));
        let next = plan.step(&home, &phone(), T0 + 10 * SECOND);
        assert_eq!(told(&next), ["note! a > de"]);
    }

    #[test]
    fn a_card_whose_token_comes_late_is_brought_up_to_date() {
        let (mut plan, mut phone) = (Plan::default(), phone());
        let id = started(&plan.step(&[waits(&["a"])], &phone, T0));
        plan.step(&[waits(&["a"])], &phone, T0 + 10 * SECOND);
        plan.step(&[waits(&["a", "b"])], &phone, T0 + 11 * SECOND);
        report(&mut phone, &id, "ca", T0);
        let next = plan.step(&[waits(&["a", "b"])], &phone, T0 + 12 * SECOND);
        assert_eq!(told(&next), ["update > ca"]);
    }

    #[test]
    fn a_card_that_shows_up_after_all_is_done_is_ended() {
        let (mut plan, mut phone) = (Plan::default(), phone());
        let id = started(&plan.step(&[waits(&["a"])], &phone, T0));
        assert!(plan.step(&[], &phone, T0 + SECOND).send.is_empty());
        report(&mut phone, &id, "ca", T0);
        let next = plan.step(&[], &phone, T0 + 3 * SECOND);
        assert_eq!(told(&next), ["end > ca"]);
        assert!(plan.step(&[], &phone, T0 + 4 * SECOND).send.is_empty());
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
            let next = Plan::default().step(&[waits(&["a", "b"])], &phone, T0);
            assert_eq!(told(&next), ["note! a > de", "note! b > de"]);
            assert_eq!(next.wake_ms, None);
        }
    }

    #[test]
    fn switching_cards_off_ends_the_one_on_screen() {
        let home = [waits(&["a"])];
        let (mut plan, mut phone) = live(&home);
        phone.show_card = false;
        assert_eq!(told(&plan.step(&home, &phone, T0 + MINUTE)), ["end > ca"]);
        assert!(plan.step(&home, &phone, T0 + MINUTE).send.is_empty());

        // One still on its way tells nobody any more.
        let (mut plan, mut phone) = (Plan::default(), self::phone());
        plan.step(&home, &phone, T0);
        phone.show_card = false;
        let next = plan.step(&home, &phone, T0 + SECOND);
        assert_eq!(told(&next), ["note! a > de"]);
    }

    #[test]
    fn with_notify_off_nothing_alerts_but_the_card_keeps_up() {
        let (mut plan, mut phone) = live(&[waits(&["a"])]);
        phone.notify = false;
        let home = [waits(&["a", "b"])];
        assert_eq!(
            told(&plan.step(&home, &phone, T0 + MINUTE)),
            ["update > ca"]
        );
        phone.notify = true;
        assert!(plan.step(&home, &phone, T0 + MINUTE).send.is_empty());

        phone.card = None;
        phone.notify = false;
        assert!(Plan::default().step(&home, &phone, T0).send.is_empty());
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
        assert!(plan.step(&home, &nowhere, T0).send.is_empty());
        assert_eq!(told(&plan.step(&home, &phone(), T0)), ["start! > 5a"]);
    }

    #[test]
    fn a_new_ask_updates_the_card_with_an_alert() {
        let (mut plan, phone) = live(&[waits(&["a"])]);
        let next = plan.step(&[waits(&["a", "b"])], &phone, T0 + 2 * SECOND);
        assert_eq!(told(&next), ["update! > ca"]);
    }

    #[test]
    fn an_answer_updates_silently() {
        let (mut plan, phone) = live(&[waits(&["a", "b"])]);
        let next = plan.step(&[waits(&["b"])], &phone, T0 + 2 * SECOND);
        assert_eq!(told(&next), ["update > ca"]);
        let next = plan.step(&[works("Reading")], &phone, T0 + 3 * SECOND);
        assert_eq!(told(&next), ["update > ca"]);
        let next = plan.step(&[works("Reading")], &phone, T0 + 4 * SECOND);
        assert!(next.send.is_empty());
    }

    #[test]
    fn the_steps_of_an_agent_change_the_card_every_30_s_at_most() {
        let at = |done: u32| {
            let plan = Some(PlanProgress { done, steps: 5 });
            HomeSession {
                plan,
                ..works("Reading")
            }
        };
        let (mut plan, phone) = live(&[waits(&["a"])]);
        let next = plan.step(&[at(0)], &phone, T0 + 5 * SECOND);
        assert_eq!(told(&next), ["update > ca"], "the ask is gone");
        let next = plan.step(&[at(1)], &phone, T0 + 10 * SECOND);
        assert!(next.send.is_empty());
        assert_eq!(next.wake_ms, Some(T0 + 35 * SECOND));
        let next = plan.step(&[at(2)], &phone, T0 + 35 * SECOND);
        assert_eq!(told(&next), ["update > ca"]);
        // What its tools do is not on the card.
        let other = HomeSession {
            line: Some("Editing".into()),
            ..at(2)
        };
        let next = plan.step(&[other], &phone, T0 + 90 * SECOND);
        assert!(next.send.is_empty());
        let next = plan.step(&[at(3)], &phone, T0 + 91 * SECOND);
        assert_eq!(told(&next), ["update > ca"]);
        // A session that starts is news, whatever the steps say.
        let next = plan.step(&[at(3), at(0)], &phone, T0 + 92 * SECOND);
        assert_eq!(told(&next), ["update > ca"]);
    }

    #[test]
    fn the_last_agent_done_ends_the_card() {
        let (mut plan, phone) = live(&[waits(&["a"])]);
        let next = plan.step(&[session(Group::Unread, vec![])], &phone, T0 + MINUTE);
        assert_eq!(told(&next), ["end > ca"]);
        assert!(plan.step(&[], &phone, T0 + MINUTE).send.is_empty());
        // The phone still names the card that was ended.
        let next = plan.step(&[waits(&["b"])], &phone, T0 + 2 * MINUTE);
        assert_eq!(told(&next), ["start! > 5a"]);
    }

    #[test]
    fn an_old_card_is_replaced_by_the_next_ask() {
        let (mut plan, mut phone) = live(&[waits(&["a"])]);
        let old = T0 + 7 * 60 * MINUTE + 45 * MINUTE;
        let next = plan.step(&[works("Reading")], &phone, old);
        assert_eq!(told(&next), ["update > ca"]);
        let home = [waits(&["b"])];
        let next = plan.step(&home, &phone, old + SECOND);
        assert_eq!(told(&next), ["start! > 5a", "end > ca"]);
        let id = started(&next);
        assert_eq!(plan.step(&home, &phone, old + 2 * SECOND).send.len(), 0);
        report(&mut phone, &id, "cb", old);
        let next = plan.step(&[waits(&["b", "c"])], &phone, old + 3 * SECOND);
        assert_eq!(told(&next), ["update! > cb"]);
    }

    #[test]
    fn an_old_card_that_cannot_be_replaced_leaves_the_alert_to_a_notification() {
        let (mut plan, mut phone) = live(&[waits(&["a"])]);
        phone.start_token = None;
        let old = T0 + 8 * 60 * MINUTE;
        let next = plan.step(&[waits(&["a", "b"])], &phone, old);
        assert_eq!(told(&next), ["note! b > de", "update > ca"]);
    }

    #[test]
    fn a_card_the_app_started_is_used_like_our_own() {
        let mut phone = phone();
        report(&mut phone, "from-the-app", "aa", T0);
        let mut plan = Plan::default();
        let next = plan.step(&[works("Reading")], &phone, T0 + SECOND);
        assert_eq!(told(&next), ["update > aa"]);
        let next = plan.step(&[waits(&["a"])], &phone, T0 + 2 * SECOND);
        assert_eq!(told(&next), ["update! > aa"]);
    }

    #[test]
    fn of_two_cards_only_the_reported_one_stays() {
        let (mut plan, mut phone) = live(&[waits(&["a"])]);
        report(&mut phone, "from-the-app", "aa", T0);
        let next = plan.step(&[waits(&["a"])], &phone, T0 + MINUTE);
        assert_eq!(told(&next), ["end > ca", "update > aa"]);
    }

    #[test]
    fn a_card_swiped_away_stays_away_until_the_next_ask() {
        let (mut plan, mut phone) = live(&[waits(&["a"])]);
        phone.card = None;
        assert!(
            plan.step(&[waits(&["a"])], &phone, T0 + MINUTE)
                .send
                .is_empty()
        );
        let next = plan.step(&[waits(&["a", "b"])], &phone, T0 + MINUTE);
        assert_eq!(told(&next), ["start! > 5a"]);
    }

    #[test]
    fn the_same_ask_alerts_once() {
        let home = [waits(&["a"])];
        let (plan, phone) = live(&home);
        let stored = serde_json::to_string(&plan).unwrap();
        let mut plan: Plan = serde_json::from_str(&stored).unwrap();
        assert!(plan.step(&home, &phone, T0 + MINUTE).send.is_empty());

        // An answered item stays known while its chat still lists it, then is forgotten.
        let mut answered = home.clone();
        answered[0].asks[0].state = AskState::Allowed;
        plan.step(&answered, &phone, T0 + MINUTE);
        assert_eq!(plan.told.len(), 1);
        plan.step(&[], &phone, T0 + MINUTE);
        assert!(plan.told.is_empty());
    }

    #[test]
    fn what_claude_makes_of_a_held_command_tells_the_phone_nothing() {
        let held = |check| {
            let mut home = waits(&["a"]);
            let AskKind::Permission { held, .. } = &mut home.asks[0].kind else {
                unreachable!()
            };
            *held = Some(HeldCommand {
                why: "It hides what it runs.".into(),
                check,
            });
            [home]
        };
        let said = || HeldCheck::Said {
            verdict: HeldVerdict::DontAllow,
            why: "It gets a file.".into(),
        };
        let failed = || HeldCheck::Failed {
            problem: "No answer.".into(),
        };
        let (mut with_card, carded) = live(&held(HeldCheck::Reading));
        let noted = PushSetup {
            show_card: false,
            ..phone()
        };
        let mut with_note = Plan::default();
        let first = with_note.step(&held(HeldCheck::Reading), &noted, T0);
        assert_eq!(told(&first), ["note! a > de"]);
        for (plan, phone) in [(&mut with_card, &carded), (&mut with_note, &noted)] {
            for check in [failed(), HeldCheck::Reading, said()] {
                let next = plan.step(&held(check), phone, T0 + MINUTE);
                assert!(next.send.is_empty() && next.wake_ms.is_none());
            }
        }
    }

    #[test]
    fn what_an_older_core_kept_is_read_and_alerts_to_nothing_again() {
        let home = [waits(&["a"])];
        let (plan, phone) = live(&home);
        let kept = serde_json::to_string(&plan).unwrap();
        let older = kept.replace(r#""kind":"open""#, r#""kind":"permission","cut":false"#);
        assert_ne!(kept, older);
        let mut plan: Plan = serde_json::from_str(&older).unwrap();
        assert!(plan.step(&home, &phone, T0 + MINUTE).send.is_empty());
    }

    #[test]
    fn a_gone_token_is_dropped() {
        // The card's: the ask it was to tell of starts a new card.
        let (mut plan, mut phone) = live(&[waits(&["a"])]);
        let home = [waits(&["a", "b"])];
        let next = plan.step(&home, &phone, T0 + MINUTE);
        plan.not_sent(&next.send[0], &PushError::Gone, &mut phone);
        assert_eq!(phone.card, None);
        let next = plan.step(&home, &phone, T0 + MINUTE);
        assert_eq!(told(&next), ["start! > 5a"]);

        // The one that starts cards: a notification takes over at once.
        plan.not_sent(&next.send[0], &PushError::Gone, &mut phone);
        assert_eq!(phone.start_token, None);
        let next = plan.step(&home, &phone, T0 + MINUTE);
        assert_eq!(told(&next), ["note! b > de"]);

        plan.not_sent(&next.send[0], &PushError::Gone, &mut phone);
        assert_eq!(phone.device_token, None);
        assert!(plan.step(&home, &phone, T0 + MINUTE).send.is_empty());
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
            let next = plan.step(&home, &phone, T0 + MINUTE);
            assert_eq!(told(&next), [push]);
            plan.not_sent(&next.send[0], &away, &mut phone);
            let again = plan.step(&home, &phone, T0 + MINUTE);
            assert_eq!(told(&again), [push]);
        }
        assert!(phone.card.is_some());
    }

    #[test]
    fn each_message_becomes_its_push() {
        let home = [waits(&["a"])];
        let (mut plan, mut phone) = (Plan::default(), phone());
        let start = plan.step(&home, &phone, T0);
        report(&mut phone, &started(&start), "ca", T0);
        let update = plan.step(&[waits(&["a", "b"])], &phone, T0 + SECOND);
        let end = plan.step(&[], &phone, T0 + SECOND);
        phone.show_card = false;
        let note = Plan::default().step(&home, &phone, T0);
        let event = |next: &Next| {
            let push = next
                .send
                .last()
                .unwrap()
                .push(&Sender::default(), &[7; 32], T0);
            let body: serde_json::Value = serde_json::from_slice(&push.body).unwrap();
            let name = body["aps"]["event"].as_str().or(body["item"].as_str());
            name.unwrap().to_owned()
        };
        assert_eq!(
            [&start, &update, &end, &note].map(event),
            ["start", "update", "end", "a"]
        );
    }

    #[test]
    fn a_chat_not_yet_heard_takes_nothing_back() {
        let home = [waits(&["a"])];
        for show_card in [true, false] {
            let (mut plan, phone) = match show_card {
                true => live(&home),
                false => {
                    let phone = PushSetup {
                        show_card,
                        ..phone()
                    };
                    let mut plan = Plan::default();
                    assert_eq!(told(&plan.step(&home, &phone, T0)), ["note! a > de"]);
                    (plan, phone)
                }
            };
            // Its session looks busy meanwhile, as another chat's may be.
            let silent = known(&[works("Working")], &["t"]);
            let next = plan.next(&silent, &phone, T0 + MINUTE);
            assert!(next.send.is_empty(), "{:?}", told(&next));
            let next = plan.step(&home, &phone, T0 + MINUTE);
            assert!(next.send.is_empty(), "{:?}", told(&next));

            // Another chat's ask does not wait for it.
            let mut other = permission("b", 2, "ls");
            other.thread_id = "u".into();
            let other = known(&[session(Group::NeedsYou, vec![other])], &["t"]);
            let next = plan.next(&other, &phone, T0 + MINUTE);
            let expected = match show_card {
                true => "update! > ca",
                false => "note! b > de",
            };
            assert_eq!(told(&next), [expected]);
        }
    }

    #[test]
    fn a_start_still_on_its_way_tells_of_its_ask_though_the_chat_is_not_heard() {
        let home = [waits(&["a"])];
        let mut plan = Plan::default();
        plan.step(&home, &phone(), T0);
        let silent = known(&[works("Working")], &["t"]);
        assert!(plan.next(&silent, &phone(), T0 + SECOND).send.is_empty());
        let next = plan.step(&home, &phone(), T0 + 10 * SECOND);
        assert_eq!(told(&next), ["note! a > de"]);
    }

    #[test]
    fn an_ask_that_waits_while_a_phone_pairs_alerts_once_it_says_how() {
        let home = [waits(&["a"])];
        let mut plan = Plan::default();
        let next = plan.step(&home, &PushSetup::default(), T0);
        assert!(next.send.is_empty());
        let next = plan.step(&home, &phone(), T0 + SECOND);
        assert_eq!(told(&next), ["start! > 5a"]);
    }

    #[test]
    fn a_card_apple_takes_no_push_for_leaves_the_alert_to_a_notification() {
        let refused = PushError::Refused("TooManyRequests".into());
        let home = [waits(&["a", "b"])];
        let (mut plan, mut phone) = live(&[waits(&["a"])]);
        let next = plan.step(&home, &phone, T0 + MINUTE);
        assert_eq!(told(&next), ["update! > ca"]);
        plan.not_sent(&next.send[0], &refused, &mut phone);
        let next = plan.step(&home, &phone, T0 + MINUTE);
        assert_eq!(told(&next), ["note! b > de"]);
        assert_eq!(next.wake_ms, Some(T0 + 2 * MINUTE));
        let next = plan.step(&home, &phone, T0 + MINUTE + SECOND);
        assert!(next.send.is_empty());
        let next = plan.step(&home, &phone, T0 + 2 * MINUTE);
        assert_eq!(told(&next), ["update > ca"]);

        // The end of a card that Apple refuses is left to iOS.
        let next = plan.step(&[], &phone, T0 + 3 * MINUTE);
        assert_eq!(told(&next), ["end > ca"]);
        plan.not_sent(&next.send[0], &refused, &mut phone);
        assert!(plan.step(&[], &phone, T0 + 3 * MINUTE).send.is_empty());
    }

    #[test]
    fn a_card_apple_will_not_start_leaves_the_alert_to_a_notification() {
        let refused = PushError::Refused("TooManyRequests".into());
        let home = [waits(&["a"])];
        let (mut plan, mut phone) = (Plan::default(), phone());
        let next = plan.step(&home, &phone, T0);
        plan.not_sent(&next.send[0], &refused, &mut phone);
        assert_eq!(told(&plan.step(&home, &phone, T0)), ["note! a > de"]);
        let more = [waits(&["a", "b"])];
        let next = plan.step(&more, &phone, T0 + MINUTE);
        assert_eq!(told(&next), ["start! > 5a"]);

        // With nothing to stand in, starting one is tried again.
        phone.device_token = None;
        let mut plan = Plan::default();
        let next = plan.step(&home, &phone, T0);
        plan.not_sent(&next.send[0], &refused, &mut phone);
        let next = plan.step(&home, &phone, T0);
        assert!(next.send.is_empty());
        assert_eq!(next.wake_ms, Some(T0 + MINUTE));
        let next = plan.step(&home, &phone, T0 + MINUTE);
        assert_eq!(told(&next), ["start! > 5a"]);
    }

    #[test]
    fn a_card_the_app_starts_beside_ours_does_not_alert_again() {
        let home = [waits(&["a"])];
        let (mut plan, mut phone) = (Plan::default(), phone());
        plan.step(&home, &phone, T0);
        report(&mut phone, "from-the-app", "aa", T0 + SECOND);
        let next = plan.step(&home, &phone, T0 + 2 * SECOND);
        assert_eq!(told(&next), ["update > aa"]);
        let next = plan.step(&home, &phone, T0 + MINUTE);
        assert!(next.send.is_empty());
    }
}
