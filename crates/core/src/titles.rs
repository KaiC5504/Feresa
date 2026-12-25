//! Claude's short title for a chat, asked for once after its first message. The cut first
//! message shows until it answers, and a chat or session renamed meanwhile keeps its name.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use feresa_agents::Install;
use feresa_agents::claude::oneshot::{self, OneShot, System};
use feresa_protocol::{OnSessionChanged, OnThreadChanged, Session, SessionId, ThreadId};
use futures_util::future::BoxFuture;

use crate::Core;
use crate::store::{sessions, threads};

pub(crate) const MAX_CALLS: usize = 2;
const PROMPT_CHARS: usize = 2000;
const MAX_WORDS: usize = 2;
/// An answer longer than this is a sentence rather than a title, so it is not shortened to one.
const MAX_ANSWER_WORDS: usize = 5;
/// Dropped first from an answer that is too long.
const SMALL_WORDS: [&str; 12] = [
    "a", "an", "and", "at", "for", "from", "in", "of", "on", "the", "to", "with",
];
const ITEM_WORDS: [&str; 7] = [
    "issue", "issues", "pr", "prs", "pull", "request", "requests",
];
const MAX_CHARS: usize = 48;

const MODEL: &str = "haiku";
const TIMEOUT: Duration = Duration::from_secs(30);
const SYSTEM: &str = "Name the chat that starts with the user's message. Reply with a title of one or two words and nothing else. A rough description is enough, such as Label Filter. Leave out issue and pull request numbers.";

pub trait Titler: Send + Sync {
    /// The model's raw answer for a chat starting with `text`.
    fn title(&self, text: String) -> BoxFuture<'static, io::Result<String>>;
}

/// Asks the installed `claude` on the owner's own login.
pub struct ClaudeTitler {
    pub install: Install,
    /// An empty folder, so the call picks up no project's files or settings.
    pub cwd: PathBuf,
}

impl Titler for ClaudeTitler {
    fn title(&self, text: String) -> BoxFuture<'static, io::Result<String>> {
        let install = self.install.clone();
        let opts = OneShot {
            model: Some(MODEL.into()),
            effort: None,
            system: System::Replace(SYSTEM.into()),
            tools: Vec::new(),
            cwd: self.cwd.clone(),
            folders: Vec::new(),
            timeout: TIMEOUT,
        };
        Box::pin(async move { oneshot::ask(&install, &text, &opts).await })
    }
}

/// Refuses at once; the default, so a core that was given no titler makes no model call and
/// holds no call slot.
pub struct NoTitler;

impl Titler for NoTitler {
    fn title(&self, _: String) -> BoxFuture<'static, io::Result<String>> {
        Box::pin(std::future::ready(Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this core has no titler",
        ))))
    }
}

/// The title in a model's answer, or `None` when the answer is not a short title.
pub fn clean_title(raw: &str) -> Option<String> {
    let line = raw.lines().map(str::trim).find(|line| !line.is_empty())?;
    let quote = |c| {
        matches!(
            c,
            '"' | '\'' | '`' | '\u{201C}' | '\u{201D}' | '\u{2018}' | '\u{2019}'
        )
    };
    let line = line
        .trim_start_matches(quote)
        .trim_end_matches(|c| quote(c) || matches!(c, '.' | '!' | '?' | ':'));
    let words: Vec<&str> = line.split_whitespace().collect();
    if words.len() > MAX_ANSWER_WORDS {
        return None;
    }
    let title = shortened(words).join(" ");
    (!title.is_empty() && title.chars().count() <= MAX_CHARS).then_some(title)
}

/// The first words that say something: what names an issue or pull request by its number goes,
/// then the small words of an answer that was too long.
fn shortened(words: Vec<&str>) -> Vec<&str> {
    let bare = |word: &str| {
        word.trim_matches(|c: char| !c.is_alphanumeric())
            .to_ascii_lowercase()
    };
    let is_number = |word: &str| {
        let word = bare(word);
        !word.is_empty() && word.chars().all(|c| c.is_ascii_digit())
    };
    let is_item = |word: &str| ITEM_WORDS.contains(&bare(word).as_str());
    let names_item = words
        .windows(2)
        .any(|pair| is_item(pair[0]) && is_number(pair[1]));
    let too_long = words.len() > MAX_WORDS;
    let mut kept = without(words, |word| {
        is_number(word) && (names_item || word.contains('#')) || names_item && is_item(word)
    });
    if too_long {
        kept = without(kept, |word| {
            let word = bare(word);
            word.is_empty() || SMALL_WORDS.contains(&word.as_str())
        });
    }
    kept.truncate(MAX_WORDS);
    if let Some(last) = kept.last_mut() {
        *last = last.trim_end_matches([',', ';', ':']);
    }
    kept
}

/// The words that are not `dropped`, or all of them when none would be left.
fn without(words: Vec<&str>, dropped: impl Fn(&str) -> bool) -> Vec<&str> {
    let kept: Vec<&str> = words
        .iter()
        .copied()
        .filter(|word| !dropped(word))
        .collect();
    if kept.is_empty() { words } else { kept }
}

