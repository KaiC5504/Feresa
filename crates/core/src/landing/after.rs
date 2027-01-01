//! The command a project runs after a merge. The owner sets or approves it; a chat can only
//! suggest one. It runs once for all that was merged meanwhile, as only the newest build counts.

use std::path::Path;
use std::sync::Arc;

use feresa_protocol::{
    AfterMerge, AfterMergeDecideParams, AfterMergeProposeParams, AfterMergeState, NoticeKind,
    OnAfterMergeChanged, Project, ProjectId, RpcError, SessionId,
};
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::{Finishing, check, millis, tell};
use crate::router::{bad_request, conflict, not_found, refuse};
use crate::runs::Shell;
use crate::store::landings::{self as store, Kept, Step};
use crate::store::{now_ms, projects, threads};
use crate::{Core, lock, start_settings};

const LONGEST_COMMAND: usize = 2000;
const LONGEST_WHY: usize = 300;
/// How much of the output is kept in its file, and how much a chat is told.
const KEPT_BYTES: usize = 1 << 20;
const TOLD_CHARS: usize = 3000;

pub(crate) async fn propose(
    core: &Core,
    params: AfterMergeProposeParams,
) -> Result<AfterMerge, RpcError> {
    let command = checked(&params.command)?.ok_or_else(|| bad_request("The command is empty."))?;
    let why = params.why.trim().to_owned();
    if why.is_empty() || why.contains('\n') || why.chars().count() > LONGEST_WHY {
        return Err(bad_request(format!(
            "Say in why, in one line of at most {LONGEST_WHY} characters, what the command does and why it is needed or changed."
        )));
    }
    let thread = core.chat(&params.thread_id).await?;
    let session = core.session(&thread.session_id).await?;
    let project = core.project(&session.project_id).await?;
    if project.github.is_none() {
        return Err(conflict(
            "This project has no GitHub repository, so Feresa merges nothing in it.",
        ));
    }
    core.change(move |db, out| {
        let before = start_settings::get(db, &project.id)?.after_merge;
        if before.as_ref() == Some(&command) {
            return Err(refuse(conflict("That already runs after a merge here.")));
        }
        for mut older in store::open_suggestions(db, &project.id)? {
            older.state = AfterMergeState::Replaced;
            older.before = None;
            store::save_suggestion(db, &mut older)?;
            out.broadcast::<OnAfterMergeChanged>(&older);
        }
        let mut made = AfterMerge {
            id: store::new_suggestion_id()?,
            revision: 0,
            thread_id: params.thread_id,
            project_id: project.id,
            project: project.name,
            command,
            why,
            before,
            state: AfterMergeState::Open,
        };
        store::save_suggestion(db, &mut made)?;
        Ok(made)
    })
    .await
}

/// `None` for an empty one.
pub(crate) fn checked(command: &str) -> Result<Option<String>, RpcError> {
    let command = command.replace("\r\n", "\n").trim().to_owned();
    if command.chars().count() > LONGEST_COMMAND || command.contains('\0') {
        return Err(bad_request(format!(
            "The command after a merge can have at most {LONGEST_COMMAND} characters. Put more into a script in the project."
        )));
    }
    Ok((!command.is_empty()).then_some(command))
}

fn gone() -> RpcError {
    not_found("This card is no longer kept.")
}

pub(crate) async fn get(core: &Core, id: String) -> Result<AfterMerge, RpcError> {
    core.db(move |db| {
        let mut found = store::suggestion(db, &id)?.ok_or_else(|| refuse(gone()))?;
        // The owner may have changed it since.
        if found.state == AfterMergeState::Open {
            found.before = start_settings::get(db, &found.project_id)?.after_merge;
        }
        Ok(found)
    })
    .await
}

pub(crate) async fn is_open(core: &Core, id: String) -> Result<bool, RpcError> {
    let found = core.db(move |db| store::suggestion(db, &id)).await?;
    Ok(found.is_some_and(|it| it.state == AfterMergeState::Open))
}

