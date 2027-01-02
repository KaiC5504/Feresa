//! Puts what was merged into a project's iPhone app on the owner's iPhone, with the owner's own
//! command or the one the project's script asks for. That runs in a checkout of its own, so that
//! neither the project's folder nor another command there matters. An iPhone that is not there is
//! tried again until it is.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use feresa_protocol::{
    AfterMergeStep, AppInstall, Landing, Project, ProjectId, RpcError, SessionId,
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tokio::time::Instant;

use super::after::{End, Runs, checked_paths};
use super::{show_now, shown_after};
use crate::outside::code::project_hooks;
use crate::store::landings::{Job, Kept};
use crate::store::{prefs as stored, projects};
use crate::worktrees::Made;
use crate::{Core, copied, git, lock, phone, start_settings, worktrees};

/// The exit code for an iPhone, or a Mac, that is not there now: BSD's EX_TEMPFAIL.
const AWAY: i32 = 75;
/// No branch can start with a dot, so no session's worktree has this name.
const CHECKOUT: &str = ".app-install";
const FETCHED: &str = "refs/feresa/app-install";
const FETCH_TIMEOUT: Duration = Duration::from_secs(60);
/// The first tries come soon, as the owner was just told; the later ones this many times as far
/// apart.
const SOON_TRIES: u32 = 5;
const LATER: u32 = 5;
/// How long ago the last try must be for an iPhone that shows up to bring on the next one.
const NOT_AGAIN_WITHIN: Duration = Duration::from_secs(60);
const SAID_CHARS: usize = 300;
/// Starts every line a chat gets.
const APP: &str = "iPhone app";
const STOPPED: &str = "You stopped the install of the iPhone app";

/// What builds and installs the iPhone app in each of the owner's projects that has one.
const SCRIPT: &str = "scripts/mac.py";
/// A line in it that starts so goes on with the files and folders the app is built from.
const NAMES: &str = "# Feresa installs this app after a merge that changes:";
const COMMAND: &str = "python scripts/mac.py phone";

/// The install that holds at this commit: the owner's own, else the one the code names, unless the
/// owner turned it off.
async fn holds(
    project: &Project,
    settings: &start_settings::Kept,
    commit: &str,
) -> anyhow::Result<Option<AppInstall>> {
    if settings.leaves_install_to_code() {
        return named_in(Path::new(&project.path), commit).await;
    }
    Ok(settings.app_install.clone())
}

/// The install that holds as far as this PC knows without asking GitHub. `head` is work that may
/// not be in the main branch here yet.
pub(crate) async fn known(
    core: &Core,
    project: &Project,
    settings: &start_settings::Kept,
    head: Option<&str>,
) -> anyhow::Result<Option<AppInstall>> {
    let repo = Path::new(&project.path);
    if !settings.leaves_install_to_code() || !git::is_repo(repo) {
        return Ok(settings.app_install.clone());
    }
    let main = main_known(core, project).await?;
    let Some(head) = head else {
        return named_in(repo, &main).await;
    };
    let named = named_in(repo, head).await?;
    if named.is_some() || !worktrees::commit_exists(repo, &main).await? {
        return Ok(named);
    }
    // Where the two parted says whether the work took the line out or main got it since.
    let parted = git::output(repo, &["merge-base", head, &main]).await?;
    let parted = String::from_utf8_lossy(&parted.stdout).trim().to_owned();
    if !parted.is_empty() && named_in(repo, &parted).await?.is_some() {
        return Ok(None);
    }
    named_in(repo, &main).await
}