/// What a slash command was given, or the whole message when it is no command or was given nothing.
pub(crate) fn without_command(text: &str) -> &str {
    match text.split_once(char::is_whitespace) {
        Some((command, given)) if command.starts_with('/') && !given.trim().is_empty() => given,
        _ => text,
    }
}

/// Asks for a title in the background for a chat just named `cut` after its first message;
/// `session` is its session when that was named `cut` along with it.
pub(crate) fn start(
    core: &Arc<Core>,
    thread: ThreadId,
    session: Option<SessionId>,
    cut: String,
    text: &str,
) {
    let prompt: String = text.chars().take(PROMPT_CHARS).collect();
    let titler = core.config.titler.clone();
    let calls = core.title_calls.clone();
    // Weak while the call runs, so a core that stops meanwhile is not kept alive by it.
    let core = Arc::downgrade(core);
    tokio::spawn(async move {
        let Ok(_permit) = calls.acquire_owned().await else {
            return;
        };
        let answer = titler.title(prompt).await;
        let Some(core) = core.upgrade() else {
            return;
        };
        let title = match answer {
            Ok(raw) => match clean_title(&raw) {
                Some(title) => title,
                None => {
                    tracing::info!(thread = %thread.0, "Claude's answer was not a short title");
                    return;
                }
            },
            Err(err) => {
                tracing::info!(thread = %thread.0, "no title from Claude: {err}");
                return;
            }
        };
        let id = thread.clone();
        let saved = core
            .commit(move |db, out| {
                let Some(thread) = threads::get(db, &id)? else {
                    return Ok(None);
                };
                // Elsewhere, or on its way, it keeps the title it is packed with.
                if !sessions::runs_here(db, &thread.session_id)? {
                    return Ok(None);
                }
                if let Some(thread) = threads::retitle_if(db, &id, &cut, &title)? {
                    out.broadcast::<OnThreadChanged>(&thread);
                }
                let Some(session) = session else {
                    return Ok(None);
                };
                let session = sessions::retitle_if(db, &session, &cut, &title)?;
                if let Some(session) = &session {
                    out.broadcast::<OnSessionChanged>(session);
                }
                Ok(session)
            })
            .await;
        match saved {
            Ok(Some(session)) => session_retitled(&core, &session).await,
            Ok(None) => {}
            Err(err) => {
                tracing::error!(thread = %thread.0, "saving Claude's title failed: {err:#}")
            }
        }
    });
}

pub(crate) async fn session_retitled(core: &Arc<Core>, session: &Session) {
    crate::handlers::sessions::follow_title(core, session).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn no_titler_refuses_at_once() {
        assert!(NoTitler.title("Fix the login bug".into()).await.is_err());
    }

    #[test]
    fn quotes_and_the_closing_full_stop_go() {
        assert_eq!(clean_title("\"Login Bug.\"").as_deref(), Some("Login Bug"));
    }

    #[test]
    fn a_full_stop_outside_the_quotes_goes_too() {
        assert_eq!(clean_title("\"Login Bug\".").as_deref(), Some("Login Bug"));
    }

    #[test]
    fn the_first_line_is_the_title_with_its_spaces_collapsed() {
        assert_eq!(
            clean_title("\n  `Flaky   Test`  \nBecause it fails").as_deref(),
            Some("Flaky Test")
        );
    }

    #[test]
    fn a_longer_answer_is_shortened_to_two_words() {
        for (answer, title) in [
            ("Fix Login Bug", "Fix Login"),
            ("Issue 132 Filter Fix", "Filter Fix"),
            ("Label Filter for #132", "Label Filter"),
            ("PR #12: Label Filter", "Label Filter"),
            ("Filter, Sort and Search", "Filter, Sort"),
            ("The name of the tab", "name tab"),
            ("Page 404 Fix", "Page 404"),
            ("Labels, Lists, Tabs", "Labels, Lists"),
            ("In on at", "In on"),
            ("Pull Request 12 Review", "Review"),
            ("Issues 12 and 13 Filter", "Filter"),
            ("Pull Request Marks", "Pull Request"),
            ("Filter #132", "Filter"),
            ("Issue 132", "Issue 132"),
            ("Sign in", "Sign in"),
        ] {
            assert_eq!(clean_title(answer).as_deref(), Some(title), "{answer}");
        }
    }

    #[test]
    fn a_sentence_is_not_a_title() {
        assert_eq!(clean_title("One two three four five six"), None);
    }

    #[test]
    fn an_empty_answer_is_not_a_title() {
        assert_eq!(clean_title(""), None);
        assert_eq!(clean_title(" \n\"\"\n"), None);
    }

    #[test]
    fn a_title_over_48_characters_is_not_one() {
        assert_eq!(clean_title(&"x".repeat(49)), None);
        assert_eq!(clean_title(&"x".repeat(48)), Some("x".repeat(48)));
    }

    #[test]
    fn a_title_without_spaces_in_another_script_is_kept() {
        assert_eq!(clean_title("修复登录").as_deref(), Some("修复登录"));
    }
}
