//! The Live card. The PC pushes it and the app starts it while open, so both take what it
//! says from here.

use serde::{Deserialize, Serialize};

use crate::{Ask, AskKind, Group, HomeSession, PlanProgress};

/// The `ActivityAttributes` type's name in the app.
pub const ATTRIBUTES: &str = "FeresaCard";
const TITLE_CHARS: usize = 60;
/// What fits under a ring, and a little more for the wider iPhones.
const RING_CHARS: usize = 24;
/// Three rings, then up to four small icons in the place of a fourth. Apple takes 4 KB at most.
const WORKING_SHOWN: usize = 7;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Card {
    pub kind: CardKind,
    /// The chat a tap opens, and the item that waits there; empty when nothing waits.
    pub thread_id: String,
    pub item_id: String,
    pub waiting: u32,
    pub working: u32,
    pub text: CardText,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum CardKind {
    /// Something waits for the owner, which the card opens. The plans that a core kept from before say
    /// `permission`, and one that cannot be read would alert to everything again.
    #[serde(alias = "permission")]
    Open,
    Working,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CardText {
    pub title: String,
    pub detail: String,
    /// What works, while nothing waits.
    pub sessions: Vec<CardLine>,
    /// Working sessions left out of `sessions`.
    pub more: u32,
    /// The device it speaks for, when the phone has more than one. Only beside what works.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// The session that waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks: Option<CardLine>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CardLine {
    pub title: String,
    /// Empty: an app that reads no `project` draws it beside the title.
    pub line: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The project's, as on `HomeSession`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<PlanProgress>,
}

impl CardLine {
    fn of(session: &HomeSession, chars: usize) -> CardLine {
        CardLine {
            title: cut(&session.title, chars),
            line: String::new(),
            project: Some(cut(&session.project, RING_CHARS)),
            icon: session.icon.clone(),
            plan: session.plan,
        }
    }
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
            sealed,
        }
    }
}

/// How a text names the device it is about: by its name only when the phone has several.
pub fn called(device: Option<&str>) -> &str {
    device.unwrap_or("your PC")
}

