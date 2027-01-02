//! A held command is read by a separate Claude as soon as it is held, so that the owner gets to
//! know in plain words what they decide on.

use std::io;
use std::path::{Path, PathBuf};

use feresa_agents::driver::HookAsk;
use feresa_protocol::{HeldCheck, Item, ItemBody, SessionId, ToolKind, ToolResult, ToolStep};

use super::checker::{HeldOne, HeldQuestion, LONGEST, Named};
use super::{commits, github_page, read};
use crate::commands::Shell;
use crate::store::outside::{self as store, Pull};
use crate::{Core, git, github, guard};

/// What a chat knows of a command that waits for the owner.
pub(crate) struct Waiting {
    /// The commands of the call.
    pub asks: Vec<HookAsk>,
    pub why: String,
    /// The code of others they can run.
    pub code: Vec<Pull>,
    /// The owner's latest messages, the newest last.
    pub asked: Vec<String>,
    /// What the chat's own calls gave it of strangers' texts, the newest first.
    pub texts: Vec<String>,
    /// The calls of the session that gave it some, for those of its other chats.
    pub calls: Vec<String>,
}

/// What a separate Claude makes of the command, still `Reading` when Feresa closes before it said.
pub(crate) async fn check(core: &Core, id: &SessionId, waiting: Waiting) -> HeldCheck {
    let ask = question(core, id, waiting).await;
    let mut closed = core.outside_asking.closed.subscribe();
    let stop = Box::pin(async move {
        let _ = closed.wait_for(|closed| *closed).await;
    });
    match core.config.outside_advisor.check(ask, stop).await {
        Ok(opinion) => HeldCheck::Said {
            verdict: opinion.verdict,
            why: opinion.why,
        },
        Err(err) if err.kind() == io::ErrorKind::Interrupted => HeldCheck::Reading,
        Err(err) => {
            tracing::warn!(session = %id.0, "a held command was not checked: {err}");
            let problem = format!("{}.", super::advisor::said_by(&err));
            HeldCheck::Failed { problem }
        }
    }
}

async fn question(core: &Core, id: &SessionId, waiting: Waiting) -> HeldQuestion {
    let session = id.clone();
    let known = core
        .store
        .call(move |db| Ok((store::was_read(db, &session)?, waiting.calls)));
    let (named, calls) = known.await.unwrap_or_else(|err| {
        tracing::error!(session = %id.0, "what a session read is not known: {err:#}");
        Default::default()
    });
    let mut texts = waiting.texts;
    let session = id.clone();
    let others = core
        .store
        .call(move |db| crate::store::items::of_session(db, &session, &calls));
    match others.await {
        Ok(items) => texts.extend(items.iter().filter_map(given)),
        Err(err) => tracing::error!(session = %id.0, "a stranger's text is not known: {err:#}"),
    }
    let mut seen = std::collections::HashSet::new();
    texts.retain(|text| seen.insert(text.clone()));

    let folders = folders(core, id, &waiting.asks).await;
    let code = futures_util::future::join_all(waiting.code.iter().map(async |pull| {
        let changes = changes(core, &folders, pull).await;
        Named {
            name: pull.code_named(),
            text: changes.unwrap_or_else(|| unseen(pull)),
        }
    }));
    let (code, scripts) = tokio::join!(code, guard::scripts_run(core, id, &waiting.asks));
    let scripts = scripts.into_iter().map(|(name, text)| Named { name, text });
    let commands = waiting.asks.iter().map(|ask| HeldOne {
        command: text_of(ask, "command"),
        shell: match Shell::of(&ask.tool) {
            Shell::Bash => "Bash",
            Shell::PowerShell => "PowerShell",
        },
        folder: ask.cwd.to_string_lossy().into_owned(),
        purpose: text_of(ask, "description"),
    });
    HeldQuestion {
        commands: commands.collect(),
        why: waiting.why,
        asked: waiting.asked,
        scripts: scripts.collect(),
        code,
        named,
        texts,
    }
}

fn text_of(ask: &HookAsk, field: &str) -> String {
    ask.input[field].as_str().unwrap_or_default().to_owned()
}

/// Where the commands run, and the session's own folder.
async fn folders(core: &Core, id: &SessionId, asks: &[HookAsk]) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = asks.iter().map(|ask| ask.cwd.clone()).collect();
    if let Ok(session) = core.session(id).await {
        folders.push(session.workdir.into());
    }
    folders.dedup();
    folders
}

/// What somebody else's code changes beside the project's own, `None` when nobody can tell.
async fn changes(core: &Core, folders: &[PathBuf], pull: &Pull) -> Option<String> {
    for folder in folders {
        match changes_in(folder, pull).await {
            Ok(Some(changes)) => return Some(changes),
            Ok(None) => {}
            Err(err) => tracing::warn!("what a stranger's code changes is not known: {err:#}"),
        }
    }
    if pull.number == 0 || pull.repo.is_empty() {
        return None;
    }
    // Never the pull request as it is now, which can have changed since its code came here.
    let mut all = String::new();
    for head in pull.head.split(' ').filter(|head| !head.is_empty()) {
        match github::diff_at(core, &pull.repo, head).await {
            Ok(changes) if !changes.trim().is_empty() => all.push_str(&changes),
            Ok(_) => return None,
            Err(err) => {
                tracing::warn!("GitHub gave no diff of a commit: {}", err.message);
                return None;
            }
        }
    }
    (!all.is_empty()).then_some(all)
}

async fn changes_in(folder: &Path, pull: &Pull) -> anyhow::Result<Option<String>> {
    let Some(base) = commits::base(folder).await? else {
        return Ok(None);
    };
    let mut all = String::new();
    for head in pull.head.split(' ').filter(|head| !head.is_empty()) {
        let Some(head) = commits::commit(folder, head).await? else {
            return Ok(None);
        };
        let range = format!("{base}...{head}");
        // A repository can name programs of its own that show its files, and files that Git then
        // calls binary and leaves out. What is cut off is at least named.
        let args = [
            "diff",
            "--patch-with-stat",
            "--stat=200",
            "--text",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            &range,
        ];
        let (diff, is_cut) = git::run_up_to(folder, &args, LONGEST).await?;
        all.push_str(&String::from_utf8_lossy(&diff));
        if is_cut {
            all.push_str(" […cut]\n");
        }
    }
    Ok((!all.is_empty()).then_some(all))
}

fn unseen(pull: &Pull) -> String {
    let files = pull.files.as_deref().unwrap_or_default();
    match files.is_empty() {
        true => "What it changes could not be looked up.".into(),
        false => format!(
            "What it changes could not be looked up, only that these files that run by themselves are among it: {}",
            files.join(", ")
        ),
    }
}

/// The text a step gave the agent.
pub(crate) fn given(item: &Item) -> Option<String> {
    let ItemBody::ToolStep(step) = &item.body else {
        return None;
    };
    let text = match step.result.as_ref()? {
        ToolResult::Text { text, .. } => text,
        ToolResult::Command { output, .. } => output,
        ToolResult::Error { message } => message,
        ToolResult::Diff { .. } => return None,
    };
    (!text.trim().is_empty()).then(|| text.clone())
}

/// Whether the step is one of Feresa's own tools that gave a stranger's text, which goes by no call.
pub(crate) fn is_strangers(step: &ToolStep) -> bool {
    if step.kind != ToolKind::Mcp {
        return false;
    }
    let is_page = step.input["url"]
        .as_str()
        .is_some_and(|url| github_page(url).is_some());
    let is_read =
        matches!(&step.result, Some(ToolResult::Text { text, .. }) if text.contains(read::ALLOWED));
    is_page || is_read
}
