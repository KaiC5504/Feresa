//! What a project runs after a merge: its own command, and the install of its iPhone app, which
//! `install` does. The owner sets or approves both; a chat can only suggest one. Each runs once for
//! all that was merged meanwhile, as only the newest build counts.

use std::collections::HashSet;
use std::collections::hash_map::Entry;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use feresa_protocol::{
    AfterMerge, AfterMergeDecideParams, AfterMergeProposeParams, AfterMergeState, AfterMergeStep,
    AppInstall, Empty, Landing, NoticeKind, OnAfterMergeChanged, Project, ProjectId, RpcError,
    SessionId,
};
use rusqlite::Connection;
use tokio::sync::oneshot;
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::{install, millis, show_now, shown_after, tell};
use crate::router::{bad_request, conflict, not_found, refuse};
use crate::runs::Shell;
use crate::store::landings::{self as store, Job, Kept, Step};
use crate::store::{now_ms, projects, threads};
use crate::{Core, lock, start_settings};

const LONGEST_COMMAND: usize = 2000;
const LONGEST_WHY: usize = 300;
const MOST_PATHS: usize = 50;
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
    let app_paths = params.app_paths.map(|paths| checked_paths(&paths));
    let app_paths = app_paths.transpose()?;
    let thread = core.chat(&params.thread_id).await?;
    let session = core.session(&thread.session_id).await?;
    let project = core.project(&session.project_id).await?;
    if project.github.is_none() {
        return Err(conflict(
            "This project has no GitHub repository, so Feresa merges nothing in it.",
        ));
    }
    core.change(move |db, out| {
        let (before, app_paths_before) = before(db, &project.id, app_paths.is_some())?;
        if before.as_ref() == Some(&command) && app_paths_before == app_paths {
            return Err(refuse(conflict("That already runs after a merge here.")));
        }
        let mut older = store::open_suggestions(db, &project.id)?;
        older.retain(|older| older.app_paths.is_some() == app_paths.is_some());
        for mut older in older {
            older.state = AfterMergeState::Replaced;
            (older.before, older.app_paths_before) = (None, None);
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
            app_paths,
            app_paths_before,
            state: AfterMergeState::Open,
        };
        store::save_suggestion(db, &mut made)?;
        Ok(made)
    })
    .await
}

/// What runs now in place of a suggestion, and the paths of an install.
fn before(
    db: &Connection,
    project: &ProjectId,
    installs: bool,
) -> anyhow::Result<(Option<String>, Option<Vec<String>>)> {
    let settings = start_settings::get(db, project)?;
    Ok(match installs {
        false => (settings.after_merge, None),
        true => settings
            .app_install
            .map(|it| (it.command, it.paths))
            .unzip(),
    })
}

pub(crate) fn checked_paths(paths: &[String]) -> Result<Vec<String>, RpcError> {
    if paths.len() > MOST_PATHS {
        return Err(bad_request(format!(
            "Name at most {MOST_PATHS} files and folders the app is built from."
        )));
    }
    let mut named: Vec<String> = Vec::new();
    for path in paths {
        let path = path.trim();
        let path = start_settings::inside(path.strip_prefix("./").unwrap_or(path))?;
        if !named.contains(&path) {
            named.push(path);
        }
    }
    Ok(named)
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
            (found.before, found.app_paths_before) =
                before(db, &found.project_id, found.app_paths.is_some())?;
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
        (it.before, it.app_paths_before) = (None, None);
        it.state = match params.approve {
            true => AfterMergeState::Approved,
            false => AfterMergeState::Declined,
        };
        if params.approve {
            let mut settings = start_settings::get(&tx, &it.project_id)?;
            let command = it.command.clone();
            match it.app_paths.clone() {
                Some(paths) => settings.app_install = Some(AppInstall { command, paths }),
                None => settings.after_merge = Some(command),
            }
            start_settings::set(&tx, &it.project_id, &settings)?;
        }
        store::save_suggestion(&tx, &mut it)?;
        tx.commit()?;
        out.broadcast::<OnAfterMergeChanged>(&it);
        Ok(it)
    })
    .await
}

