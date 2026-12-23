//! Made-up content, for pictures of every screen without a PC.

use std::time::{SystemTime, UNIX_EPOCH};

use feresa_phone_protocol::{
    Ask, AskKind, AskState, ChatPage, Group, HomeSession, Mark, Prompt, PromptOption, Row, RowBody,
    Step, StepState,
    card::{self, Card},
};

use crate::{HomeView, LinkPath, LinkState, home};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Demo {
    pub home: HomeView,
    /// The chat to show, or the one a tap on the first session opens.
    pub chat: ChatPage,
    pub card: Option<Card>,
}

/// `needs_you`, `working`, `quiet`, `away`, `chat`, `question` or `plan`; anything else is as
/// `needs_you`.
#[uniffi::export]
pub fn demo(scene: String) -> Demo {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64);
    let waiting = match scene.as_str() {
        "working" | "quiet" => None,
        "question" => Some(question(now)),
        "plan" => Some(plan(now)),
        _ => Some(permission(now)),
    };
    let mut sessions = match scene.as_str() {
        "quiet" => at_rest(now),
        "working" => [at_work(now), at_rest(now)].concat(),
        _ => [also_waiting(now), at_work(now), at_rest(now)].concat(),
    };
    if let Some(ask) = &waiting {
        sessions.push(HomeSession {
            asks: vec![ask.clone()],
            ..session("queue", QUEUE, Group::NeedsYou, None, now - MINUTE)
        });
    }
    home::sort(&mut sessions);
    let (link, seen_ms) = match scene.as_str() {
        "away" => (LinkState::Away, now - 47 * MINUTE),
        _ => (
            LinkState::Connected {
                path: LinkPath::SameNetwork,
            },
            now,
        ),
    };
    let chat = match (&waiting, scene.as_str()) {
        (None, "quiet") => page(Mark::Finished, finished(now)),
        (None, _) => page(Mark::Running, running(now)),
        (Some(ask), _) => {
            let mut rows = before_the_ask(now);
            rows.push(row(
                "ask",
                ask.at_ms,
                &card::asked(ask).1,
                RowBody::Ask { ask: ask.clone() },
            ));
            page(Mark::NeedsYou, rows)
        }
    };
    Demo {
        card: card::content(&sessions),
        home: HomeView {
            sessions,
            link,
            pc_name: "Studio".into(),
            seen_ms: Some(seen_ms),
            current: matches!(link, LinkState::Connected { .. }),
        },
        chat,
    }
}

const QUEUE: (&str, &str) = ("Retry failed uploads", "Lighthouse");

fn session(
    id: &str,
    (title, project): (&str, &str),
    group: Group,
    line: Option<&str>,
    at_ms: i64,
) -> HomeSession {
    HomeSession {
        session_id: format!("demo-{id}"),
        thread_id: format!("demo-{id}-chat"),
        title: title.into(),
        project: project.into(),
        group,
        mark: match group {
            Group::NeedsYou => Mark::NeedsYou,
            Group::Working => Mark::Running,
            Group::Unread => Mark::Finished,
            Group::Quiet => Mark::Idle,
        },
        line: line.map(Into::into),
        asks: Vec::new(),
        at_ms,
    }
}

fn ask(id: &str, (title, project): (&str, &str), at_ms: i64, kind: AskKind) -> Ask {
    Ask {
        session_id: format!("demo-{id}"),
        thread_id: format!("demo-{id}-chat"),
        item_id: format!("demo-{id}-ask"),
        session_title: title.into(),
        project: project.into(),
        at_ms,
        state: AskState::Pending,
        kind,
    }
}

fn permission(now: i64) -> Ask {
    let kind = AskKind::Permission {
        title: "Run a command".into(),
        detail: Some("cargo test -p uploads retry".into()),
        command: true,
        can_allow_for_session: true,
    };
    ask("queue", QUEUE, now - 2 * MINUTE, kind)
}

