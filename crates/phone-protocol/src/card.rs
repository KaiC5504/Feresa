//! The Live card. The PC pushes it and the app starts it while open, so both take what it
//! says from here.

use serde::{Deserialize, Serialize};

use crate::{Ask, AskKind, Group, HomeSession};

/// The `ActivityAttributes` type's name in the app.
pub const ATTRIBUTES: &str = "FeresaCard";
/// What the lock screen shows of an ask in full, on the narrowest iPhone: past this it is cut, and
/// cannot be allowed from the card.
const DETAIL_COLUMNS: usize = 38;
const DETAIL_LINES: usize = 3;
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
    let (detail, cut) = shown(&detail);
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
        AskKind::Permission {
            title,
            detail,
            command,
            ..
        } => {
            let text = match detail {
                Some(detail) if *command => detail.clone(),
                Some(detail) => titled(title, detail),
                None => title.clone(),
            };
            (CardKind::Permission, text)
        }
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

/// "Edit main.rs" over "src/main.rs" is one line, "Edit src/main.rs"; anything else is two.
fn titled(title: &str, detail: &str) -> String {
    let name = detail.rsplit(['\\', '/']).next().unwrap_or(detail);
    match title.strip_suffix(name) {
        Some(verb) if !name.is_empty() => format!("{verb}{detail}"),
        _ => format!("{title}\n{detail}"),
    }
}

/// As much of what is asked as the lock screen draws, and whether anything was left out. Lines are
/// counted as they wrap there: text the card cuts by itself would be allowed unseen.
pub fn shown(text: &str) -> (String, bool) {
    let text = visible(text.trim());
    let (mut line, mut column) = (1, 0);
    let mut end = text.len();
    let mut at = 0;
    for word in text.split_inclusive(char::is_whitespace) {
        let letters = word.trim_end_matches(char::is_whitespace);
        let width: usize = letters.chars().map(columns).sum();
        // A word that does not fit starts on a line of its own, and is broken only when longer.
        if column > 0 && column + width > DETAIL_COLUMNS {
            (line, column) = (line + 1, 0);
        }
        for (offset, c) in word.char_indices() {
            let width = columns(c);
            if c != '\n' && !c.is_whitespace() && column + width > DETAIL_COLUMNS {
                (line, column) = (line + 1, 0);
            }
            if line > DETAIL_LINES {
                end = end.min(at + offset);
                break;
            }
            match c {
                '\n' => (line, column) = (line + 1, 0),
                _ => column += width,
            }
        }
        if line > DETAIL_LINES && end < text.len() {
            break;
        }
        at += word.len();
    }
    if end == text.len() {
        return (text, false);
    }
    let mut kept: Vec<char> = text[..end].trim_end().chars().collect();
    kept.pop();
    (format!("{}…", kept.iter().collect::<String>()), true)
}

fn columns(c: char) -> usize {
    match c {
        '\n' => 0,
        '\t' => 8,
        // From here on come the scripts and emoji that are drawn twice as wide.
        '\u{1100}'.. => 2,
        _ => 1,
    }
}

/// Shows characters that would hide text or draw it in another order.
pub fn visible(text: &str) -> String {
    let hides = |c: char| match c {
        '\n' | '\t' => false,
        '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2060}' | '\u{feff}' => true,
        '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => true,
        _ => c.is_control(),
    };
    text.replace("\r\n", "\n").replace(hides, "\u{fffd}")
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
                command: true,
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
        let room = DETAIL_COLUMNS * DETAIL_LINES;
        // Three words of 30 leave no room beside each other, so a fourth starts a fourth line.
        let words = |n: usize| vec!["x".repeat(30); n].join(" ");
        for long in [
            "x".repeat(room + 1),
            "字".repeat(room / 2 + 1),
            "a\nb\nc\nd".to_owned(),
            words(4),
            format!("{}\nrm -rf /", "x".repeat(room - DETAIL_COLUMNS + 1)),
        ] {
            let card = content(&[session(Group::NeedsYou, vec![ask("i", 1, &long)])]).unwrap();
            assert!(card.cut, "{long}");
            assert!(card.text.detail.ends_with('…'));
        }
        for fits in ["x".repeat(room), "字".repeat(room / 2), words(3)] {
            let card = content(&[session(Group::NeedsYou, vec![ask("i", 1, &fits)])]).unwrap();
            assert!(!card.cut, "{fits}");
            assert_eq!(card.text.detail, fits);
        }
    }

    #[test]
    fn a_permission_says_all_that_is_asked() {
        let text = |title: &str, detail: Option<&str>, command| {
            let kind = AskKind::Permission {
                title: title.into(),
                detail: detail.map(String::from),
                command,
                can_allow_for_session: false,
            };
            asked(&Ask {
                kind,
                ..ask("i", 1, "")
            })
            .1
        };
        assert_eq!(
            text("Run the tests", Some("cargo test"), true),
            "cargo test"
        );
        assert_eq!(text("github: merge", None, false), "github: merge");
        assert_eq!(
            text("Edit main.rs", Some("D:\\app\\main.rs"), false),
            "Edit D:\\app\\main.rs"
        );
        assert_eq!(
            text("Open https://a.b", Some("Sum it up"), false),
            "Open https://a.b\nSum it up"
        );
    }

    #[test]
    fn nothing_hides_in_what_is_shown() {
        assert_eq!(
            shown("a\u{202e}b\u{200b}c\u{1b}").0,
            "a\u{fffd}b\u{fffd}c\u{fffd}"
        );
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