/// What runs for a project from when it is due.
#[derive(Default)]
pub(super) struct Running {
    /// The sessions it runs for, and their pull requests. None before it has started.
    of: Vec<(SessionId, Option<u32>)>,
    /// For the owner.
    stop: Option<oneshot::Sender<()>>,
    /// The owner pressed Stop, which can come too late for `stop`.
    pub(super) halted: bool,
}

/// In the order the bar shows them.
const JOBS: [Job; 2] = [Job::Command, Job::Install];

/// What runs for the session.
pub(super) fn runs_for(core: &Core, session: &SessionId) -> Option<Landing> {
    let running = lock(&core.landings.running);
    JOBS.into_iter().find_map(|job| {
        let its = running.iter().filter(|((_, its), _)| *its == job);
        let mut of = its.flat_map(|(_, it)| it.of.iter().rev());
        let (_, pull) = of.find(|(of, _)| of == session)?;
        let step = match job {
            Job::Command => AfterMergeStep::Runs,
            Job::Install => AfterMergeStep::Installs,
        };
        Some(shown_after(session, *pull, step))
    })
}

/// Those something runs for, or whose app waits for the iPhone.
pub(super) fn shown_sessions(core: &Core) -> Vec<SessionId> {
    let mut sessions = install::waiting_sessions(core);
    let running = lock(&core.landings.running);
    let of = running.values().flat_map(|it| &it.of);
    sessions.extend(of.map(|(session, _)| session.clone()));
    sessions
}

/// From the owner, in one of the sessions it runs for: what the bar shows there.
pub(crate) async fn stop(core: &Arc<Core>, session: SessionId) -> Result<Empty, RpcError> {
    let stop = {
        let mut running = lock(&core.landings.running);
        JOBS.into_iter().find_map(|job| {
            let its = running.iter_mut().filter(|((_, its), _)| *its == job);
            let mut its = its.map(|(_, it)| it);
            let its = its.find(|it| it.of.iter().any(|(of, _)| *of == session))?;
            its.halted = true;
            Some((job, its.stop.take()))
        })
    };
    let runs = stop.as_ref().map(|(job, _)| *job);
    // A second press finds it stopping already.
    if let Some((_, Some(stop))) = stop {
        let _ = stop.send(());
    }
    if runs != Some(Job::Command) {
        // An install that just ended may wait for the iPhone by now.
        let gave_up = install::give_up(core, &session).await?;
        if !gave_up && runs.is_none() {
            return Err(conflict("What runs after the merge has ended already."));
        }
    }
    Ok(Empty {})
}

enum Ended {
    /// How long it took.
    Done(String),
    Stopped,
    /// What the chat is told.
    Failed(String),
}

/// Starts all that is due in each project and does not run yet. What is `stuck` cannot be merged
/// for now, so nothing waits for it.
pub(super) fn start_due(
    core: &Arc<Core>,
    all: &[Kept],
    stuck: &HashSet<i64>,
    commands: &mut JoinSet<()>,
) {
    let mut due: Vec<(ProjectId, Job, i64)> = Vec::new();
    let mut add = |project: &ProjectId, job, since_ms| {
        if !due.iter().any(|(of, its, _)| of == project && *its == job) {
            due.push((project.clone(), job, since_ms));
        }
    };
    for kept in all {
        for job in JOBS {
            if let Some(since_ms) = kept.step.due(job) {
                add(&kept.project, job, since_ms);
            }
        }
    }
    for project in install::to_try(core) {
        add(&project, Job::Install, 0);
    }
    for (project, job, since_ms) in due {
        let comes = |it: &Kept| it.waits() && !stuck.contains(&it.id);
        let more_to_come = all.iter().any(|it| comes(it) && it.project == project);
        let left = since_ms + millis(core.config.landing.gather) - now_ms();
        if more_to_come && left > 0 {
            if job == Job::Install {
                let left = Duration::from_millis(left.unsigned_abs());
                install::not_before(core, &project, left);
            }
            continue;
        }
        match lock(&core.landings.running).entry((project.clone(), job)) {
            Entry::Occupied(_) => continue,
            Entry::Vacant(free) => free.insert(Running::default()),
        };
        let its = |it: &&Kept| it.step.due(job).is_some() && it.project == project;
        let ids: Vec<i64> = all.iter().filter(its).map(|it| it.id).collect();
        let runs = Runs {
            core: core.clone(),
            project,
            job,
        };
        commands.spawn(async move {
            let ended = match job {
                Job::Command => runs.command(ids).await,
                Job::Install => install::run(&runs, ids).await,
            };
            if let Err(err) = ended {
                tracing::error!("what follows a merge failed: {err:#}");
                if runs.job == Job::Install {
                    let pause = runs.core.config.landing.install_again;
                    install::not_before(&runs.core, &runs.project, pause);
                }
            }
        });
    }
}

