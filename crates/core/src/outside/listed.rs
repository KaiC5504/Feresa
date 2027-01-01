//! Whose texts a command of GitHub CLI is about to print. GitHub is asked the same question for
//! nothing but the ids, and then who wrote those.

use std::path::Path;

use feresa_agents::driver::{HookAsk, HookPoint};
use feresa_protocol::{OutsideState, RpcError, SessionId};
use futures_util::future::{join_all, try_join_all};
use tokio::time::{Instant, timeout_at};

use serde::{Deserialize, Serialize};

use super::code::{LOOK_UP, call_of};
use super::signs;
use crate::Core;
use crate::github::{self, Written};
use crate::guard::Files;
use crate::store::{now_ms, outside as store};

/// Nobody can count on a stranger's text to come between the look and a command quicker than this.
const QUICK_MS: i64 = 3000;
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

/// Keeps what a stranger wrote of what the command is about to print, and the files it writes that
/// to. `prints_code` tells that it prints a stranger's code too.
pub(crate) async fn prints(
    core: &Core,
    id: &SessionId,
    prints: Vec<Prints>,
    files: Files,
    prints_code: bool,
    ask: &HookAsk,
    until: Instant,
) -> anyhow::Result<()> {
    let is_harmless = prints.is_empty() && !prints_code && !files.matters;
    if is_harmless {
        return Ok(());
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
    let since_ms = now_ms();
    read.extend(by_strangers(core, &listed, until).await);
    listed.retain(|it| !it.settled);
    let printing = store::Printing {
        since_ms,
        what: read,
        listed,
        files: files.written,
        copied: files.copied,
    };
    let (session, call) = (id.clone(), call_of(ask).to_owned());
    let keep = move |db: &mut rusqlite::Connection| {
        let tx = db.transaction()?;
        store::begins_printing(&tx, &session, &call, &printing)?;
        Ok(tx.commit()?)
    };
    core.store.call(keep).await
}

/// What a stranger wrote of what an ended command printed, `None` for a command that prints none.
/// A slow one is looked at again, as somebody can have written meanwhile. `goes_on` tells that
/// Claude Code no longer waits for it, and Feresa hears nothing of its end.
pub(super) async fn printed(
    core: &Core,
    id: &SessionId,
    call: &str,
    goes_on: bool,
) -> Option<Vec<String>> {
    let (session, its) = (id.clone(), call.to_owned());
    let kept = core
        .store
        .call(move |db| store::printing(db, &session, &its));
    let it = match kept.await {
        Ok(it) => it?,
        Err(err) => {
            tracing::error!(session = %id.0, "what a command printed is not known: {err:#}");
            return None;
        }
    };
    let (mut read, mut listed) = (it.what, it.listed);
    if goes_on {
        read.extend(listed.iter().map(Listed::running_on));
    } else {
        // A clock that was set back says nothing.
        let is_quick = (0..QUICK_MS).contains(&(now_ms() - it.since_ms));
        listed.retain(|it| it.again || !is_quick);
        read.extend(by_strangers(core, &listed, Instant::now() + LOOK_UP).await);
    }
    Some(read)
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
