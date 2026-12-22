//! The Live card. The PC pushes it and the app starts it while open, so both take what it
//! says from here.

use serde::{Deserialize, Serialize};

use crate::{Ask, AskKind, Group, HomeSession};

/// The `ActivityAttributes` type's name in the app.
pub const ATTRIBUTES: &str = "FeresaCard";
/// What the lock screen shows of a command in full: past this it is cut, and cannot be allowed
/// from the card.
pub const DETAIL_CHARS: usize = 120;
pub const DETAIL_LINES: usize = 3;
const TITLE_CHARS: usize = 60;
const LINE_CHARS: usize = 60;
const WORKING_SHOWN: usize = 2;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Card {
    pub kind: CardKind,
    /// The chat a tap opens, and the item its buttons answer; the item is empty when nothing
    /// waits.
    pub thread_id: String,
    pub item_id: String,
    pub waiting: u32,
    pub working: u32,
    /// The text leaves out part of what is asked.
    pub cut: bool,
    pub text: CardText,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum CardKind {
    Permission,
    /// A question, a plan, or anything else the card can only open.
    Open,
    Working,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CardText {
    pub title: String,
    pub detail: String,
    pub sessions: Vec<CardLine>,
    /// Working sessions left out of `sessions`.
    pub more: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CardLine {
    pub title: String,
    pub line: String,
}

/// The card's `content-state` as it travels: only the scrambled `sealed` says anything about
/// the owner's work. The names are the Swift struct's own, since ActivityKit decodes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardState {
    pub kind: CardKind,
    pub thread: String,
    pub item: String,
    pub waiting: u32,
    pub working: u32,
    pub cut: bool,
    /// A `CardText` as JSON, scrambled.
    pub sealed: String,
}

impl Card {
    pub fn state(&self, sealed: String) -> CardState {
        CardState {
            kind: self.kind,
            thread: self.thread_id.clone(),
            item: self.item_id.clone(),
            waiting: self.waiting,
            working: self.working,
            cut: self.cut,
            sealed,
        }
    }
}

/// What the card shows for this Home; `None` when nothing waits or works.
pub fn content(home: &[HomeSession]) -> Option<Card> {
    let mut asks: Vec<&Ask> = home.iter().flat_map(HomeSession::waiting).collect();
    asks.sort_by_key(|ask| ask.at_ms);
    let working: Vec<&HomeSession> = home
        .iter()
        .filter(|session| session.group == Group::Working)
        .collect();
    let sessions: Vec<CardLine> = working
        .iter()
        .take(WORKING_SHOWN)
        .map(|session| CardLine {
            title: cut(&session.title, TITLE_CHARS, 1).0,
            line: cut(session.line.as_deref().unwrap_or("Working"), LINE_CHARS, 1).0,
        })
        .collect();
    let counts = (asks.len() as u32, working.len() as u32);
    let more = counts.1 - sessions.len() as u32;
    let (kind, thread_id, item_id, title, detail) = match (asks.first(), working.first()) {
        (Some(ask), _) => {
            let (kind, detail) = asked(ask);
            let title = format!("{} needs you", cut(&ask.session_title, TITLE_CHARS, 1).0);
            (kind, &ask.thread_id, ask.item_id.clone(), title, detail)
        }
        (None, Some(first)) => {
            let title = match counts.1 {
                1 => "1 agent working".to_owned(),
                n => format!("{n} agents working"),
            };
            let none = String::new();
            (
                CardKind::Working,
                &first.thread_id,
                none.clone(),
                title,
                none,
            )
        }
        (None, None) => return None,
    };
    let (detail, cut) = cut(&detail, DETAIL_CHARS, DETAIL_LINES);
    Some(Card {
        kind,
        thread_id: thread_id.clone(),
        item_id,
        waiting: counts.0,
        working: counts.1,
        cut,
        text: CardText {
            title,
            detail,
            sessions,
            more,
        },
    })
}

/// How the card treats an ask, and what it says in full.
pub fn asked(ask: &Ask) -> (CardKind, String) {
    match &ask.kind {
        AskKind::Permission { title, detail, .. } => (
            CardKind::Permission,
            detail.clone().unwrap_or_else(|| title.clone()),
        ),
        AskKind::Question { prompts, .. } => (
            CardKind::Open,
            prompts
                .first()
                .map(|prompt| prompt.question.clone())
                .unwrap_or_default(),
        ),
        AskKind::Plan { .. } => (CardKind::Open, "Plan ready for review".to_owned()),
        AskKind::Unknown => (
            CardKind::Open,
            "Open Feresa on your PC to answer".to_owned(),
        ),
    }
}

/// At most `chars` characters on at most `lines` lines, and whether anything was left out.
pub fn cut(text: &str, chars: usize, lines: usize) -> (String, bool) {
    let text = text.trim();
    let mut kept = text.lines().take(lines).collect::<Vec<_>>().join("\n");
    let mut left_out = text.lines().nth(lines).is_some();
    if kept.chars().count() > chars {
        kept = kept.chars().take(chars).collect();
        left_out = true;
    }
    if left_out {
        kept = format!("{}…", kept.trim_end());
    }
    (kept, left_out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AskState, Mark};

    fn ask(item: &str, at_ms: i64, command: &str) -> Ask {
        Ask {
            session_id: "s".into(),
            thread_id: "t".into(),
            item_id: item.into(),
            session_title: "Queue".into(),
            project: "Feresa".into(),
            at_ms,
            state: AskState::Pending,
            kind: AskKind::Permission {
                title: "Run a command".into(),
                detail: Some(command.into()),
                can_allow_for_session: false,
            },
        }
    }

    fn session(group: Group, asks: Vec<Ask>) -> HomeSession {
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

    #[test]
    fn a_long_command_is_cut_and_says_so() {
        for long in ["x".repeat(DETAIL_CHARS + 1), "a\nb\nc\nd".to_owned()] {
            let card = content(&[session(Group::NeedsYou, vec![ask("i", 1, &long)])]).unwrap();
            assert!(card.cut, "{long}");
            assert!(card.text.detail.ends_with('…'));
        }
        let fits = "x".repeat(DETAIL_CHARS);
        let card = content(&[session(Group::NeedsYou, vec![ask("i", 1, &fits)])]).unwrap();
        assert!(!card.cut);
        assert_eq!(card.text.detail, fits);
    }

    #[test]
    fn the_card_puts_the_oldest_ask_first() {
        let mut answered = ask("answered", 1, "done");
        answered.state = AskState::Allowed;
        let home = [
            session(Group::NeedsYou, vec![ask("newer", 9, "later")]),
            session(Group::NeedsYou, vec![answered, ask("older", 5, "first")]),
            session(Group::Working, vec![]),
            session(Group::Working, vec![]),
            session(Group::Working, vec![]),
        ];
        let card = content(&home).unwrap();
        assert_eq!(
            (card.item_id.as_str(), card.kind),
            ("older", CardKind::Permission)
        );
        assert_eq!((card.waiting, card.working, card.text.more), (2, 3, 1));
        assert_eq!(card.text.sessions.len(), 2);
    }

    #[test]
    fn an_idle_home_has_no_card() {
        assert_eq!(content(&[session(Group::Quiet, vec![])]), None);
        assert_eq!(content(&[session(Group::Unread, vec![])]), None);
    }
}