/// One of a project's jobs while it runs.
pub(super) struct Runs {
    pub(super) core: Arc<Core>,
    pub(super) project: ProjectId,
    job: Job,
}

impl Drop for Runs {
    fn drop(&mut self) {
        lock(&self.core.landings.running).remove(&(self.project.clone(), self.job));
        // What was merged meanwhile is next.
        self.core.landings.changed.notify_one();
    }
}

impl Runs {
    /// Of `ids` what the job is still due for: the run before may have ended only now, and been
    /// for these.
    pub(super) fn still_due(job: Job, db: &Connection, ids: &[i64]) -> anyhow::Result<Vec<Kept>> {
        let mut merged = store::list(db)?;
        merged.retain(|kept| ids.contains(&kept.id) && kept.step.due(job).is_some());
        Ok(merged)
    }

    /// Runs the project's command for all of `ids`, which stay kept until it has ended: a core
    /// that stops before leaves them to the next one.
    async fn command(&self, ids: Vec<i64>) -> anyhow::Result<()> {
        let core = &self.core;
        let id = self.project.clone();
        let read = core.store.call(move |db| {
            let command = start_settings::get(db, &id)?.after_merge;
            let found = projects::get(db, &id)?.zip(command);
            Ok((found, Runs::still_due(Job::Command, db, &ids)?))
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
                    self.say_to_each(std::slice::from_ref(newest), &text).await;
                }
            }
            Some(Ended::Stopped) => {
                let text = "You stopped what runs after a merge before it had ended";
                self.say_to_each(&merged, text).await;
            }
            Some(Ended::Failed(why)) => told = self.tell_one(&merged, &why).await,
        }
        self.did(&merged, told).await?;
        self.shows(Vec::new(), None, &merged).await;
        Ok(())
    }

    /// The job is over for `merged`. A session that was `told` of a failure is done with all of it
    /// once it finishes again.
    pub(super) async fn did(&self, merged: &[Kept], told: Option<SessionId>) -> anyhow::Result<()> {
        let ids: Vec<i64> = merged.iter().map(|kept| kept.id).collect();
        let job = self.job;
        let next = self.core.store.call(move |db| {
            let mut ended = store::list(db)?;
            ended.retain(|kept| ids.contains(&kept.id));
            for mut kept in ended {
                kept.step.did(job);
                if told.as_ref() == Some(&kept.session) && kept.step == Step::Ended {
                    store::remove(db, kept.id)?;
                } else {
                    store::set(db, &kept)?;
                }
            }
            Ok(())
        });
        next.await
    }

    /// A line in the newest chat of each session.
    pub(super) async fn say_to_each(&self, merged: &[Kept], text: &str) {
        for (at, kept) in merged.iter().enumerate() {
            if merged[at + 1..].iter().any(|it| it.session == kept.session) {
                continue;
            }
            let threads = &self.core.threads;
            let say = threads.say(&self.core, &kept.chat, NoticeKind::Info, text.to_owned());
            say.await;
        }
    }

    /// The chat merged last that can still be told. When all of them are gone, the project's
    /// newest chat shows it and its Claude is left alone.
    /// Answers the session that was told.
    pub(super) async fn tell_one(&self, merged: &[Kept], why: &str) -> Option<SessionId> {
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
        let (stop, mut stopped) = oneshot::channel();
        let of = merged.iter().map(|kept| (kept.session.clone(), kept.pull));
        self.shows(of.collect(), Some(stop), merged).await;
        let started = Instant::now();
        let limit = self.core.config.landing.command;
        let folder = Path::new(&project.path);
        let ran = self.run(folder, command, limit, &mut stopped).await;
        match ran.end {
            End::Stopped => Ended::Stopped,
            End::Code(0) => {
                let took = started.elapsed().as_secs();
                Ended::Done(match took / 60 {
                    0 => format!("{took}s"),
                    minutes => format!("{minutes}m {}s", took % 60),
                })
            }
            _ => Ended::Failed(ran.failed("runs after a merge", project, command)),
        }
    }

    /// Whether the owner pressed Stop since the job began.
    pub(super) fn is_halted(&self) -> bool {
        let running = lock(&self.core.landings.running);
        let its = running.get(&(self.project.clone(), self.job));
        its.is_some_and(|it| it.halted)
    }

    pub(super) async fn shows(
        &self,
        of: Vec<(SessionId, Option<u32>)>,
        stop: Option<oneshot::Sender<()>>,
        merged: &[Kept],
    ) {
        let key = (self.project.clone(), self.job);
        if let Some(it) = lock(&self.core.landings.running).get_mut(&key) {
            (it.of, it.stop) = (of, stop);
        }
        for kept in merged {
            if let Err(err) = show_now(&self.core, &kept.session).await {
                tracing::error!("showing what runs after a merge failed: {err:#}");
            }
        }
    }

    /// Runs the job's command in `folder`, and keeps what it printed.
    pub(super) async fn run(
        &self,
        folder: &Path,
        command: &str,
        limit: Duration,
        stopped: &mut oneshot::Receiver<()>,
    ) -> Ran {
        let mut printed = Vec::new();
        let end = {
            let run = tokio::time::timeout(limit, execute(folder, command, &mut printed));
            tokio::select! {
                ended = run => match ended {
                    Ok(Ok(code)) => End::Code(code),
                    Ok(Err(err)) => End::Failed(format!("did not run: {err:#}")),
                    Err(_) => End::Failed(format!(
                        "was stopped, as it ran for {} minutes",
                        limit.as_secs() / 60
                    )),
                },
                Ok(()) = stopped => End::Stopped,
            }
        };
        let log = self.core.config.data_dir.join("after-merge");
        let log = log.join(match self.job {
            Job::Command => format!("{}.log", self.project.0),
            Job::Install => format!("{}-app.log", self.project.0),
        });
        let text = String::from_utf8_lossy(&printed).into_owned();
        let wrote = {
            let (log, text) = (log.clone(), text.clone());
            tokio::task::spawn_blocking(move || write(&log, &text)).await
        };
        if let Ok(Err(err)) = wrote {
            tracing::warn!("cannot write {}: {err}", log.display());
        }
        Ran { end, text, log }
    }
}