/// Whether only GitHub can tell if the merge of `head` is to be installed: the project has the
/// script, and the line may have come into it there.
pub(super) async fn may_be_named(
    core: &Core,
    project: &Project,
    settings: &start_settings::Kept,
    head: &str,
) -> anyhow::Result<bool> {
    if project.github.is_none() || !settings.leaves_install_to_code() {
        return Ok(false);
    }
    let repo = Path::new(&project.path);
    for commit in [head, &main_known(core, project).await?] {
        if worktrees::commit_exists(repo, commit).await? {
            let listed = git::run(repo, &["ls-tree", "--name-only", commit, "--", SCRIPT]).await?;
            if !listed.is_empty() {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// The newest the main branch is known as here.
async fn main_known(core: &Core, project: &Project) -> anyhow::Result<String> {
    let repo = Path::new(&project.path);
    let main = match (&project.github, core.pull_lookups.default_of(&project.id)) {
        (None, _) => return Ok(format!("refs/heads/{}", worktrees::main_here(repo).await?)),
        (Some(_), Some(main)) => format!("refs/remotes/origin/{main}"),
        (Some(_), None) => "refs/remotes/origin/HEAD".into(),
    };
    // An install fetches without moving `origin/main`.
    let is_newer = worktrees::commit_exists(repo, FETCHED).await?
        && (!worktrees::commit_exists(repo, &main).await?
            || worktrees::is_ancestor(repo, &main, FETCHED).await?);
    Ok(if is_newer { FETCHED.into() } else { main })
}

/// Read with git, as a script that is run or imported to ask it could do anything.
async fn named_in(repo: &Path, commit: &str) -> anyhow::Result<Option<AppInstall>> {
    let line = format!("^{NAMES}");
    let mut args = vec!["grep", "-h", "-G", "--no-color", "--no-line-number"];
    args.extend(["--no-column", "-e", &line, commit, "--", SCRIPT]);
    let found = git::output(repo, &args).await?;
    match found.status.code() {
        Some(0) => {}
        Some(1) => return Ok(None),
        _ if !worktrees::commit_exists(repo, commit).await? => return Ok(None),
        _ => anyhow::bail!(
            "git grep in {commit}: {}",
            String::from_utf8_lossy(&found.stderr).trim()
        ),
    }
    let found = String::from_utf8_lossy(&found.stdout);
    Ok(found.lines().next().and_then(named_by))
}

fn named_by(line: &str) -> Option<AppInstall> {
    let paths = line.strip_prefix(NAMES)?.split(',').map(str::to_owned);
    match checked_paths(&paths.collect::<Vec<_>>()) {
        Ok(paths) => Some(AppInstall {
            command: COMMAND.into(),
            paths,
        }),
        Err(err) => {
            let why = err.message;
            tracing::warn!("{SCRIPT} does not say what its app is built from: {why}");
            None
        }
    }
}

/// What Feresa knows of a project's app.
#[derive(Default, Serialize, Deserialize)]
struct State {
    /// The commit the app on the iPhone was built from.
    commit: Option<String>,
    last: Option<Last>,
}

/// The last install that was due.
#[derive(Clone, Serialize, Deserialize)]
struct Last {
    /// The newest hand-over of each session it was for.
    of: Vec<Kept>,
    how: How,
    /// The last line the command printed.
    said: String,
    tries: u32,
    /// The owner got a notification that it waits.
    notified: bool,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum How {
    Installed,
    Away,
    Failed,
}

/// A project's app that waits for the iPhone.
pub(super) struct Away {
    of: Vec<(SessionId, Option<u32>)>,
    needs: String,
    tried: Instant,
    next: Instant,
}

fn key(project: &ProjectId) -> String {
    format!("project.install.{}", project.0)
}

fn read(db: &Connection, project: &ProjectId) -> anyhow::Result<State> {
    Ok(stored::get(db, &key(project))?.unwrap_or_default())
}

pub(crate) fn forget(db: &Connection, project: &ProjectId) -> anyhow::Result<()> {
    stored::remove(db, &key(project))
}

/// What the card of a session that is safe to remove says of the app.
pub(crate) fn fact(
    db: &Connection,
    project: &ProjectId,
    session: &SessionId,
) -> anyhow::Result<Option<String>> {
    let last = read(db, project)?.last;
    let last = last.filter(|last| last.of.iter().any(|kept| kept.session == *session));
    Ok(last.map(|last| match last.how {
        How::Installed => installed(&last.said),
        How::Away => format!(
            "{APP} not installed yet, Feresa keeps trying: {}",
            last.said
        ),
        How::Failed => format!("{APP} not installed, as that failed"),
    }))
}

fn installed(said: &str) -> String {
    match said {
        "" => format!("{APP}: installed"),
        said => format!("{APP}: {said}"),
    }
}

/// Goes on with what waited for the iPhone when the last core stopped.
pub(super) async fn take_up(core: &Arc<Core>) {
    let read = core.store.call(|db| {
        let mut waiting = Vec::new();
        for project in projects::list(db)? {
            let last = read(db, &project.id)?.last;
            waiting.extend(last.map(|last| (project.id, last)));
        }
        Ok(waiting)
    });
    let waiting = read.await.unwrap_or_else(|err| {
        tracing::error!("reading which apps wait for the iPhone failed: {err:#}");
        Vec::new()
    });
    let now = Instant::now();
    let mut away = lock(&core.landings.away);
    for (project, last) in waiting {
        if last.how == How::Away {
            away.insert(project, Away::new(&last, now, now));
        }
    }
}

impl Away {
    fn new(last: &Last, tried: Instant, next: Instant) -> Away {
        let of = last.of.iter().map(|kept| (kept.session.clone(), kept.pull));
        Away {
            of: of.collect(),
            needs: last.said.clone(),
            tried,
            next,
        }
    }
}

pub(super) fn waits_for(core: &Core, session: &SessionId) -> Option<Landing> {
    let away = lock(&core.landings.away);
    away.values().find_map(|away| {
        let (_, pull) = away.of.iter().find(|(of, _)| of == session)?;
        Some(Landing {
            needs: Some(away.needs.clone()),
            ..shown_after(session, *pull, AfterMergeStep::Away)
        })
    })
}

pub(super) fn waiting_sessions(core: &Core) -> Vec<SessionId> {
    let away = lock(&core.landings.away);
    let of = away.values().flat_map(|away| &away.of);
    of.map(|(session, _)| session.clone()).collect()
}

/// The projects whose app is to be tried again now.
pub(super) fn to_try(core: &Core) -> Vec<ProjectId> {
    let now = Instant::now();
    let away = lock(&core.landings.away);
    let due = away.iter().filter(|(_, away)| away.next <= now);
    due.map(|(project, _)| project.clone()).collect()
}

/// What is due for the project is held back, so its app is not tried sooner than in `pause`.
pub(super) fn not_before(core: &Core, project: &ProjectId, pause: Duration) {
    if let Some(away) = lock(&core.landings.away).get_mut(project) {
        away.next = away.next.max(Instant::now() + pause);
    }
}

/// When the next one is to be tried that is not being tried now.
pub(super) fn next_try(core: &Core) -> Option<Instant> {
    let running = lock(&core.landings.running);
    let away = lock(&core.landings.away);
    let idle = away
        .iter()
        .filter(|(project, _)| !running.contains_key(&((*project).clone(), Job::Install)));
    idle.map(|(_, away)| away.next).min()
}

/// An iPhone is there, so what waits for it is tried now.
pub(crate) fn phone_is_here(core: &Core) {
    let now = Instant::now();
    let mut is_due = false;
    for away in lock(&core.landings.away).values_mut() {
        if now - away.tried >= NOT_AGAIN_WITHIN {
            away.next = now;
            is_due = true;
        }
    }
    if is_due {
        core.landings.changed.notify_one();
    }
}

/// From the owner: the session's app waits no more, until the next merge. `false` when it did not.
pub(super) async fn give_up(core: &Arc<Core>, session: &SessionId) -> Result<bool, RpcError> {
    let found = {
        let mut running = lock(&core.landings.running);
        let mut away = lock(&core.landings.away);
        let is_its = |away: &Away| away.of.iter().any(|(of, _)| of == session);
        let project = away.iter().find(|(_, away)| is_its(away));
        let project = project.map(|(project, _)| project.clone());
        // The next try may have begun already, without showing yet.
        let tried = project.clone().map(|project| (project, Job::Install));
        if let Some(tried) = tried.and_then(|key| running.get_mut(&key)) {
            tried.halted = true;
        }
        project.and_then(|project| away.remove_entry(&project))
    };
    let Some((project, away)) = found else {
        return Ok(false);
    };
    core.db(move |db| {
        let state = read(db, &project)?;
        stored::set(
            db,
            &key(&project),
            &State {
                last: None,
                ..state
            },
        )
    })
    .await?;
    for (session, _) in away.of {
        if let Err(err) = show_now(core, &session).await {
            tracing::error!("showing that an app waits no more failed: {err:#}");
        }
    }
    Ok(true)
}

enum Tried {
    Installed {
        commit: String,
        said: String,
    },
    /// Whether the command said so itself, and the owner can do something.
    Away {
        said: String,
        by_command: bool,
    },
    Stopped,
    /// What the chat is told.
    Failed(String),
}

/// Installs the app as it is on the main branch now, for the hand-overs `ids` and for those that
/// waited for the iPhone until now.
pub(super) async fn run(runs: &Runs, ids: Vec<i64>) -> anyhow::Result<()> {
    let core = &runs.core;
    let id = runs.project.clone();
    let read = core.store.call(move |db| {
        let settings = start_settings::get(db, &id)?;
        let project = projects::get(db, &id)?;
        let merged = Runs::still_due(Job::Install, db, &ids)?;
        Ok((project, settings, merged, read(db, &id)?))
    });
    let (project, settings, merged, state) = read.await?;
    let waited = state.last.filter(|last| last.how == How::Away);
    if merged.is_empty() && waited.is_none() {
        lock(&core.landings.away).remove(&runs.project);
        return Ok(());
    }
    let has_waited = waited.is_some();
    let (mut of, tries, mut notified) = match waited {
        Some(last) => (last.of, last.tries, last.notified),
        None => (Vec::new(), 0, false),
    };
    for kept in &merged {
        of.retain(|it| it.session != kept.session);
        of.push(Kept {
            card: None,
            ..kept.clone()
        });
    }

    let due = match &project {
        Some(project) => due(core, project, &settings, state.commit.as_deref()).await,
        None => Ok(None),
    };
    let (Some(project), Some(due)) = (project, due.transpose()) else {
        if has_waited {
            keep(runs, state.commit, None).await?;
        }
        runs.did(&merged, None).await?;
        runs.shows(Vec::new(), None, &of).await;
        return Ok(());
    };

    let (stop, stopped) = oneshot::channel();
    let sessions = of.iter().map(|kept| (kept.session.clone(), kept.pull));
    runs.shows(sessions.collect(), Some(stop), &of).await;
    let tried = match due {
        _ if runs.is_halted() => Tried::Stopped,
        Ok((commit, install)) => attempt(runs, &project, &install, commit, stopped).await,
        Err(err) => {
            tracing::warn!("finding what to install failed: {err:#}");
            let said = match project.github {
                Some(_) => "what was merged could not be fetched from GitHub",
                None => "the project's main branch could not be read",
            };
            Tried::Away {
                said: said.into(),
                by_command: false,
            }
        }
    };
    let mut told = None;
    let (commit, last) = match tried {
        Tried::Installed { commit, said } => {
            runs.say_to_each(&of, &installed(&said)).await;
            (Some(commit), Some((How::Installed, said)))
        }
        Tried::Away { said, by_command } => {
            let text = format!("{APP} not installed yet: {said}. Feresa tries again by itself");
            let new = if tries == 0 { &of } else { &merged };
            runs.say_to_each(new, &text).await;
            if by_command && !notified {
                notified = true;
                phone::app_waits(core, &project.name, &said).await;
            }
            (state.commit, Some((How::Away, said)))
        }
        Tried::Stopped => {
            runs.say_to_each(&of, STOPPED).await;
            (state.commit, None)
        }
        Tried::Failed(why) => {
            told = runs.tell_one(&of, &why).await;
            runs.shows_failed(told.as_ref()).await;
            (state.commit, Some((How::Failed, String::new())))
        }
    };
    let last = last.map(|(how, said)| Last {
        of: of.clone(),
        how,
        said,
        tries: tries + 1,
        notified,
    });
    if !keep(runs, commit, last).await? {
        runs.say_to_each(&of, STOPPED).await;
    }
    runs.did(&merged, told).await?;
    runs.shows(Vec::new(), None, &of).await;
    Ok(())
}

/// `false` when the app would wait for the iPhone, but the owner pressed Stop meanwhile.
async fn keep(runs: &Runs, commit: Option<String>, last: Option<Last>) -> anyhow::Result<bool> {
    let waits = last.clone().filter(|last| last.how == How::Away);
    save(runs, commit.clone(), last).await?;
    let is_halted = {
        // Stop takes both as well, so it comes either before this or after it.
        let running = lock(&runs.core.landings.running);
        let mut away = lock(&runs.core.landings.away);
        let its = running.get(&(runs.project.clone(), Job::Install));
        let is_halted = waits.is_some() && its.is_some_and(|it| it.halted);
        match waits.filter(|_| !is_halted) {
            Some(last) => {
                let pause = runs.core.config.landing.install_again;
                let pause = match last.tries {
                    0..=SOON_TRIES => pause,
                    _ => pause * LATER,
                };
                let now = Instant::now();
                away.insert(runs.project.clone(), Away::new(&last, now, now + pause));
            }
            None => drop(away.remove(&runs.project)),
        }
        is_halted
    };
    if is_halted {
        save(runs, commit, None).await?;
    }
    Ok(!is_halted)
}

async fn save(runs: &Runs, commit: Option<String>, last: Option<Last>) -> anyhow::Result<()> {
    let key = key(&runs.project);
    let state = State { commit, last };
    let store = &runs.core.store;
    store.call(move |db| stored::set(db, &key, &state)).await
}

/// The commit that is to be installed now, and how; `None` when none is.
async fn due(
    core: &Core,
    project: &Project,
    settings: &start_settings::Kept,
    installed: Option<&str>,
) -> anyhow::Result<Option<(String, AppInstall)>> {
    if settings.app_install.is_none() && !settings.leaves_install_to_code() {
        return Ok(None);
    }
    let now = newest(core, project).await?;
    let Some(install) = holds(project, settings, &now).await? else {
        return Ok(None);
    };
    let is_changed = is_changed(project, &install, installed, &now).await;
    Ok(is_changed.then_some((now, install)))
}

/// The newest commit of the main branch on GitHub, or on this PC in a project without.
async fn newest(core: &Core, project: &Project) -> anyhow::Result<String> {
    let repo = Path::new(&project.path);
    if project.github.is_none() {
        let main = format!("refs/heads/{}", worktrees::main_here(repo).await?);
        return Ok(worktrees::rev(repo, &main).await?.trim().to_owned());
    }
    let main = match core.pull_lookups.default_of(&project.id) {
        Some(main) => main,
        // Not known yet since the core started.
        None => {
            let ask = ["ls-remote", "--symref", "origin", "HEAD"];
            let said = git::output_within(repo, &ask, FETCH_TIMEOUT).await?;
            let said = String::from_utf8_lossy(&said.stdout).into_owned();
            let head = said.lines().next().and_then(|line| line.split('\t').next());
            let main = head.and_then(|head| head.strip_prefix("ref: refs/heads/"));
            main.context("GitHub did not say which branch is the main one")?
                .to_owned()
        }
    };
    // The project's own command may fetch at the same moment, and git lets only one of two change
    // `origin/main`. Without `--refmap=` this would change that too.
    let branch = format!("+refs/heads/{main}:{FETCHED}");
    let fetch = [
        "fetch",
        "-q",
        "--no-write-fetch-head",
        "--refmap=",
        "origin",
        &branch,
    ];
    let fetched = git::output_within(repo, &fetch, FETCH_TIMEOUT).await?;
    anyhow::ensure!(
        fetched.status.success(),
        "git said: {}",
        String::from_utf8_lossy(&fetched.stderr).trim()
    );
    Ok(worktrees::rev(repo, FETCHED).await?.trim().to_owned())
}

/// Whether the app is another one than at `installed`. So it is when nobody can tell.
async fn is_changed(
    project: &Project,
    install: &AppInstall,
    installed: Option<&str>,
    now: &str,
) -> bool {
    let Some(installed) = installed else {
        return true;
    };
    let mut args = vec!["--literal-pathspecs", "diff", "--quiet", installed, now];
    args.push("--");
    args.extend(install.paths.iter().map(String::as_str));
    let compared = git::output(Path::new(&project.path), &args).await;
    !compared.is_ok_and(|it| it.status.success())
}

async fn attempt(
    runs: &Runs,
    project: &Project,
    install: &AppInstall,
    commit: String,
    mut stopped: oneshot::Receiver<()>,
) -> Tried {
    let core = &runs.core;
    let _turn = tokio::select! {
        turn = core.landings.installing.lock() => turn,
        Ok(()) = &mut stopped => return Tried::Stopped,
    };
    let made = match checkout(core, project, &commit).await {
        Ok(made) => made,
        Err(err) => {
            return Tried::Failed(format!(
                "the iPhone app was not installed, as what was merged could not be checked out: {err:#}. Find the cause and sort it out, or tell the owner. merge_when_passed then has Feresa install it again."
            ));
        }
    };
    let limit = core.config.landing.install;
    let ran = runs.run(&made.path, &install.command, None, limit, &mut stopped);
    let ran = ran.await;
    worktrees::discard(project, &made, &core.config.session_temps).await;
    let said = last_line(&ran.text);
    match ran.end {
        End::Code(0) => Tried::Installed { commit, said },
        End::Code(AWAY) => Tried::Away {
            said: match said.as_str() {
                "" => "the iPhone is not there".into(),
                _ => said,
            },
            by_command: true,
        },
        End::Stopped => Tried::Stopped,
        _ => {
            let what = "installs the iPhone app after a merge";
            Tried::Failed(ran.failed(what, project, &install.command))
        }
    }
}

/// With the files the project's sessions get besides what git brings, such as its keys.
async fn checkout(core: &Core, project: &Project, commit: &str) -> anyhow::Result<Made> {
    let folder = Path::new(&project.path);
    let name = format!("{}'s iPhone app", project.name);
    let start = core.starts.begin(folder, name, Box::new(|_| {}));
    let start = start.with_hooks(project_hooks(core, folder, false).await);
    let temps = &core.config.session_temps;
    let made = worktrees::create_detached(project, CHECKOUT, commit, temps, &start).await?;
    let id = project.id.clone();
    let copied = async {
        let settings = core.store.call(move |db| start_settings::get(db, &id));
        copied::into_worktree(folder, &made.path, &settings.await?.files, &start).await
    };
    if let Err(err) = copied.await {
        worktrees::discard(project, &made, temps).await;
        return Err(err);
    }
    Ok(made)
}

/// What the command says for the owner: one line, without the dot at its end.
fn last_line(printed: &str) -> String {
    let mut lines = printed.lines().rev().map(str::trim);
    let line = lines.find(|line| !line.is_empty()).unwrap_or_default();
    let line = line.strip_suffix('.').unwrap_or(line);
    line.chars().take(SAID_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_names_what_its_app_is_built_from_or_nothing() {
        let named = |list: &str| named_by(&format!("{NAMES}{list}")).map(|it| it.paths);
        let paths = ["ios", "Core", "scripts/mac.py"].map(str::to_owned);
        assert_eq!(named(" ios, Core,./scripts/mac.py\r"), Some(paths.into()));
        for bad in ["", "  ", " ios,,Core", " ../other", " C:\\app"] {
            assert_eq!(named(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_last_line_with_words_is_what_the_command_says() {
        assert_eq!(
            last_line("one\r\ninstalled build 7.\r\n\n"),
            "installed build 7"
        );
        assert_eq!(last_line(" \n"), "");
        assert_eq!(last_line(&"x".repeat(900)).len(), SAID_CHARS);
    }
}
