//! What a chat says when its agent cannot start or stops: what happened, in plain words, and
//! what to do about it. Nothing here quotes more than a short line of the agent's own output,
//! and never an email address.

use std::io;
use std::path::Path;

use feresa_agents::{Exit, claude};
use feresa_protocol::{AgentKind, WakeUp};

use super::Lifted;
use super::runtime::Cut;
use crate::store::now_ms;

/// The most of the agent's own error output a notice quotes.
const QUOTE_CHARS: usize = 160;
/// Windows cannot start a program in a folder whose path is longer than this, in UTF-16 units.
const LONGEST_FOLDER: usize = 247;
/// How many of the agent's last lines of error output, stack frames aside, say why it stopped.
const LAST_WORDS: usize = 3;
const RETRY: &str = "Retry sends your message again.";

pub(super) fn agent_name(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Claude => "Claude Code",
        AgentKind::Codex => "Codex",
    }
}

/// Why a chat's agent cannot be found, as the answer to a request.
pub(super) fn cannot_find(kind: AgentKind) -> String {
    match kind {
        AgentKind::Claude => "Feresa cannot find Claude Code. Install it so that \"claude\" runs in a new terminal and sign in there once.".into(),
        AgentKind::Codex => "This version of Feresa cannot run Codex chats yet.".into(),
    }
}

/// Why a chat's agent cannot be found, as a notice in the chat, which has Retry under it.
pub(super) fn missing(kind: AgentKind) -> String {
    match kind {
        AgentKind::Claude => format!("{} {RETRY}", cannot_find(kind)),
        AgentKind::Codex => cannot_find(kind),
    }
}

pub(super) fn folder_missing(workdir: &str) -> String {
    format!(
        "This session's folder {workdir} is missing. It may have been moved or deleted. Put it back, then {RETRY}"
    )
}

pub(super) fn cannot_start(kind: AgentKind, cwd: &Path, err: &io::Error) -> String {
    let name = agent_name(kind);
    // A folder that is too long makes Windows refuse the folder, never miss the program.
    if err.kind() == io::ErrorKind::NotFound {
        return format!(
            "{name} is no longer where Feresa found it. Install it again so that \"claude\" runs in a new terminal. {RETRY}"
        );
    }
    let path = cwd.to_string_lossy();
    if path.starts_with(r"\\?\") || path.encode_utf16().count() > LONGEST_FOLDER {
        return format!(
            "{name} cannot start in this session's folder because its path is too long for Windows. Move the project to a shorter path, then start a new session there."
        );
    }
    format!("{name} could not start: {}. {RETRY}", cut(&err.to_string()))
}

/// Whether the agent's last words say it is not signed in, so starting it again cannot help.
/// Only whole phrases count: earlier output can mention signing in to something else.
pub(super) fn is_signed_out(exit: Option<&Exit>) -> bool {
    const SIGNS: &[&str] = &[
        "/login",
        "not logged in",
        "log in",
        "sign in",
        "signed out",
        "invalid api key",
        "oauth token has expired",
        "failed to authenticate",
        "authentication failed",
        "authentication_error",
        "not authenticated",
        "unauthorized",
    ];
    let Some(exit) = exit else {
        return false;
    };
    last_words(&exit.stderr_tail).any(|line| {
        let line = line.to_lowercase();
        SIGNS.iter().any(|sign| has_phrase(&line, sign))
    })
}

fn last_words(said: &str) -> impl Iterator<Item = &str> {
    said.lines()
        .rev()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !is_frame(line))
        .take(LAST_WORDS)
}

fn is_frame(line: &str) -> bool {
    line.starts_with("at ")
}

fn has_phrase(text: &str, phrase: &str) -> bool {
    let wordy = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    text.match_indices(phrase).any(|(at, _)| {
        !wordy(text[..at].chars().next_back()) && !wordy(text[at + phrase.len()..].chars().next())
    })
}

/// Whether the agent exited because the conversation it was asked to resume is gone.
pub(super) fn is_conversation_gone(exit: Option<&Exit>) -> bool {
    exit.is_some_and(|exit| claude::is_conversation_gone(&exit.stderr_tail))
}

pub(super) fn conversation_gone(name: &str) -> String {
    format!(
        "{name} no longer has the earlier part of this chat (it deletes conversations it has not used for a while), so it cannot carry it on. Your next message starts a new {name} conversation that does not know what was said above; if you had just sent one, send it again."
    )
}

pub(super) fn signed_out(name: &str) -> String {
    format!("{name} is signed out. Open a terminal, run \"claude\" and sign in. {RETRY}")
}

/// Why a chat that was cut off before its agent had a conversation did not start.
pub(super) fn not_begun(name: &str, cut: Cut<'_>) -> String {
    match cut {
        Cut::Died(exit) => format!(
            "{name} stopped before this chat could start ({}). {RETRY}",
            cause(exit)
        ),
        Cut::PassedOver => not_taken(name),
        _ => format!("Feresa was closed before {name} could start this chat. {RETRY}"),
    }
}