pub(super) enum End {
    Code(i32),
    Stopped,
    /// How it ended otherwise.
    Failed(String),
}

pub(super) struct Ran {
    pub(super) end: End,
    /// What it printed, or the end of that.
    pub(super) text: String,
    log: PathBuf,
}

impl Ran {
    /// What the chat is told of a command that does `what`.
    pub(super) fn failed(&self, what: &str, project: &Project, command: &str) -> String {
        let how = match &self.end {
            End::Code(code) => format!("ended with exit code {code}"),
            End::Stopped => "was stopped".into(),
            End::Failed(how) => how.clone(),
        };
        format!(
            "the command that {what} in {} {how}.\n\nThe command:\n{command}\n\nThe end of what it printed, all of which is in {}:\n{}\n\nFind the cause. If this work is it, fix it and hand that over with merge_when_passed, which runs the command again. If the command itself is wrong, suggest another with propose_after_merge. Otherwise tell the owner. The session is not shown as safe to remove before you call finish_session again.",
            project.name,
            self.log.display(),
            tail(&self.text)
        )
    }
}

async fn execute(folder: &Path, command: &str, printed: &mut Vec<u8>) -> anyhow::Result<i32> {
    let mut shell = Shell::start(command, folder, &std::env::temp_dir()).await?;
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
