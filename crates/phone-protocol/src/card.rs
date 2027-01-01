//! The Live card. The PC pushes it and the app starts it while open, so both take what it
//! says from here.

use serde::{Deserialize, Serialize};

use crate::{Ask, AskKind, Group, HomeSession, PlanProgress};

/// The `ActivityAttributes` type's name in the app.
pub const ATTRIBUTES: &str = "FeresaCard";
/// What the lock screen shows of an ask in full, on the narrowest iPhone: past this it is cut, and
/// cannot be allowed from the card.
const DETAIL_COLUMNS: usize = 38;
const DETAIL_LINES: usize = 3;
const TITLE_CHARS: usize = 60;
/// What fits under a ring, and a little more for the wider iPhones.
const RING_CHARS: usize = 24;
/// Three rings, then up to four small icons in the place of a fourth. Apple takes 4 KB at most.
const WORKING_SHOWN: usize = 7;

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
    /// What works, while nothing waits.
    pub sessions: Vec<CardLine>,
    /// Working sessions left out of `sessions`.
    pub more: u32,
    /// The device it speaks for, when the phone has more than one.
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
            title: cut(&session.title, chars, 1).0,
            line: String::new(),
            project: Some(cut(&session.project, RING_CHARS, 1).0),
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
            let (kind, detail) = asked(ask, device);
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
    let (lines, left_out) = shown(&detail);
    let (detail, cut) = match kind {
        CardKind::Permission => (lines, left_out),
        // Only opened from the card, so iOS may break and cut it.
        CardKind::Open | CardKind::Working => {
            cut(&detail, DETAIL_COLUMNS * DETAIL_LINES, DETAIL_LINES)
        }
    };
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
            device: device.map(str::to_owned),
            asks: asking.map(|session| CardLine::of(session, TITLE_CHARS)),
        },
    })
}

/// How the card treats an ask, and what it says in full.
pub fn asked(ask: &Ask, device: Option<&str>) -> (CardKind, String) {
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
            format!("Open Feresa on {} to answer", called(device)),
        ),
    }
}

/// "Edit main.rs" over "src/main.rs" is one line, "Edit src/main.rs"; anything else is two.
fn titled(title: &str, detail: &str) -> String {
    let name = detail.rsplit(['\\', '/']).next().unwrap_or(detail);
    match title.split_once(' ') {
        Some((verb @ ("Read" | "Edit" | "Write"), file)) if file == name => {
            format!("{verb} {detail}")
        }
        _ => format!("{title}\n{detail}"),
    }
}

/// What is asked in the lines the lock screen draws, and whether anything is left out or may not
/// be seen. The lines are broken here, since text the card breaks or cuts by itself could be
/// allowed unseen.
pub fn shown(text: &str) -> (String, bool) {
    let text = visible(text.trim()).replace('\t', "    ");
    let unsure = text.chars().any(|c| c != '\n' && columns(c).is_none());
    let mut lines: Vec<String> = text.lines().flat_map(broken).collect();
    let cut = lines.len() > DETAIL_LINES;
    if cut {
        lines.truncate(DETAIL_LINES);
        if let Some(last) = lines.last_mut() {
            while width(last) >= DETAIL_COLUMNS {
                last.pop();
            }
            last.push('…');
        }
    }
    (lines.join("\n"), cut || unsure)
}

/// The line in pieces that fit, broken between words where it can be.
fn broken(line: &str) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in line.split_inclusive(' ') {
        let mut last = lines.len() - 1;
        if !lines[last].is_empty() && width(&lines[last]) + width(word.trim_end()) > DETAIL_COLUMNS
        {
            lines.push(String::new());
            last += 1;
        }
        for c in word.chars() {
            if c != ' ' && width(&lines[last]) + columns(c).unwrap_or(2) > DETAIL_COLUMNS {
                lines.push(String::new());
                last += 1;
            }
            lines[last].push(c);
        }
    }
    for line in &mut lines {
        line.truncate(line.trim_end().len());
    }
    lines
}

fn width(text: &str) -> usize {
    text.chars().map(|c| columns(c).unwrap_or(2)).sum()
}