pub(crate) async fn decide(
    core: &Core,
    params: AfterMergeDecideParams,
) -> Result<AfterMerge, RpcError> {
    core.change(move |db, out| {
        let tx = db.transaction()?;
        let mut it = store::suggestion(&tx, &params.id)?.ok_or_else(|| refuse(gone()))?;
        if it.state != AfterMergeState::Open {
            return Err(refuse(conflict("This card is closed.")));
        }
        it.before = None;
        it.state = match params.approve {
            true => AfterMergeState::Approved,
            false => AfterMergeState::Declined,
        };
        if params.approve {
            let mut settings = start_settings::get(&tx, &it.project_id)?;
            settings.after_merge = Some(it.command.clone());
            start_settings::set(&tx, &it.project_id, &settings)?;
        }
        store::save_suggestion(&tx, &mut it)?;
        tx.commit()?;
        out.broadcast::<OnAfterMergeChanged>(&it);
        Ok(it)
    })
    .await
}

/// Starts each project's command that is due and does not run yet.
pub(super) fn start_due(core: &Arc<Core>, all: &[Kept], commands: &mut JoinSet<()>) {
    let mut due: Vec<(ProjectId, i64)> = Vec::new();
    for kept in all {
        if let Step::Merged { at_ms } = kept.step
            && !due.iter().any(|(project, _)| *project == kept.project)
        {
            due.push((kept.project.clone(), at_ms));
        }
    }
    for (project, since_ms) in due {
        let more_to_come = all.iter().any(|it| it.waits() && it.project == project);
        if more_to_come && now_ms() - since_ms < millis(core.config.landing.gather) {
            continue;
        }
        if !lock(&core.landings.running).insert(project.clone()) {
            continue;
        }
        let its = |it: &&Kept| !it.waits() && it.project == project;
        let ids: Vec<i64> = all.iter().filter(its).map(|it| it.id).collect();
        let runs = Runs {
            core: core.clone(),
            project,
        };
        commands.spawn(async move {
            if let Err(err) = runs.it(ids).await {
                tracing::error!("what follows a merge failed: {err:#}");
            }
        });
    }
}

/// A project's command while it runs.
struct Runs {
    core: Arc<Core>,
    project: ProjectId,
}

impl Drop for Runs {
    fn drop(&mut self) {
        lock(&self.core.landings.running).remove(&self.project);
        // What was merged meanwhile is next.
        self.core.landings.changed.notify_one();
    }
}

impl Runs {
    /// Runs it for all of `merged`, which stay kept until it has ended: a core that stops before
    /// leaves them to the next one.
    async fn it(&self, mut ids: Vec<i64>) -> anyhow::Result<()> {
        let core = &self.core;
        let id = self.project.clone();
        let read = core.store.call(move |db| {
            let command = start_settings::get(db, &id)?.after_merge;
            let found = projects::get(db, &id)?.zip(command);
            // The run before may have ended only now, and been for these.
            let mut merged = store::list(db)?;
            merged.retain(|kept| ids.contains(&kept.id));
            Ok((found, merged))
        });
        let (found, merged) = read.await?;
        if merged.is_empty() {
            return Ok(());
        }
        let ended = match &found {
            Some((project, command)) => Some(self.run(project, command).await),
            None => None,
        };
        let mut told = None;
        match ended {
            None => {}
            Some(Ok(took)) => {
                let text = format!("What runs after a merge is done ({took})");
                if let Some(newest) = merged.last() {
                    let say = core.threads.say(core, &newest.chat, NoticeKind::Info, text);
                    say.await;
                }
            }
            Some(Err(why)) => told = self.tell_one(&merged, &why).await,
        }
        // Held before the rows go, so that the sessions count as busy all the while.
        let checks: Vec<_> = merged.iter().map(|it| Finishing::of(core, it)).collect();
        ids = merged.iter().map(|kept| kept.id).collect();
        let forget = core.store.call(move |db| {
            // Claude may have finished a session while the command ran.
            let mut ended = store::list(db)?;
            ended.retain(|kept| ids.contains(&kept.id));
            for id in ids {
                store::remove(db, id)?;
            }
            Ok(ended)
        });
        let ended = forget.await?;
        for (at, kept) in ended.iter().enumerate() {
            let newer = ended[at + 1..].iter().any(|it| it.session == kept.session);
            // The one that looks into the failure finishes again after that.
            if !newer && told.as_ref() != Some(&kept.session) {
                check(core, kept).await;
            }
        }
        drop(checks);
        Ok(())
    }