/// What the card shows for this Home; `None` when nothing waits or works. `device` is the name of
/// the one it speaks for, when the phone has several.
pub fn content(home: &[HomeSession], device: Option<&str>) -> Option<Card> {
    let mut asks: Vec<&Ask> = home.iter().flat_map(HomeSession::waiting).collect();
    asks.sort_by_key(|ask| ask.at_ms);
    let working: Vec<&HomeSession> = home
        .iter()
        .filter(|session| session.group == Group::Working)
        .collect();
    let asking = asks.first().and_then(|ask| {
        let mut sessions = home.iter();
        sessions.find(|session| session.session_id == ask.session_id)
    });
    let shown_working = if asks.is_empty() { WORKING_SHOWN } else { 0 };
    let sessions: Vec<CardLine> = working
        .iter()
        .take(shown_working)
        .map(|session| CardLine::of(session, RING_CHARS))
        .collect();
    let counts = (asks.len() as u32, working.len() as u32);
    let more = counts.1 - sessions.len() as u32;
    let (kind, thread_id, item_id, title, detail) = match (asks.first(), working.first()) {
        (Some(ask), _) => {
            let title = cut(&ask.session_title, TITLE_CHARS);
            let item_id = ask.item_id.clone();
            let detail = wants(ask, device);
            (CardKind::Open, &ask.thread_id, item_id, title, detail)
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
    Some(Card {
        kind,
        thread_id: thread_id.clone(),
        item_id,
        waiting: counts.0,
        working: counts.1,
        text: CardText {
            title,
            detail,
            sessions,
            more,
            device: device.filter(|_| asks.is_empty()).map(str::to_owned),
            asks: asking.map(|session| CardLine::of(session, TITLE_CHARS)),
        },
    })
}

/// What a card and a notification say of an ask. The rest is read where it is answered, in the app.
pub fn wants(ask: &Ask, device: Option<&str>) -> String {
    let words = match &ask.kind {
        AskKind::Permission { command: true, .. } => "Wants to run a command",
        AskKind::Permission { .. } => "Asks for permission",
        AskKind::Question { .. } => "Has a question",
        AskKind::Plan { .. } => "Plan ready",
        AskKind::Unknown => return format!("Open Feresa on {} to answer", called(device)),
    };
    words.to_owned()
}

/// Shows characters that would hide text, break its lines or draw it in another order.
pub fn visible(text: &str) -> String {
    let hides = |c: char| match c {
        '\n' | '\t' => false,
        '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}' | '\u{200e}' | '\u{200f}' => true,
        '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' => true,
        '\u{feff}' | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'.. => true,
        _ => c.is_control(),
    };
    text.replace("\r\n", "\n").replace(hides, "\u{fffd}")
}

/// The first line, at most `chars` characters of it, with a sign that more was there.
pub fn cut(text: &str, chars: usize) -> String {
    let text = text.trim();
    let line = text.lines().next().unwrap_or_default();
    let kept: String = line.chars().take(chars).collect();
    if kept == text {
        return kept;
    }
    format!("{}…", kept.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AskState, HeldCheck, HeldCommand, HeldVerdict, Mark};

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
                command: true,
                can_allow_for_session: false,
                held: None,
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
            ..HomeSession::default()
        }
    }

    #[test]
    fn an_ask_says_who_and_what_kind_and_never_what() {
        let text = |kind| {
            let ask = Ask {
                kind,
                ..ask("i", 1, "")
            };
            content(&[session(Group::NeedsYou, vec![ask])], Some("Laptop"))
                .unwrap()
                .text
        };
        let permission = |command| AskKind::Permission {
            title: "SECRET".into(),
            detail: Some("SECRET".into()),
            command,
            can_allow_for_session: false,
            held: Some(HeldCommand {
                why: "SECRET".into(),
                check: HeldCheck::Said {
                    verdict: HeldVerdict::DontAllow,
                    why: "SECRET".into(),
                },
            }),
        };
        let question = AskKind::Question {
            prompts: vec![],
            answers: None,
        };
        let plan = AskKind::Plan {
            markdown: "SECRET".into(),
        };
        for (kind, says) in [
            (permission(true), "Wants to run a command"),
            (permission(false), "Asks for permission"),
            (question, "Has a question"),
            (plan, "Plan ready"),
            (AskKind::Unknown, "Open Feresa on Laptop to answer"),
        ] {
            let text = text(kind);
            assert_eq!((&*text.title, &*text.detail), ("Queue", says));
            assert_eq!(text.device, None);
        }
    }

    #[test]
    fn nothing_hides_in_what_is_shown() {
        assert_eq!(
            visible("a\u{202e}b\u{200b}c\u{1b}"),
            "a\u{fffd}b\u{fffd}c\u{fffd}"
        );
        assert_eq!(visible("echo a\u{2028}rm"), "echo a\u{fffd}rm");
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
        let card = content(&home, None).unwrap();
        assert_eq!(
            (card.item_id.as_str(), card.kind),
            ("older", CardKind::Open)
        );
        assert_eq!((card.waiting, card.working), (2, 3));
        assert!(card.text.sessions.is_empty(), "only what waits shows");
        let asks = card.text.asks.unwrap();
        assert_eq!(
            (&*asks.title, asks.project.as_deref()),
            ("Queue", Some("Feresa"))
        );
    }

    #[test]
    fn what_works_is_told_with_its_project_icon_and_steps() {
        let plan = Some(PlanProgress { done: 1, steps: 4 });
        let one = HomeSession {
            icon: Some("0a1b".into()),
            line: Some("Running python".into()),
            plan,
            ..session(Group::Working, vec![])
        };
        let card = content(&vec![one; WORKING_SHOWN + 2], None).unwrap();
        assert_eq!(card.text.sessions.len(), WORKING_SHOWN);
        assert_eq!((card.text.more, card.text.asks), (2, None));
        let first = &card.text.sessions[0];
        assert_eq!(
            (&*first.title, first.project.as_deref()),
            ("Queue", Some("Feresa"))
        );
        assert_eq!((first.icon.as_deref(), first.plan), (Some("0a1b"), plan));
    }

    #[test]
    fn what_works_names_its_device_when_there_are_several() {
        let home = [session(Group::Working, vec![])];
        let device = |device| content(&home, device).unwrap().text.device;
        assert_eq!(device(None), None);
        assert_eq!(device(Some("Laptop")).as_deref(), Some("Laptop"));
    }

    #[test]
    fn an_idle_home_has_no_card() {
        assert_eq!(content(&[session(Group::Quiet, vec![])], None), None);
        assert_eq!(content(&[session(Group::Unread, vec![])], None), None);
    }
}