/// How wide the card draws a character at most; `None` for one that may be drawn otherwise, not
/// at all, or as part of another.
fn columns(c: char) -> Option<usize> {
    match c {
        ' '..='~' => Some(1),
        // Latin, Greek and Cyrillic, then quotes, dashes and the like.
        '\u{a1}'..='\u{ac}' | '\u{ae}'..='\u{24f}' => Some(1),
        '\u{386}'..='\u{3ff}' | '\u{400}'..='\u{481}' | '\u{48a}'..='\u{52f}' => Some(1),
        '\u{2010}'..='\u{2026}' | '\u{2030}'..='\u{205e}' => Some(1),
        // Arrows, mathematics and boxes come from whichever font has them.
        '\u{20a0}'..='\u{20bf}' | '\u{2190}'..='\u{22ff}' | '\u{2500}'..='\u{25ff}' => Some(2),
        // Chinese, Japanese and Korean.
        '\u{3001}'..='\u{3029}' | '\u{3041}'..='\u{3096}' | '\u{30a1}'..='\u{30ff}' => Some(2),
        '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{ac00}'..='\u{d7a3}' => Some(2),
        '\u{ff01}'..='\u{ff60}' | '\u{fffd}' => Some(2),
        '\u{1f300}'..='\u{1f3fa}' | '\u{1f400}'..='\u{1f64f}' | '\u{1f680}'..='\u{1f6ff}' => {
            Some(3)
        }
        '\u{1f900}'..='\u{1f9ff}' => Some(3),
        _ => None,
    }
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
            ..HomeSession::default()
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
            let card =
                content(&[session(Group::NeedsYou, vec![ask("i", 1, &long)])], None).unwrap();
            assert!(card.cut, "{long}");
            assert!(card.text.detail.ends_with('…'));
        }
        for fits in ["x".repeat(room), "字".repeat(room / 2), words(3)] {
            let card =
                content(&[session(Group::NeedsYou, vec![ask("i", 1, &fits)])], None).unwrap();
            assert!(!card.cut, "{fits}");
            let lines: Vec<&str> = card.text.detail.lines().collect();
            assert_eq!(lines.len(), DETAIL_LINES);
            assert_eq!(lines.concat(), fits.replace(' ', ""));
        }
        let path = "src/docker-compose.yml/installer/user-settings/production-build -y";
        let (text, cut) = shown(path);
        assert!(!cut && text.lines().all(|line| width(line) <= DETAIL_COLUMNS));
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
            let ask = Ask {
                kind,
                ..ask("i", 1, "")
            };
            asked(&ask, None).1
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
        assert_eq!(
            text("Open https://a.b", Some("https://c.d/https://a.b"), false),
            "Open https://a.b\nhttps://c.d/https://a.b"
        );
    }

    #[test]
    fn nothing_hides_in_what_is_shown() {
        assert_eq!(
            shown("a\u{202e}b\u{200b}c\u{1b}").0,
            "a\u{fffd}b\u{fffd}c\u{fffd}"
        );
        assert_eq!(shown("echo a\u{2028}rm").0, "echo a\u{fffd}rm");
        for unsure in ["\u{ba4}\u{bae}", "a\u{200d}b", "a\u{301}", "\u{fdfd}"] {
            assert!(shown(unsure).1, "{unsure:?}");
        }
        for sure in ["naïve", "Привет", "日本", "a → b", "\u{fffd}"] {
            assert!(!shown(sure).1, "{sure}");
        }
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
            ("older", CardKind::Permission)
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
    fn what_only_the_device_can_answer_names_it_when_there_are_several() {
        let unknown = Ask {
            kind: AskKind::Unknown,
            ..ask("i", 1, "")
        };
        let home = [session(Group::NeedsYou, vec![unknown])];
        let text = |device| content(&home, device).unwrap().text;
        assert_eq!(text(None).detail, "Open Feresa on your PC to answer");
        assert_eq!(text(None).device, None);
        let named = text(Some("Laptop"));
        assert_eq!(named.detail, "Open Feresa on Laptop to answer");
        assert_eq!(named.device.as_deref(), Some("Laptop"));
    }

    #[test]
    fn an_idle_home_has_no_card() {
        assert_eq!(content(&[session(Group::Quiet, vec![])], None), None);
        assert_eq!(content(&[session(Group::Unread, vec![])], None), None);
    }
}