fn question(now: i64) -> Ask {
    let option = |label: &str, description: &str| PromptOption {
        label: label.into(),
        description: description.into(),
    };
    let kind = AskKind::Question {
        prompts: vec![
            Prompt {
                header: "Retries".into(),
                question: "How often should a failed upload be tried again?".into(),
                multi_select: false,
                options: vec![
                    option("Three times", "Then it is marked as failed"),
                    option("Until it works", "Waits longer after each try"),
                    option("Never", "The owner starts it again by hand"),
                ],
            },
            Prompt {
                header: "Tell".into(),
                question: "Where should a failed upload show?".into(),
                multi_select: true,
                options: vec![
                    option("In the list", "A red mark beside the file"),
                    option("As a notification", "Once for all that failed"),
                ],
            },
        ],
        answers: None,
    };
    ask("queue", QUEUE, now - 2 * MINUTE, kind)
}

fn plan(now: i64) -> Ask {
    let markdown = "\
# Retry failed uploads

1. Keep every upload in a queue on disk, so that a restart loses nothing.
2. Try a failed one again after 1, 2 and 4 seconds.
3. After the third try, mark it as failed and offer **Try again**.

## Files

- `uploads/queue.rs`: the queue and its waits
- `uploads/store.rs`: saving and loading it

## Checks

A test with a server that fails twice, and one that never answers.";
    let kind = AskKind::Plan {
        markdown: markdown.into(),
    };
    ask("queue", QUEUE, now - 2 * MINUTE, kind)
}

fn also_waiting(now: i64) -> Vec<HomeSession> {
    let name = ("Move the settings page", "Harbor");
    let kind = AskKind::Permission {
        title: "Edit layout.tsx".into(),
        detail: Some("src/settings/layout.tsx".into()),
        command: false,
        can_allow_for_session: true,
    };
    vec![HomeSession {
        asks: vec![ask("settings", name, now - MINUTE, kind)],
        ..session("settings", name, Group::NeedsYou, None, now - MINUTE)
    }]
}

fn at_work(now: i64) -> Vec<HomeSession> {
    vec![
        session(
            "search",
            ("Faster search", "Lighthouse"),
            Group::Working,
            Some("Editing index.rs"),
            now - MINUTE / 4,
        ),
        session(
            "icons",
            ("New icon set", "Harbor"),
            Group::Working,
            Some("Running the tests"),
            now - 3 * MINUTE,
        ),
    ]
}

fn at_rest(now: i64) -> Vec<HomeSession> {
    vec![
        session(
            "crash",
            ("Crash when a folder is empty", "Lighthouse"),
            Group::Unread,
            Some("Finished: the empty folder now shows a hint"),
            now - 26 * MINUTE,
        ),
        HomeSession {
            mark: Mark::Failed,
            ..session(
                "release",
                ("Release notes", "Harbor"),
                Group::Unread,
                Some("Stopped: the usage limit was reached"),
                now - 2 * HOUR,
            )
        },
        session(
            "readme",
            ("Shorter readme", "Lighthouse"),
            Group::Quiet,
            Some("Finished"),
            now - 5 * HOUR,
        ),
        session(
            "fonts",
            ("Try another font", "Harbor"),
            Group::Quiet,
            None,
            now - 28 * HOUR,
        ),
    ]
}

fn page(mark: Mark, rows: Vec<Row>) -> ChatPage {
    ChatPage {
        thread_id: "demo-queue-chat".into(),
        session_id: "demo-queue".into(),
        title: QUEUE.0.into(),
        project: QUEUE.1.into(),
        mark,
        first_item: 0,
        rows,
        about: None,
    }
}

fn row(id: &str, at_ms: i64, title: &str, body: RowBody) -> Row {
    Row {
        id: format!("demo-{id}"),
        at_ms,
        title: title.into(),
        body,
    }
}

fn steps(id: &str, at_ms: i64, steps: &[(&str, Option<&str>, StepState)]) -> Row {
    let body = RowBody::Steps {
        steps: steps
            .iter()
            .map(|(title, detail, state)| Step {
                title: (*title).into(),
                detail: detail.map(Into::into),
                state: *state,
            })
            .collect(),
    };
    row(id, at_ms, &format!("{} steps", steps.len()), body)
}

