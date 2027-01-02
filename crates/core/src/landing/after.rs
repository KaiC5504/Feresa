//! What a project runs after a merge: its own command, and the install of its iPhone app, which
//! `install` does. The owner sets or approves both; a chat can only suggest one. Each runs once for
//! all that was merged meanwhile, as only the newest build counts.

use std::collections::HashSet;
use std::collections::hash_map::{DefaultHasher, Entry};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use feresa_protocol::{
    AfterMerge, AfterMergeDecideParams, AfterMergePace, AfterMergeProposeParams, AfterMergeRun,
    AfterMergeStage, AfterMergeState, AfterMergeStep, AppInstall, Empty, Landing, LandingChanged,
    LandingOutputParams, NoticeKind, OnAfterMergeChanged, OnLandingChanged, Project, ProjectId,
    RpcError, SessionId,
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::{NO_GIT, install, millis, show_now, shown_after, tell};
use crate::router::{bad_request, conflict, not_found, refuse};
use crate::runs::{Printed, Shell};
use crate::store::landings::{self as store, Job, Kept, Step};
use crate::store::{now_ms, prefs as stored, projects, threads};
use crate::{Core, git, lock, start_settings};

/// A command tells the bar what it is at with a line that starts so, and goes on with `Says` as JSON.
const SAYS: &str = "::feresa ";
const LONGEST_COMMAND: usize = 2000;
const LONGEST_WHY: usize = 300;
const LONGEST_ABOUT: usize = 80;
const MOST_PATHS: usize = 50;
const FINISH_AGAIN: &str =
    "The session is not shown as safe to remove before you call finish_session again.";
/// How much of the output is kept in its file, and how much a chat is told.
const KEPT_BYTES: usize = 1 << 20;
const TOLD_CHARS: usize = 3000;
/// How many lines of it the bar can open.
const SHOWN_LINES: usize = 300;
const SHOWN_EVERY: Duration = Duration::from_secs(1);
/// How many lines of a run are kept to compare the next one with.
const MOST_MARKS: usize = 400;
/// A run this many times shorter than the one before had nothing to do, and says nothing of one
/// that has.
const IDLE_RUN: u64 = 10;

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
    let about = checked_about(&params.about.unwrap_or_default())?;
    let app_paths = params.app_paths.map(|paths| checked_paths(&paths));
    let app_paths = app_paths.transpose()?;
    let thread = core.chat(&params.thread_id).await?;
    let project = match &params.project {
        Some(name) => named(core, name.trim()).await?,
        None => {
            let session = core.session(&thread.session_id).await?;
            core.project(&session.project_id).await?
        }
    };
    if !git::is_repo(Path::new(&project.path)) {
        return Err(conflict(NO_GIT));
    }
    core.change(move |db, out| {
        let about = about.filter(|_| app_paths.is_none());
        let (before, app_paths_before) = before(db, &project.id, app_paths.is_some())?;
        let says_more =
            about.is_some() && start_settings::get(db, &project.id)?.after_merge_about != about;
        if before.as_ref() == Some(&command) && app_paths_before == app_paths && !says_more {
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
            about,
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

async fn named(core: &Core, name: &str) -> Result<Project, RpcError> {
    let mut all = core.db(|db| projects::list(db)).await?;
    all.retain(|it| !it.chats);
    let is_it = |it: &Project| it.name.to_lowercase() == name.to_lowercase();
    let (mut found, others): (Vec<_>, Vec<_>) = all.into_iter().partition(is_it);
    match found.len() {
        0 => {
            let names: Vec<String> = others.into_iter().map(|it| it.name).collect();
            Err(not_found(format!(
                "No project in Feresa is called {name}. There are: {}.",
                names.join(", ")
            )))
        }
        1 => Ok(found.remove(0)),
        _ => {
            let folders: Vec<String> = found.into_iter().map(|it| it.path).collect();
            Err(conflict(format!(
                "More than one project is called {name}: {}. Suggest it from a chat of the one it is for.",
                folders.join(", ")
            )))
        }
    }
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

/// `None` for an empty one.
pub(crate) fn checked_about(about: &str) -> Result<Option<String>, RpcError> {
    let about = about.trim();
    if about.chars().count() > LONGEST_ABOUT || about.contains(char::is_control) {
        return Err(bad_request(format!(
            "Say what the command does in one line of at most {LONGEST_ABOUT} characters."
        )));
    }
    Ok((!about.is_empty()).then(|| about.to_owned()))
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
                None => {
                    settings.after_merge = Some(command);
                    settings.after_merge_about = it.about.clone();
                }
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
    now: Option<Now>,
}

/// The command while it runs.
struct Now {
    command: String,
    about: Option<String>,
    started: Instant,
    started_ms: i64,
    printed: Printed,
    before: Option<Timed>,
    pace: Option<AfterMergePace>,
    marks: Vec<Mark>,
    /// Hashes of all its lines, as `marks` loses some of a long run.
    seen: HashSet<u64>,
    stage: Option<AfterMergeStage>,
    said: Said,
    done: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Says {
    /// What the bar says, and how much of it is done.
    title: String,
    done: u32,
    total: u32,
    /// It does something once more that failed at first.
    again: bool,
    /// The command is about to end, as `title` says.
    failed: bool,
    /// For the chat, once the command has ended well.
    tell: String,
}

/// What a command said for its end.
#[derive(Default, Clone)]
struct Said {
    failed: Option<String>,
    tell: Option<String>,
}

/// When a line first came, as milliseconds into its run.
#[derive(Clone, Serialize, Deserialize)]
struct Mark {
    line: String,
    at: u64,
}

/// A project's command when it last ended well.
#[derive(Serialize, Deserialize)]
struct Timed {
    command: String,
    ms: u64,
    marks: Vec<Mark>,
}

impl Now {
    fn new(command: &str, about: Option<String>, before: Option<Timed>) -> Now {
        let started_ms = now_ms();
        let pace = before.as_ref().map(|before| before.pace(0, started_ms));
        Now {
            command: command.to_owned(),
            about,
            started: Instant::now(),
            started_ms,
            printed: Printed::of(SHOWN_LINES).setting_aside(SAYS),
            before,
            pace,
            marks: Vec::new(),
            seen: HashSet::new(),
            stage: None,
            said: Said::default(),
            done: false,
        }
    }

    fn hears(&mut self, err: bool, bytes: &[u8]) {
        let new = self.printed.add(err, bytes);
        for says in self.printed.take_aside() {
            match serde_json::from_str(&says) {
                Ok(says) => self.says(says),
                Err(err) => tracing::warn!("a command after a merge said what is no JSON: {err}"),
            }
        }
        let at = ms(self.started.elapsed());
        for line in self.printed.newest(new) {
            let line = without_numbers(line);
            if let (Some(before), Some(pace)) = (&self.before, &mut self.pace)
                && let Some(mark) = before.marks.iter().find(|mark| mark.line == line)
                && mark.at > pace.reached_ms
            {
                *pace = before.pace(mark.at, now_ms());
            }
            if self.seen.insert(hash(&line)) {
                self.marks.push(Mark { line, at });
                if self.marks.len() > 2 * MOST_MARKS {
                    self.marks = thinned(std::mem::take(&mut self.marks));
                }
            }
        }
    }

    fn says(&mut self, says: Says) {
        let title: String = says.title.trim().chars().take(LONGEST_ABOUT).collect();
        if !title.is_empty() {
            if says.failed {
                self.said.failed = Some(title);
            } else {
                self.stage = Some(AfterMergeStage {
                    title,
                    done: says.done,
                    total: says.total,
                    again: says.again,
                });
            }
        }
        if !says.tell.trim().is_empty() {
            self.said.tell = Some(says.tell.trim().chars().take(TOLD_CHARS).collect());
        }
    }

    /// What the next run is compared with; `None` to keep what there is.
    fn timed(&self) -> Option<Timed> {
        let ms = ms(self.started.elapsed());
        let idle = self.before.as_ref().is_some_and(|it| ms < it.ms / IDLE_RUN);
        (!idle).then(|| Timed {
            command: self.command.clone(),
            ms,
            marks: thinned(self.marks.clone()),
        })
    }

    fn shown(&self) -> AfterMergeRun {
        let ran = ms(self.started.elapsed());
        AfterMergeRun {
            command: self.command.clone(),
            about: self.about.clone(),
            started_ms: self.started_ms,
            // The run before had nothing to do, so it says nothing of this one.
            pace: self.pace.filter(|it| ran / IDLE_RUN <= it.whole_ms),
            last: self.printed.newest(1).next().cloned(),
            stage: self.stage.clone(),
            done: self.done,
        }
    }
}

impl Timed {
    fn pace(&self, reached_ms: u64, since_ms: i64) -> AfterMergePace {
        let next = self.marks.iter().map(|mark| mark.at);
        AfterMergePace {
            whole_ms: self.ms,
            reached_ms,
            since_ms,
            next_ms: next.filter(|at| *at > reached_ms).min().unwrap_or(self.ms),
        }
    }
}

fn hash(line: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    line.hash(&mut hasher);
    hasher.finish()
}

fn ms(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

/// At most `MOST_MARKS`, spread over the whole run.
fn thinned(marks: Vec<Mark>) -> Vec<Mark> {
    let step = marks.len().div_ceil(MOST_MARKS).max(1);
    marks.into_iter().step_by(step).collect()
}

/// The line with a `#` for each word that has a digit in it: times, versions and commits differ
/// from run to run.
fn without_numbers(line: &str) -> String {
    let words = line.split(' ').map(|word| {
        let counts = word.contains(|c: char| c.is_ascii_digit());
        if counts { "#" } else { word }
    });
    words.collect::<Vec<_>>().join(" ")
}

fn timed_key(project: &ProjectId, job: Job) -> String {
    let what = match job {
        Job::Command => "command",
        Job::Install => "install",
    };
    format!("project.timed.{}.{what}", project.0)
}

pub(crate) fn forget(db: &Connection, project: &ProjectId) -> anyhow::Result<()> {
    for job in JOBS {
        stored::remove(db, &timed_key(project, job))?;
    }
    Ok(())
}

/// In the order the bar shows them.
const JOBS: [Job; 2] = [Job::Command, Job::Install];

/// What runs for the session.
pub(super) fn runs_for(core: &Core, session: &SessionId) -> Option<Landing> {
    let running = lock(&core.landings.running);
    JOBS.into_iter().find_map(|job| {
        let its = running.iter().filter(|((_, its), _)| *its == job);
        let mut of = its.flat_map(|(_, it)| it.of.iter().rev().map(move |of| (it, of)));
        let (it, (_, pull)) = of.find(|(_, (of, _))| of == session)?;
        Some(shown_of(it, session, *pull, job))
    })
}

fn shown_of(it: &Running, session: &SessionId, pull: Option<u32>, job: Job) -> Landing {
    let step = match job {
        Job::Command => AfterMergeStep::Runs,
        Job::Install => AfterMergeStep::Installs,
    };
    Landing {
        run: it.now.as_ref().map(Now::shown),
        ..shown_after(session, pull, step)
    }
}

/// The command that ended last, which a bar can still show.
pub(super) struct Printout {
    of: Vec<SessionId>,
    started_ms: i64,
    lines: Vec<String>,
}

/// What the bar of the session can open.
pub(crate) fn output(core: &Core, params: &LandingOutputParams) -> Vec<String> {
    let is_it = |started_ms| params.started_ms.is_none_or(|it| it == started_ms);
    let running = lock(&core.landings.running);
    let printed = JOBS.into_iter().find_map(|job| {
        let its = running.iter().filter(|((_, its), _)| *its == job);
        let mut its = its.filter(|(_, it)| it.of.iter().any(|(of, _)| *of == params.session_id));
        its.find_map(|(_, it)| it.now.as_ref().filter(|now| is_it(now.started_ms)))
    });
    if let Some(now) = printed {
        return now.printed.lines();
    }
    let ended = lock(&core.landings.ended);
    let its = ended.as_ref().filter(|it| is_it(it.started_ms));
    let its = its.filter(|it| it.of.contains(&params.session_id));
    its.map(|it| it.lines.clone()).unwrap_or_default()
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
    Done {
        took: String,
        /// What the command wants the chat to know.
        tell: Option<String>,
    },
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
            let settings = start_settings::get(db, &id)?;
            let command = settings
                .after_merge
                .map(|it| (it, settings.after_merge_about));
            let found = projects::get(db, &id)?.zip(command);
            Ok((found, Runs::still_due(Job::Command, db, &ids)?))
        });
        let (found, merged) = read.await?;
        if merged.is_empty() {
            return Ok(());
        }
        let ended = match &found {
            Some((project, (command, about))) => {
                Some(self.seen(&merged, project, command, about.clone()).await)
            }
            None => None,
        };
        let mut told = None;
        match ended {
            None => {}
            Some(Ended::Done { took, tell }) => {
                let text = format!("What runs after a merge is done ({took})");
                if let Some(newest) = merged.last() {
                    self.say_to_each(std::slice::from_ref(newest), &text).await;
                }
                if let Some(tell) = tell {
                    let text = format!("{tell}\n\n{FINISH_AGAIN}");
                    told = self.tell_one(&merged, &text).await;
                }
            }
            Some(Ended::Stopped) => {
                let text = "You stopped what runs after a merge before it had ended";
                self.say_to_each(&merged, text).await;
            }
            Some(Ended::Failed(why)) => {
                told = self.tell_one(&merged, &why).await;
                self.shows_failed(told.as_ref()).await;
            }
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
    async fn seen(
        &self,
        merged: &[Kept],
        project: &Project,
        command: &str,
        about: Option<String>,
    ) -> Ended {
        let (stop, mut stopped) = oneshot::channel();
        let of = merged.iter().map(|kept| (kept.session.clone(), kept.pull));
        // `run` shows it, with the command.
        self.is_for(of.collect(), Some(stop));
        let started = Instant::now();
        let limit = self.core.config.landing.command;
        let folder = Path::new(&project.path);
        let ran = self.run(folder, command, about, limit, &mut stopped);
        let ran = ran.await;
        match ran.end {
            End::Stopped => Ended::Stopped,
            End::Code(0) => {
                let took = started.elapsed().as_secs();
                let took = match took / 60 {
                    0 => format!("{took}s"),
                    minutes => format!("{minutes}m {}s", took % 60),
                };
                Ended::Done {
                    took,
                    tell: ran.tell,
                }
            }
            _ => Ended::Failed(ran.failed("runs after a merge", project, command)),
        }
    }

    /// Shows the session that was `told` that the job failed, before the bar goes.
    pub(super) async fn shows_failed(&self, told: Option<&SessionId>) {
        let Some(session) = told.cloned() else { return };
        let failed = {
            let running = lock(&self.core.landings.running);
            running
                .get(&(self.project.clone(), self.job))
                .and_then(|it| {
                    let (_, pull) = it.of.iter().rev().find(|(of, _)| *of == session)?;
                    let said = it.now.as_ref().and_then(|now| now.said.failed.clone());
                    let otherwise = match self.job {
                        Job::Command => "The command failed",
                        Job::Install => "iPhone app not installed",
                    };
                    Some(Landing {
                        failed: Some(said.unwrap_or_else(|| otherwise.into())),
                        ..shown_of(it, &session, *pull, self.job)
                    })
                })
        };
        let showed = self.core.commit(move |_, out| {
            let (session_id, now) = (session, failed);
            if now.is_some() {
                out.broadcast::<OnLandingChanged>(&LandingChanged { session_id, now });
            }
            Ok(())
        });
        if let Err(err) = showed.await {
            tracing::error!("showing that a command after a merge failed: {err:#}");
        }
    }

    /// Whether the owner pressed Stop since the job began.
    pub(super) fn is_halted(&self) -> bool {
        let running = lock(&self.core.landings.running);
        let its = running.get(&(self.project.clone(), self.job));
        its.is_some_and(|it| it.halted)
    }

    fn is_for(&self, of: Vec<(SessionId, Option<u32>)>, stop: Option<oneshot::Sender<()>>) {
        let key = (self.project.clone(), self.job);
        if let Some(it) = lock(&self.core.landings.running).get_mut(&key) {
            (it.of, it.stop, it.now) = (of, stop, None);
        }
    }

    pub(super) async fn shows(
        &self,
        of: Vec<(SessionId, Option<u32>)>,
        stop: Option<oneshot::Sender<()>>,
        merged: &[Kept],
    ) {
        self.is_for(of, stop);
        for kept in merged {
            self.show(&kept.session).await;
        }
    }

    async fn show(&self, session: &SessionId) {
        if let Err(err) = show_now(&self.core, session).await {
            tracing::error!("showing what runs after a merge failed: {err:#}");
        }
    }

    fn change_now(&self, change: impl FnOnce(&mut Option<Now>)) {
        let key = (self.project.clone(), self.job);
        if let Some(it) = lock(&self.core.landings.running).get_mut(&key) {
            change(&mut it.now);
        }
    }

    /// Shows that the command begins, and then its newest line whenever that is another one.
    /// Never ends by itself.
    async fn keeps_showing(&self) {
        let key = (self.project.clone(), self.job);
        let mut shown = None;
        loop {
            let now = {
                let running = lock(&self.core.landings.running);
                running.get(&key).and_then(|it| {
                    let run = it.now.as_ref()?.shown();
                    Some((run, it.of.clone()))
                })
            };
            if let Some((run, of)) = now
                && shown.as_ref() != Some(&run)
            {
                for (session, _) in &of {
                    self.show(session).await;
                }
                shown = Some(run);
            }
            tokio::time::sleep(SHOWN_EVERY).await;
        }
    }

    /// The command when it last ended well. Without one the bar shows no percentage, and that is all.
    async fn timed_before(&self, command: &str) -> Option<Timed> {
        let (key, command) = (timed_key(&self.project, self.job), command.to_owned());
        let read = self.core.store.call(move |db| stored::get(db, &key));
        let found: Option<Timed> = read.await.unwrap_or_else(|err| {
            tracing::warn!("reading how long a command took failed: {err:#}");
            None
        });
        found.filter(|it| it.command == command)
    }

    /// Shows that it is done, and keeps how it went for the next run.
    async fn went_well(&self) {
        let (mut timed, mut of) = (None, Vec::new());
        {
            let mut running = lock(&self.core.landings.running);
            if let Some(it) = running.get_mut(&(self.project.clone(), self.job)) {
                of = it.of.clone();
                timed = it.now.as_mut().and_then(|now| {
                    now.done = true;
                    now.timed()
                });
            }
        }
        for (session, _) in &of {
            self.show(session).await;
        }
        let Some(timed) = timed else { return };
        let (id, key) = (self.project.clone(), timed_key(&self.project, self.job));
        let kept = self.core.store.call(move |db| {
            if projects::get(db, &id)?.is_some() {
                stored::set(db, &key, &timed)?;
            }
            Ok(())
        });
        if let Err(err) = kept.await {
            tracing::warn!("keeping how long a command took failed: {err:#}");
        }
    }

    /// Runs the job's command in `folder`, and keeps what it printed.
    pub(super) async fn run(
        &self,
        folder: &Path,
        command: &str,
        about: Option<String>,
        limit: Duration,
        stopped: &mut oneshot::Receiver<()>,
    ) -> Ran {
        let before = self.timed_before(command).await;
        self.change_now(|now| *now = Some(Now::new(command, about, before)));
        let mut printed = Vec::new();
        let end = {
            let hears = |err, bytes: &[u8]| {
                self.change_now(|now| {
                    if let Some(now) = now {
                        now.hears(err, bytes);
                    }
                });
            };
            let run = tokio::time::timeout(limit, execute(folder, command, &mut printed, hears));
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
                () = self.keeps_showing() => unreachable!("it shows until the command ends"),
            }
        };
        if matches!(end, End::Code(0)) {
            self.went_well().await;
        }
        let mut tell = None;
        {
            let running = lock(&self.core.landings.running);
            if let Some(it) = running.get(&(self.project.clone(), self.job))
                && let Some(now) = &it.now
            {
                tell.clone_from(&now.said.tell);
                let of = it.of.iter().map(|(session, _)| session.clone());
                *lock(&self.core.landings.ended) = Some(Printout {
                    of: of.collect(),
                    started_ms: now.started_ms,
                    lines: now.printed.lines(),
                });
            }
        }
        let log = self.core.config.data_dir.join("after-merge");
        let log = log.join(match self.job {
            Job::Command => format!("{}.log", self.project.0),
            Job::Install => format!("{}-app.log", self.project.0),
        });
        let text = without_says(&String::from_utf8_lossy(&printed));
        let wrote = {
            let (log, text) = (log.clone(), text.clone());
            tokio::task::spawn_blocking(move || write(&log, &text)).await
        };
        if let Ok(Err(err)) = wrote {
            tracing::warn!("cannot write {}: {err}", log.display());
        }
        Ran {
            end,
            text,
            log,
            tell,
        }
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
    tell: Option<String>,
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
            "the command that {what} in {} {how}.\n\nThe command:\n{command}\n\nThe end of what it printed, all of which is in {}:\n{}\n\nFind the cause. If this work is it, fix it and hand that over with merge_when_passed, which runs the command again. If the command itself is wrong, suggest another with propose_after_merge. Otherwise tell the owner. {FINISH_AGAIN}",
            project.name,
            self.log.display(),
            tail(&self.text)
        )
    }
}

async fn execute(
    folder: &Path,
    command: &str,
    printed: &mut Vec<u8>,
    hears: impl Fn(bool, &[u8]),
) -> anyhow::Result<i32> {
    let mut shell = Shell::start(command, folder, &std::env::temp_dir()).await?;
    while let Some((err, bytes)) = shell.next().await {
        hears(err, &bytes);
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

fn without_says(printed: &str) -> String {
    let lines = printed.split_inclusive('\n');
    lines.filter(|line| !line.starts_with(SAYS)).collect()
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

    fn ran(before: Option<Timed>, lines: &str) -> Now {
        let mut now = Now::new("build", None, before);
        now.hears(false, lines.as_bytes());
        now
    }

    fn before(ms: u64, marks: &[(&str, u64)]) -> Option<Timed> {
        let mark = |(line, at): &(&str, u64)| Mark {
            line: (*line).into(),
            at: *at,
        };
        Some(Timed {
            command: "build".into(),
            ms,
            marks: marks.iter().map(mark).collect(),
        })
    }

    #[test]
    fn a_run_is_as_far_as_the_lines_it_shares_with_the_one_before() {
        assert_eq!(ran(None, "one\n").pace, None);
        let marks = [
            ("Compiling a #", 1_000),
            ("Finished in #", 6_000),
            ("Staged", 9_000),
        ];
        let pace = |lines| {
            let pace = ran(before(10_000, &marks), lines).pace.unwrap();
            (pace.whole_ms, pace.reached_ms, pace.next_ms)
        };
        assert_eq!(pace("something new\n"), (10_000, 0, 1_000));
        assert_eq!(pace("Compiling a v2.0\n"), (10_000, 1_000, 6_000));
        assert_eq!(
            pace("Finished in 4m\nCompiling a v2.0\n"),
            (10_000, 6_000, 9_000)
        );
        assert_eq!(pace("Staged\n"), (10_000, 9_000, 10_000));
    }

    #[test]
    fn a_run_with_nothing_to_do_leaves_the_one_before() {
        assert!(
            ran(before(600_000, &[]), "Nothing to stage\n")
                .timed()
                .is_none()
        );
        let first = ran(None, "a 1\nb\na 2\n").timed().unwrap();
        let lines: Vec<&str> = first.marks.iter().map(|mark| mark.line.as_str()).collect();
        assert_eq!(lines, ["a #", "b"]);
    }

    #[test]
    fn a_run_far_longer_than_the_one_before_is_not_measured_by_it() {
        let mut now = ran(before(5_000, &[]), "Compiling\n");
        now.started = Instant::now() - Duration::from_secs(20);
        assert!(now.shown().pace.is_some());
        now.started = Instant::now() - Duration::from_secs(60);
        assert_eq!(now.shown().pace, None);
    }

    #[test]
    fn a_line_that_comes_again_keeps_its_first_time() {
        let word = |n: usize| -> String {
            let letter = |n: usize| char::from(b'a' + u8::try_from(n % 26).unwrap());
            [n / 676, n / 26, n].map(letter).iter().collect()
        };
        let mut now = ran(None, "");
        let mut prints = |to: usize| {
            for n in 0..to {
                now.hears(false, (word(n) + "\n").as_bytes());
            }
            now.marks.len()
        };
        let kept = prints(3 * MOST_MARKS);
        assert!(kept > MOST_MARKS);
        assert_eq!(prints(MOST_MARKS), kept);
    }

    #[test]
    fn a_long_run_is_kept_by_lines_from_all_of_it() {
        let marks = (0..5_000).map(|at| Mark {
            line: format!("{at}"),
            at,
        });
        let kept = thinned(marks.collect());
        assert!(kept.len() <= MOST_MARKS);
        assert!(kept.last().unwrap().at > 4_900);
    }

    #[test]
    fn a_command_tells_the_bar_what_it_is_at() {
        let says = [
            "Building",
            r#"::feresa {"title":" GitHub\u2019s checks ","done":18,"total":25}"#,
            "::feresa what is this",
            r#"::feresa {"title":"Second try: lint","done":24,"total":25,"again":true}"#,
            &format!(r#"::feresa {{"tell":"{}"}}"#, "lint failed ".repeat(50)),
            "",
        ]
        .join("\n");
        let mut now = ran(None, &says);
        let shown = now.shown();
        assert_eq!(shown.last.as_deref(), Some("Building"));
        assert_eq!(now.printed.lines(), ["Building"]);
        assert_eq!(now.marks.len(), 1);
        let stage = shown.stage.unwrap();
        assert_eq!(
            (stage.title.as_str(), stage.done, stage.total, stage.again),
            ("Second try: lint", 24, 25, true)
        );
        assert_eq!(now.said.tell.as_ref().unwrap().len(), 599);
        now.hears(
            false,
            b"::feresa {\"title\":\"Failed: lint\",\"failed\":true}\n",
        );
        assert_eq!(now.said.failed.as_deref(), Some("Failed: lint"));
        assert_eq!(now.shown().stage.unwrap().title, "Second try: lint");
        assert_eq!(without_says(&format!("{says}end")), "Building\nend");
    }

    #[test]
    fn an_empty_command_is_none() {
        assert_eq!(checked(" \r\n").unwrap(), None);
        assert_eq!(checked("a\r\nb\n").unwrap().as_deref(), Some("a\nb"));
        assert!(checked(&"x".repeat(LONGEST_COMMAND + 1)).is_err());
    }
}
