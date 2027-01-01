//! The command a project runs after a merge. The owner sets or approves it; a chat can only
//! suggest one. It runs once for all that was merged meanwhile, as only the newest build counts.

use std::collections::HashSet;
use std::collections::hash_map::Entry;
use std::path::Path;
use std::sync::Arc;

use feresa_protocol::{
    AfterMerge, AfterMergeDecideParams, AfterMergeProposeParams, AfterMergeState, Empty, Landing,
    NoticeKind, OnAfterMergeChanged, Project, ProjectId, RpcError, SessionId,
};
use tokio::sync::oneshot;
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::{millis, show_now, tell};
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

/// A project's command from when it is due.
#[derive(Default)]
pub(super) struct Running {
    /// The sessions it runs for, and their pull requests. None before it has started.
    of: Vec<(SessionId, Option<u32>)>,
    /// Takes the session the owner stopped it in.
    stop: Option<oneshot::Sender<SessionId>>,
}

/// The command that runs for the session.
pub(super) fn runs_for(core: &Core, session: &SessionId) -> Option<Landing> {
    let running = lock(&core.landings.running);
    let mut of = running.values().flat_map(|it| it.of.iter().rev());
    let (_, pull) = of.find(|(of, _)| of == session)?;
    Some(Landing {
        session_id: session.clone(),
        pull: *pull,
        done: 0,
        total: 0,
        runs: true,
        trouble: None,
    })
}

/// From the owner, in one of the sessions it runs for.
pub(crate) fn stop(core: &Core, session: SessionId) -> Result<Empty, RpcError> {
    let mut running = lock(&core.landings.running);
    let is_its = |it: &&mut Running| it.of.iter().any(|(of, _)| *of == session);
    let stop = running.values_mut().find(is_its).map(|it| it.stop.take());
    match stop {
        // A second press finds it stopping already.
        Some(stop) => stop.map(|stop| stop.send(session)),
        None => return Err(conflict("What runs after the merge has ended already.")),
    };
    Ok(Empty {})
}

enum Ended {
    /// How long it took.
    Done(String),
    Stopped(SessionId),
    /// What the chat is told.
    Failed(String),
}

/// Starts each project's command that is due and does not run yet. What is `stuck` cannot be merged
/// for now, so no command waits for it.
pub(super) fn start_due(
    core: &Arc<Core>,
    all: &[Kept],
    stuck: &HashSet<i64>,
    commands: &mut JoinSet<()>,
) {
    let mut due: Vec<(ProjectId, i64)> = Vec::new();
    for kept in all {
        if let Step::Merged { at_ms } = kept.step
            && !due.iter().any(|(project, _)| *project == kept.project)
        {
            due.push((kept.project.clone(), at_ms));
        }
    }
    for (project, since_ms) in due {
        let comes = |it: &Kept| it.waits() && !stuck.contains(&it.id);
        let more_to_come = all.iter().any(|it| comes(it) && it.project == project);
        if more_to_come && now_ms() - since_ms < millis(core.config.landing.gather) {
            continue;
        }
        match lock(&core.landings.running).entry(project.clone()) {
            Entry::Occupied(_) => continue,
            Entry::Vacant(free) => free.insert(Running::default()),
        };
        let is_due = |it: &Kept| matches!(it.step, Step::Merged { .. });
        let its = |it: &&Kept| is_due(it) && it.project == project;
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
            Some((project, command)) => Some(self.seen(&merged, project, command).await),
            None => None,
        };
        let mut told = None;
        match ended {
            None => {}
            Some(Ended::Done(took)) => {
                let text = format!("What runs after a merge is done ({took})");
                if let Some(newest) = merged.last() {
                    let say = core.threads.say(core, &newest.chat, NoticeKind::Info, text);
                    say.await;
                }
            }
            Some(Ended::Stopped(session)) => {
                let its = merged.iter().rfind(|kept| kept.session == session);
                if let Some(kept) = its {
                    let text = "You stopped what runs after a merge before it had ended";
                    let say = core
                        .threads
                        .say(core, &kept.chat, NoticeKind::Info, text.into());
                    say.await;
                }
            }
            Some(Ended::Failed(why)) => told = self.tell_one(&merged, &why).await,
        }
        ids = merged.iter().map(|kept| kept.id).collect();
        let next = core.store.call(move |db| {
            let mut ended = store::list(db)?;
            ended.retain(|kept| ids.contains(&kept.id));
            for mut kept in ended {
                // The one that looks into the failure finishes again after that.
                if told.as_ref() == Some(&kept.session) {
                    store::remove(db, kept.id)?;
                } else {
                    kept.step = Step::Ended;
                    store::set(db, &kept)?;
                }
            }
            Ok(())
        });
        next.await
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

    /// Runs it while the sessions of `merged` show that it does.
    async fn seen(&self, merged: &[Kept], project: &Project, command: &str) -> Ended {
        let (stop, stopped) = oneshot::channel();
        let of = merged.iter().map(|kept| (kept.session.clone(), kept.pull));
        self.shows(of.collect(), Some(stop)).await;
        let ended = self.run(project, command, stopped).await;
        self.shows(Vec::new(), None).await;
        ended
    }

    async fn shows(
        &self,
        of: Vec<(SessionId, Option<u32>)>,
        stop: Option<oneshot::Sender<SessionId>>,
    ) {
        let mut sessions: Vec<SessionId> = of.iter().map(|(session, _)| session.clone()).collect();
        if let Some(it) = lock(&self.core.landings.running).get_mut(&self.project) {
            let before = std::mem::replace(it, Running { of, stop });
            sessions.extend(before.of.into_iter().map(|(session, _)| session));
        }
        for session in sessions {
            if let Err(err) = show_now(&self.core, &session).await {
                tracing::error!("showing what runs after a merge failed: {err:#}");
            }
        }
    }

    async fn run(
        &self,
        project: &Project,
        command: &str,
        stopped: oneshot::Receiver<SessionId>,
    ) -> Ended {
        let started = Instant::now();
        let mut printed = Vec::new();
        let limit = self.core.config.landing.command;
        let (ended, stopped) = {
            let run = tokio::time::timeout(limit, execute(project, command, &mut printed));
            tokio::select! {
                ended = run => (ended, None),
                Ok(session) = stopped => (Ok(Ok(0)), Some(session)),
            }
        };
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
        if let Some(session) = stopped {
            return Ended::Stopped(session);
        }
        let Some(how) = how else {
            let took = started.elapsed().as_secs();
            return Ended::Done(match took / 60 {
                0 => format!("{took}s"),
                minutes => format!("{minutes}m {}s", took % 60),
            });
        };
        Ended::Failed(format!(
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
