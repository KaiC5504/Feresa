//! Whose texts a command of GitHub CLI is about to print. GitHub is asked the same question for
//! nothing but the ids, and then who wrote those.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use feresa_agents::driver::{HookAsk, HookPoint};
use feresa_protocol::{OutsideState, RpcError, SessionId};
use futures_util::future::{join_all, try_join_all};
use tokio::time::{Instant, timeout_at};

use super::{signs, was_read};
use crate::Core;
use crate::github::{self, Written};

/// Claude Code waits 30 s for a word on a command.
const LOOK_UP: Duration = Duration::from_secs(14);
/// Nobody can count on a stranger's text to come between the look and a command quicker than this.
const QUICK: Duration = Duration::from_secs(3);
/// A command that was cut off never tells of its end.
const FORGOTTEN: Duration = Duration::from_secs(60 * 60);
const MOST_IDS: usize = 1000;
/// For one call, each with a GitHub CLI of its own.
const MOST_LOOK_UPS: usize = 10;
/// How many texts of one list are named to the owner.
const MOST_NAMED: usize = 3;

/// What a command prints that people wrote on GitHub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Prints {
    /// In words for the owner. Nobody looks up whose it is, so it counts as a stranger's.
    Unknown(String),
    Listed(Listed),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Listed {
    /// For GitHub CLI, which answers them with ids.
    pub args: Vec<String>,
    /// The folder whose repository it is, when `args` do not name one.
    pub folder: Option<String>,
    /// In words for the owner, for when GitHub cannot say whose it is.
    pub what: String,
    /// With the descriptions, and not only the titles.
    pub whole: bool,
    /// With the comments and reviews.
    pub comments: bool,
    /// Whoever wrote what it prints stays the same, as for one item by its number.
    pub settled: bool,
    /// The command itself can change what it lists, so a quick one is looked at again too.
    pub again: bool,
}

impl Listed {
    fn running_on(&self) -> String {
        format!("{}, in a command that runs on", self.what)
    }
}

/// The lists that commands still at work print, by the command's call.
#[derive(Default)]
pub(crate) struct Printing(Mutex<HashMap<String, (Instant, Vec<Listed>)>>);

impl Printing {
    fn begin(&self, call: &str, listed: Vec<Listed>) {
        let mut printing = self.0.lock().unwrap();
        printing.retain(|_, (since, _)| since.elapsed() < FORGOTTEN);
        printing.insert(call.to_owned(), (Instant::now(), listed));
    }

    fn take(&self, call: &str) -> Vec<Listed> {
        let ended = self.0.lock().unwrap().remove(call);
        ended.map(|(_, listed)| listed).unwrap_or_default()
    }

    /// What to look at again.
    fn end(&self, call: &str) -> Vec<Listed> {
        let ended = self.0.lock().unwrap().remove(call);
        let Some((since, mut listed)) = ended else {
            return Vec::new();
        };
        let is_slow = since.elapsed() >= QUICK;
        listed.retain(|it| is_slow || it.again);
        listed
    }
}

fn call_of(ask: &HookAsk) -> &str {
    ask.call.as_deref().unwrap_or(&ask.id)
}

/// Keeps what a stranger wrote of what the command is about to print.
pub(crate) async fn prints(
    core: &Core,
    id: &SessionId,
    prints: Vec<Prints>,
    ask: &HookAsk,
    until: Instant,
) {
    if prints.is_empty() {
        return;
    }
    // Feresa hears of no end of these, and somebody can write while they run.
    let runs_on = ask.tool == "Monitor"
        || ask.point == HookPoint::BeforeOther
        || ask.input["run_in_background"] == true;
    let (mut read, mut listed) = (Vec::new(), Vec::new());
    for it in prints {
        match it {
            Prints::Unknown(what) => read.push(what),
            Prints::Listed(it) if runs_on && !it.settled => read.push(it.running_on()),
            Prints::Listed(it) if listed.len() == MOST_LOOK_UPS => {
                read.push(format!("{}, among more than Feresa looks up", it.what));
            }
            Prints::Listed(it) => listed.push(it),
        }
    }
    read.extend(by_strangers(core, &listed, until).await);
    if !read.is_empty() {
        was_read(core, id, read).await;
    }
    listed.retain(|it| !it.settled);
    if !listed.is_empty() {
        core.outside_printing.begin(call_of(ask), listed);
    }
}

/// Looks again at what a slow command listed, as somebody can have written meanwhile. `goes_on`
/// tells that Claude Code no longer waits for the command, whose end Feresa hears nothing of.
pub(crate) async fn printed(core: &Core, id: &SessionId, ask: &HookAsk, goes_on: bool) {
    let read = match goes_on {
        true => {
            let listed = core.outside_printing.take(call_of(ask));
            listed.iter().map(Listed::running_on).collect()
        }
        false => {
            let listed = core.outside_printing.end(call_of(ask));
            by_strangers(core, &listed, Instant::now() + LOOK_UP).await
        }
    };
    if !read.is_empty() {
        was_read(core, id, read).await;
    }
}

async fn by_strangers(core: &Core, listed: &[Listed], until: Instant) -> Vec<String> {
    let each = listed.iter().map(async |it| {
        let found = match timeout_at(until, written(core, it)).await {
            Ok(Ok(found)) => found,
            Ok(Err(err)) => {
                tracing::warn!("whose {} are is not known: {}", it.what, err.message);
                return vec![format!("{}, as GitHub did not say whose they are", it.what)];
            }
            Err(_) => {
                return vec![format!(
                    "{}, as GitHub did not say in time whose they are",
                    it.what
                )];
            }
        };
        let theirs: Vec<&Written> = found.iter().filter(|one| is_theirs(one)).collect();
        let mut names: Vec<String> = theirs.iter().take(MOST_NAMED).map(|it| named(it)).collect();
        if theirs.len() > MOST_NAMED {
            names.push(format!("{} more in {}", theirs.len() - MOST_NAMED, it.what));
        }
        names
    });
    join_all(each).await.concat()
}

/// The repository's own workflows can quote a stranger.
fn is_theirs(it: &Written) -> bool {
    match it.by {
        None => false,
        Some(OutsideState::Allowed) => !signs::look(&it.text, &it.repo).signs.is_empty(),
        Some(OutsideState::Waiting) => true,
    }
}

fn named(it: &Written) -> String {
    let item = super::item(it.kind, it.number, &it.repo);
    match it.is_comment {
        true => format!("a comment by {} on {item}", it.author),
        false => format!("{item}, by {}", it.author),
    }
}

async fn written(core: &Core, listed: &Listed) -> Result<Vec<Written>, RpcError> {
    let folder = listed.folder.as_deref().map(Path::new);
    let ids = github::listed_ids(core, folder, listed.args.clone()).await?;
    if ids.len() > MOST_IDS {
        return Err(crate::router::unavailable("The list is too long."));
    }
    let parts = ids.chunks(github::IDS_AT_ONCE);
    let parts = parts.map(|ids| github::written(core, ids, listed.whole, listed.comments));
    Ok(try_join_all(parts).await?.concat())
}