/// That the agent starts again, to finish a `turn` or else on a message it had not started on.
pub(super) fn going_on(name: &str, cut: Cut<'_>, turn: bool) -> String {
    match cut {
        Cut::Died(_) | Cut::PassedOver if turn => format!(
            "{name} stopped in the middle of its answer ({}). Starting it again to carry on.",
            cause(cut.exit())
        ),
        Cut::Died(exit) => format!(
            "{name} stopped before it started on your message ({}). Starting it again.",
            cause(exit)
        ),
        Cut::PassedOver => format!("{name} did not start on your message. Starting it again."),
        _ if !turn => format!(
            "Feresa was closed before {name} started on your message. Starting {name} again."
        ),
        Cut::CoreClosed => format!(
            "Feresa was closed in the middle of an answer. Starting {name} again to carry on."
        ),
        Cut::Updated => {
            "Feresa was updated in the middle of an answer. Starting Claude again to carry on."
                .into()
        }
        Cut::Lifted(Lifted::Unlocked) => format!(
            "This chat was stopped in the middle of an answer. Starting {name} again to carry on."
        ),
        Cut::Lifted(Lifted::Arrived) => format!(
            "This chat moved here in the middle of an answer. Starting {name} again to carry on."
        ),
    }
}

/// Why what ran in the background ended with its agent.
pub(super) fn why_cut_off(name: &str, cut: Cut<'_>) -> String {
    match cut {
        Cut::Died(exit) => format!("{name} stopped ({})", cause(exit)),
        Cut::PassedOver | Cut::Lifted(_) => format!("{name} was stopped"),
        Cut::CoreClosed => "Feresa was closed".into(),
        Cut::Updated => "Feresa was updated".into(),
    }
}

pub(super) fn why_let_go(name: &str) -> String {
    format!("Feresa ended {name}, which had been idle for hours")
}

const WAKE_UP: &str = "A wake-up";

/// A wake-up among what ends with the agent.
pub(super) fn wake_up(it: &WakeUp) -> String {
    let minutes = (it.at_ms - now_ms()).max(0) / 60_000;
    format!("{WAKE_UP} due in {minutes} min, to: {}", it.prompt)
}

/// What the agent is told of the background work that was `lost`.
pub(super) fn cut_off(why: &str, lost: &[String]) -> String {
    // Claude Code may bring them back with the conversation.
    let again = match lost.iter().any(|name| name.starts_with(WAKE_UP)) {
        true => " Look at CronList before you set a wake-up again, as it may still be there.",
        false => "",
    };
    let lost: Vec<_> = lost.iter().map(|name| format!("- {name}")).collect();
    let lost = lost.join("\n");
    format!(
        "[From Feresa] {why} while this still ran in the background, so it was cut off and gives no result:\n{lost}\n\nIf your work waits for it, start it again and carry on. If nothing does, as with a server or a watcher, leave it off and say so in one line.{again}"
    )
}

pub(super) fn cut_off_again(why: &str, lost: &[String]) -> String {
    format!(
        "{why} and cut off what still ran in the background: {}. That has happened several times in a row, so this chat waits for your next message.",
        lost.join(", ")
    )
}

pub(super) fn gave_up(name: &str, turn: bool, times: u32, exit: Option<&Exit>) -> String {
    let cause = cause(exit);
    if turn {
        format!(
            "{name} stopped in the middle of its answer {times} times in a row ({cause}). Press Retry to carry on from where it stopped."
        )
    } else {
        format!(
            "{name} stopped {times} times in a row before it started on your message ({cause}). {RETRY}"
        )
    }
}

/// One let go of earlier, or that would not end when it was told to.
pub(super) fn earlier_agent_alive() -> String {
    "The agent this chat had before has not ended yet, so a new one was not started. Try again in a moment.".into()
}

pub(super) fn updating_claude(to: &str) -> String {
    format!("Updating Claude Code to {to} first, so this chat has the newest models.")
}

pub(super) fn still_updating_claude() -> String {
    "Claude Code is still updating, so this chat starts on the version it has and moves to the new one once it is quiet.".into()
}

pub(super) fn claude_update_failed(reason: &str) -> String {
    match quote(reason) {
        Some(reason) => format!(
            "Claude Code did not update, so this chat starts on the version it has. It said: {reason}."
        ),
        None => "Claude Code did not update, so this chat starts on the version it has.".into(),
    }
}

pub(super) fn retrying(name: &str) -> String {
    format!("Starting {name} again to carry on from where it stopped.")
}

pub(super) fn not_taken(name: &str) -> String {
    format!("{name} started but did not take your message. {RETRY}")
}

pub(super) fn not_answered(name: &str) -> String {
    format!("{name} stopped before it answered your message, and may have done part of it. {RETRY}")
}

pub(super) fn image_missing() -> String {
    "An image from this message is missing; sent the text without it.".to_owned()
}

fn cause(exit: Option<&Exit>) -> String {
    let Some(exit) = exit else {
        return "it stopped without saying why".into();
    };
    let how = match exit.code {
        Some(code) => format!("it closed with code {code}"),
        None => "it was ended".into(),
    };
    match quote(&exit.stderr_tail) {
        Some(line) => format!("{how}: {line}"),
        None => how,
    }
}