    /// The chat merged last that can still be told. When all of them are gone, the project's
    /// newest chat shows it and its Claude is left alone.
    /// Answers the session that was told.
    async fn tell_one(&self, merged: &[Kept], why: &str) -> Option<SessionId> {
        for kept in merged.iter().rev() {
            match tell(&self.core, kept, why).await {
                Ok(()) => return Some(kept.session.clone()),
                Err(err) => tracing::warn!("a chat could not be told: {}", err.message),
            }
        }
        tracing::error!("no chat that was merged could be told: {why}");
        let id = self.project.clone();
        let newest = self.core.store.call(move |db| threads::newest_in(db, &id));
        if let Ok(Some(chat)) = newest.await {
            let text = why.replacen("the command", "The command", 1);
            let say = self
                .core
                .threads
                .say(&self.core, &chat, NoticeKind::Error, text);
            say.await;
        }
        None
    }

    /// How long it took, or what the chat is told of its failure.
    async fn run(&self, project: &Project, command: &str) -> Result<String, String> {
        let started = Instant::now();
        let mut printed = Vec::new();
        let limit = self.core.config.landing.command;
        let ended = tokio::time::timeout(limit, execute(project, command, &mut printed)).await;
        let log = self.core.config.data_dir.join("after-merge");
        let log = log.join(format!("{}.log", project.id.0));
        let text = String::from_utf8_lossy(&printed).into_owned();
        let how = match ended {
            Ok(Ok(0)) => None,
            Ok(Ok(code)) => Some(format!("ended with exit code {code}")),
            Ok(Err(err)) => Some(format!("did not run: {err:#}")),
            Err(_) => Some(format!(
                "was stopped, as it ran for {} minutes",
                limit.as_secs() / 60
            )),
        };
        let wrote = {
            let (log, text) = (log.clone(), text.clone());
            tokio::task::spawn_blocking(move || write(&log, &text)).await
        };
        if let Ok(Err(err)) = wrote {
            tracing::warn!("cannot write {}: {err}", log.display());
        }
        let Some(how) = how else {
            let took = started.elapsed().as_secs();
            return Ok(match took / 60 {
                0 => format!("{took}s"),
                minutes => format!("{minutes}m {}s", took % 60),
            });
        };
        Err(format!(
            "the command that runs after a merge in {} {how}.\n\nThe command:\n{command}\n\nThe end of what it printed, all of which is in {}:\n{}\n\nFind the cause. If this work is it, fix it and hand that over with merge_when_passed, which runs the command again. If the command itself is wrong, suggest another with propose_after_merge. Otherwise tell the owner. The session is not shown as safe to remove before you call finish_session again.",
            project.name,
            log.display(),
            tail(&text)
        ))
    }
}

async fn execute(project: &Project, command: &str, printed: &mut Vec<u8>) -> anyhow::Result<i32> {
    let mut shell = Shell::start(command, Path::new(&project.path), &std::env::temp_dir()).await?;
    while let Some((_, bytes)) = shell.next().await {
        printed.extend(bytes);
        if printed.len() > 2 * KEPT_BYTES {
            printed.drain(..printed.len() - KEPT_BYTES);
        }
    }
    Ok(shell.code().await?)
}

fn write(log: &Path, text: &str) -> std::io::Result<()> {
    if let Some(folder) = log.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(log, text)
}

fn tail(text: &str) -> &str {
    let text = text.trim_end();
    let from = text.char_indices().rev().nth(TOLD_CHARS - 1);
    from.map_or(text, |(at, _)| &text[at..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_output_is_told_by_its_end() {
        assert_eq!(tail("one\ntwo\n"), "one\ntwo");
        let long = format!("{}\u{e9}nd", "x".repeat(2 * TOLD_CHARS));
        assert_eq!(tail(&long).chars().count(), TOLD_CHARS);
        assert!(tail(&long).ends_with("\u{e9}nd"));
    }

    #[test]
    fn an_empty_command_is_none() {
        assert_eq!(checked(" \r\n").unwrap(), None);
        assert_eq!(checked("a\r\nb\n").unwrap().as_deref(), Some("a\nb"));
        assert!(checked(&"x".repeat(LONGEST_COMMAND + 1)).is_err());
    }
}