fn reply(id: &str, at_ms: i64, text: &str, streaming: bool) -> Row {
    let title = text.lines().next().unwrap_or_default();
    let body = RowBody::Reply {
        text: text.into(),
        streaming,
    };
    row(id, at_ms, title, body)
}

fn before_the_ask(now: i64) -> Vec<Row> {
    let asked = "Uploads that fail are just gone. Can they be tried again by themselves?";
    vec![
        row(
            "you",
            now - 6 * MINUTE,
            asked,
            RowBody::You {
                text: asked.into(),
                pictures: 1,
                picture_ids: Vec::new(),
                files: vec!["uploads/queue.rs".into()],
                queued: false,
            },
        ),
        reply(
            "look",
            now - 6 * MINUTE + 9_000,
            "I'll look at how the queue handles a failure first.",
            false,
        ),
        steps(
            "steps",
            now - 5 * MINUTE,
            &[
                ("Read queue.rs", Some("uploads/queue.rs"), StepState::Done),
                (
                    "Searched for \"on_error\"",
                    Some("4 matches in 2 files"),
                    StepState::Done,
                ),
                ("Edited queue.rs", Some("+38 -6"), StepState::Done),
                ("Ran cargo check", Some("cargo check"), StepState::Failed),
                ("Edited store.rs", Some("+12 -1"), StepState::Done),
            ],
        ),
        reply(
            "found",
            now - 3 * MINUTE,
            "A failed upload was dropped as soon as its error came in. It now goes back in the \
             queue and is tried again after **1, 2 and 4 seconds**:\n\n\
             ```rust\nlet wait = Duration::from_secs(1 << tries);\nqueue.push_later(upload, wait);\n```\n\n\
             - A restart keeps the queue\n- After the third try the file is marked as failed",
            false,
        ),
    ]
}

fn running(now: i64) -> Vec<Row> {
    let mut rows = before_the_ask(now);
    rows.push(steps(
        "more",
        now - MINUTE,
        &[
            ("Ran the tests", Some("cargo test"), StepState::Done),
            ("Editing list.rs", Some("ui/list.rs"), StepState::Running),
        ],
    ));
    rows.push(reply(
        "now",
        now - 5_000,
        "The tests pass. Now the list needs a mark beside the files that",
        true,
    ));
    rows
}

fn finished(now: i64) -> Vec<Row> {
    let mut rows = before_the_ask(now);
    rows.push(row(
        "limit",
        now - 2 * MINUTE,
        "Switched to a smaller model for this turn",
        RowBody::Notice {
            text: "Switched to a smaller model for this turn".into(),
            error: false,
        },
    ));
    rows.push(reply(
        "done",
        now - MINUTE,
        "Done. Failed uploads are tried three times, and the list shows the ones that still failed.",
        false,
    ));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_scene_shows_what_its_name_says() {
        let kinds = |scene: &str| {
            let demo = demo(scene.into());
            let first = demo.home.sessions[0].clone();
            assert_eq!(
                first.title == QUEUE.0,
                demo.card.is_some_and(|c| c.waiting > 0)
            );
            (first.group, first.asks.first().map(|ask| ask.kind.clone()))
        };
        for scene in ["needs_you", "away", "chat"] {
            assert!(matches!(
                kinds(scene),
                (Group::NeedsYou, Some(AskKind::Permission { .. }))
            ));
        }
        assert!(matches!(
            kinds("question").1,
            Some(AskKind::Question { .. })
        ));
        assert!(matches!(kinds("plan").1, Some(AskKind::Plan { .. })));
        assert_eq!(kinds("working").0, Group::Working);
        assert_eq!(kinds("quiet").0, Group::Unread);
        assert_eq!(demo("away".into()).home.link, LinkState::Away);
        assert_eq!(demo("quiet".into()).card, None);
    }
}