/// The last line of the agent's error output that says something: not a stack frame, not about
/// the account's organisation, with email addresses taken out.
fn quote(stderr: &str) -> Option<String> {
    let line = stderr.lines().map(str::trim).rfind(|line| {
        let lower = line.to_lowercase();
        !line.is_empty()
            && !is_frame(line)
            && !lower.contains("organization")
            && !lower.contains("organisation")
    })?;
    let line: Vec<&str> = line
        .split_whitespace()
        .map(|word| if is_email(word) { "(hidden)" } else { word })
        .collect();
    Some(cut(&line.join(" ")))
}

fn is_email(word: &str) -> bool {
    word.split_once('@')
        .is_some_and(|(name, host)| !name.is_empty() && host.contains('.'))
}

fn cut(text: &str) -> String {
    let text = text.trim_end_matches('.');
    if text.chars().count() <= QUOTE_CHARS {
        return text.to_owned();
    }
    let kept: String = text.chars().take(QUOTE_CHARS).collect();
    format!("{}…", kept.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exit(code: i32, stderr: &str) -> Exit {
        Exit {
            code: Some(code),
            stderr_tail: stderr.into(),
        }
    }

    #[test]
    fn the_cause_quotes_one_short_line_without_addresses() {
        let said =
            "Welcome back a.b@example.co.uk\nError: disk is full\n    at write (node:fs:1:1)\n";
        assert_eq!(
            cause(Some(&exit(2, said))),
            "it closed with code 2: Error: disk is full"
        );
        assert_eq!(
            cause(Some(&exit(1, "denied for kai@example.com today"))),
            "it closed with code 1: denied for (hidden) today"
        );
        assert_eq!(
            cause(Some(&exit(1, "Error\nOrganization: Example Ltd\n"))),
            "it closed with code 1: Error"
        );
        let long = "x".repeat(500);
        let quoted = cause(Some(&exit(1, &long)));
        assert!(quoted.chars().count() < 200, "{quoted}");
        assert!(quoted.ends_with('…'));
        assert_eq!(cause(Some(&exit(4, "  \n"))), "it closed with code 4");
        assert_eq!(cause(None), "it stopped without saying why");
    }

    #[test]
    fn a_sign_in_failure_is_recognised() {
        for said in [
            "Invalid API key · Please run /login",
            "OAuth token has expired",
            "Failed to authenticate. API Error: 401",
            "Not logged in",
        ] {
            assert!(is_signed_out(Some(&exit(1, said))), "{said}");
        }
        assert!(!is_signed_out(Some(&exit(1, "Error: disk is full"))));
        assert!(!is_signed_out(None));
        let framed = "Error: Not logged in\n    at main (cli.js:1:1)\n    at run (cli.js:2:2)\n    at go (cli.js:3:3)\n    at x (cli.js:4:4)\n";
        assert!(is_signed_out(Some(&exit(1, framed))));
    }

    #[test]
    fn only_whole_phrases_in_the_last_words_mean_signed_out() {
        for said in [
            "Error: the dialog in settings is broken",
            "Error: cannot design in this folder",
            "Error: fetching https://example.com/login failed",
            "Please sign in to GitHub to use its tools\nloading\nstill loading\nError: disk is full",
            "No conversation found with session ID: 3f1c2b7e-0000-4000-8000-0123456789ab",
        ] {
            assert!(!is_signed_out(Some(&exit(1, said))), "{said}");
        }
    }

    #[test]
    fn a_failed_start_says_what_to_do() {
        let short = Path::new(r"C:\code\app");
        let gone = io::Error::from(io::ErrorKind::NotFound);
        assert!(cannot_start(AgentKind::Claude, short, &gone).contains("Install it again"));
        let long = format!(r"C:\code\{}", "deep\\".repeat(60));
        let refused = io::Error::from_raw_os_error(267);
        let text = cannot_start(AgentKind::Claude, Path::new(&long), &refused);
        assert!(text.contains("too long"), "{text}");
        let verbatim = Path::new(r"\\?\C:\code\app");
        assert!(cannot_start(AgentKind::Claude, verbatim, &refused).contains("too long"));
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        let text = cannot_start(AgentKind::Claude, short, &denied);
        assert!(text.contains("again"), "{text}");
    }

    #[test]
    fn a_missing_program_is_not_blamed_on_the_folder_and_length_counts_utf16() {
        let long = format!(r"C:\code\{}", "deep\\".repeat(60));
        let gone = io::Error::from(io::ErrorKind::NotFound);
        let text = cannot_start(AgentKind::Claude, Path::new(&long), &gone);
        assert!(text.contains("Install it again"), "{text}");
        // 128 UTF-16 units, but 288 bytes.
        let wide = format!(r"C:\code\{}", "日本\\".repeat(40));
        let refused = io::Error::from_raw_os_error(267);
        let text = cannot_start(AgentKind::Claude, Path::new(&wide), &refused);
        assert!(!text.contains("too long"), "{text}");
    }
}
