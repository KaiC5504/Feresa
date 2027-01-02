//! Pull requests that chats hand over: each is merged once all of its checks have passed, and its
//! chat hears of it again only when something is in the way. What they wait for is kept in the
//! database, so a restart carries on.

pub(crate) mod after;
pub(crate) mod install;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feresa_protocol::{
    AfterMergeStep, AppInstall, CheckState, Empty, ErrorCode, FinishCard, GithubRepo, GithubState,
    ItemBody, Landing, LandingAnswer, LandingAskParams, LandingCancelParams, LandingChanged,
    LandingCheck, NoticeKind, OnLandingChanged, OnSessionChanged, Project, ProjectId, RpcError,
    Session, SessionId, StepStatus,
};
use rusqlite::Connection;
use tokio::sync::Notify;
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::events::Outbox;
use crate::github::{self, PullNow};
use crate::router::{bad_request, conflict, internal, refuse as said};
use crate::session_work::not_here;
use crate::store::landings::{self as store, Job, Kept, Step};
use crate::store::{now_ms, projects, sessions, threads, work_through as by_itself};
use crate::{
    Core, finish, git, local_issues, lock, start_settings, trips, work_through, worktrees,
};

/// GitHub can refuse a merge for a moment, such as while it works out whether there are conflicts.
const MOST_REFUSED: u8 = 3;
const NO_GIT: &str = "This project has no git repository, so nothing is merged in it.";

#[derive(Debug, Clone)]
pub struct LandingTimes {
    /// How often GitHub is asked.
    pub look_every: Duration,
    /// How long after the hand-over GitHub may not list all of the checks yet.
    pub checks_appear: Duration,
    /// How long a repository with workflows may take to list the first run.
    pub runs_appear: Duration,
    /// How long after the hand-over GitHub may still show a failure from before a rerun.
    pub old_failures: Duration,
    /// The longest the command after a merge waits for more pull requests to be merged first.
    pub gather: Duration,
    /// How long that command may take.
    pub command: Duration,
    /// How long installing the iPhone app may take, a wait for another build on the Mac included.
    pub install: Duration,
    /// The pause before the app is tried again on an iPhone that was not there.
    pub install_again: Duration,
}

impl Default for LandingTimes {
    fn default() -> Self {
        LandingTimes {
            look_every: Duration::from_secs(15),
            checks_appear: Duration::from_secs(30),
            runs_appear: Duration::from_secs(2 * 60),
            old_failures: Duration::from_secs(45),
            gather: Duration::from_secs(10 * 60),
            command: Duration::from_secs(60 * 60),
            install: Duration::from_secs(3 * 60 * 60),
            install_again: Duration::from_secs(2 * 60),
        }
    }
}

#[derive(Default)]
pub(crate) struct Landings {
    changed: Notify,
    /// Held while one is merged, so that it is not called off in the same moment.
    acting: tokio::sync::Mutex<()>,
    /// What runs after a merge, by project.
    running: Mutex<HashMap<(ProjectId, Job), after::Running>>,
    /// The projects whose app waits for the iPhone.
    away: Mutex<HashMap<ProjectId, install::Away>>,
    /// One app at a time is built and installed, as all of them share one Mac and one iPhone.
    installing: tokio::sync::Mutex<()>,
    /// The rows GitHub could not be asked about the last time.
    troubles: Mutex<HashMap<i64, Trouble>>,
    /// What GitHub last said of each row's checks.
    checks: Mutex<HashMap<i64, Vec<LandingCheck>>>,
    /// The checks that failed for a session, by name, and the commit they failed on.
    failed: Mutex<HashMap<SessionId, (String, Vec<String>)>>,
    /// The command that ended last.
    ended: Mutex<Option<after::Printout>>,
    /// The rows whose session Feresa checks by itself right now.
    checking: Mutex<HashSet<i64>>,
}

impl Landings {
    /// How many commands and installs run, and sessions are being checked after one.
    pub(crate) fn under_way(&self) -> u32 {
        (lock(&self.running).len() + lock(&self.checking).len()) as u32
    }
}

struct Trouble {
    /// How often in a row.
    times: u8,
    why: String,
}

/// One failure can be a moment without a network.
const TROUBLE_TIMES: u8 = 2;

fn millis(time: Duration) -> i64 {
    i64::try_from(time.as_millis()).unwrap_or(i64::MAX)
}

fn shown(core: &Core, kept: &Kept) -> Option<Landing> {
    let Step::Checks { done, total, .. } = kept.step else {
        return None;
    };
    Some(Landing {
        session_id: kept.session.clone(),
        pull: Some(kept.pull?),
        merged: false,
        failed: None,
        done,
        total,
        checks: lock(&core.landings.checks)
            .get(&kept.id)
            .cloned()
            .unwrap_or_default(),
        after: None,
        trouble: None,
        needs: None,
        run: None,
    })
}

/// The bar of a session whose work is merged.
fn shown_after(session: &SessionId, pull: Option<u32>, after: AfterMergeStep) -> Landing {
    Landing {
        session_id: session.clone(),
        pull,
        merged: false,
        failed: None,
        done: 0,
        total: 0,
        checks: Vec::new(),
        after: Some(after),
        trouble: None,
        needs: None,
        run: None,
    }
}

fn trouble(core: &Core, row: i64) -> Option<String> {
    let troubles = lock(&core.landings.troubles);
    let it = troubles.get(&row)?;
    (it.times >= TROUBLE_TIMES).then(|| it.why.clone())
}

/// What the owner sees of a session whose pull requests are `kept`. Read with them in one go, so
/// that an older answer never comes after a newer one.
fn now(core: &Core, session: &SessionId, kept: &[Kept]) -> Option<Landing> {
    let mut of = kept.iter().filter(|kept| kept.session == *session);
    let waits = of.find_map(|kept| {
        let trouble = trouble(core, kept.id);
        Some(Landing {
            trouble,
            ..shown(core, kept)?
        })
    });
    let due = || {
        let mut of = kept.iter().rev().filter(|kept| kept.session == *session);
        let due = of.find(|kept| matches!(kept.step, Step::Merged { .. }))?;
        Some(shown_after(session, due.pull, AfterMergeStep::Due))
    };
    waits
        .or_else(|| after::runs_for(core, session))
        .or_else(due)
        .or_else(|| install::waits_for(core, session))
}

fn tell_windows(
    core: &Core,
    db: &Connection,
    out: &mut Outbox,
    session: &SessionId,
) -> anyhow::Result<()> {
    let now = now(core, session, &store::of_session(db, session)?);
    let session_id = session.clone();
    out.broadcast::<OnLandingChanged>(&LandingChanged { session_id, now });
    Ok(())
}

/// For what starts or ends the wait for a merge, as the session counts as working meanwhile.
fn with_waits<T>(
    db: &Connection,
    out: &mut Outbox,
    session: &SessionId,
    act: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let (done, session) = sessions::with_waits(db, session, act)?;
    if let Some(session) = session {
        out.broadcast::<OnSessionChanged>(&session);
    }
    Ok(done)
}

async fn show_now(core: &Arc<Core>, session: &SessionId) -> anyhow::Result<()> {
    let (of, session) = (core.clone(), session.clone());
    core.commit(move |db, out| tell_windows(&of, db, out, &session))
        .await
}

fn changed(kept: &Kept, now: Option<Landing>) -> LandingChanged {
    LandingChanged {
        session_id: kept.session.clone(),
        now,
    }
}

pub(crate) async fn list(core: &Core) -> Result<Vec<Landing>, RpcError> {
    let kept = core.db(|db| store::list(db)).await?;
    let mut sessions: Vec<SessionId> = kept.iter().map(|kept| kept.session.clone()).collect();
    sessions.extend(after::shown_sessions(core));
    sessions.sort_by(|a, b| a.0.cmp(&b.0));
    sessions.dedup();
    Ok(sessions
        .iter()
        .filter_map(|session| now(core, session, &kept))
        .collect())
}

/// How far a session's hand-over is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Stage {
    /// The pull request waits for its checks.
    Waits(u32),
    /// It is merged, and the project's command is due or runs.
    Merged(Option<u32>),
}

impl Stage {
    pub(crate) fn merging(self) -> Option<u32> {
        match self {
            Stage::Waits(number) => Some(number),
            Stage::Merged(_) => None,
        }
    }

    pub(crate) fn merged(self) -> Option<u32> {
        match self {
            Stage::Waits(_) => None,
            Stage::Merged(number) => number,
        }
    }

    /// What keeps the session from being safe to remove.
    pub(crate) fn left(self) -> String {
        match self {
            Stage::Waits(number) => format!("Feresa still waits to merge pull request #{number}."),
            Stage::Merged(_) => {
                "What this project runs after a merge has not ended yet.".to_owned()
            }
        }
    }
}

/// `None` once the merge and the command are done.
pub(crate) fn stage_in(kept: &[Kept]) -> Option<Stage> {
    let waits = kept.iter().find(|kept| kept.waits());
    let waits = waits.and_then(|kept| kept.pull).map(Stage::Waits);
    let mut rest = kept.iter().rev();
    let mut merged = || rest.find(|kept| matches!(kept.step, Step::Merged { .. }));
    waits.or_else(|| merged().map(|kept| Stage::Merged(kept.pull)))
}

/// What keeps a chat with nothing to do from being done: `stage_in`, and then Feresa's own check.
pub(crate) async fn busy_with(core: &Core, session: &SessionId) -> anyhow::Result<Option<Stage>> {
    let id = session.clone();
    let kept = core.store.call(move |db| store::of_session(db, &id));
    let kept = kept.await?;
    let checked = || kept.last().map(|kept| Stage::Merged(kept.pull));
    Ok(stage_in(&kept).or_else(checked))
}

/// While it is held nothing is merged, so what is read of the hand-overs stays so.
pub(crate) async fn hold(core: &Core) -> tokio::sync::MutexGuard<'_, ()> {
    core.landings.acting.lock().await
}

/// Keeps what Claude wrote for the card until nothing is to come. `false` when that is so already.
pub(crate) async fn finish_later(
    core: &Core,
    session: &SessionId,
    card: FinishCard,
) -> Result<bool, RpcError> {
    let session = session.clone();
    core.db(move |db| {
        let mut kept = store::of_session(db, &session)?;
        kept.retain(|kept| kept.step != Step::Ended);
        let Some(kept) = kept.pop() else {
            return Ok(false);
        };
        store::set_card(db, kept, Some(card))?;
        Ok(true)
    })
    .await
}

/// For a session that is deleted. What runs after a merge still does, as the work is in.
pub(crate) fn drop_waiting(
    db: &Connection,
    out: &mut Outbox,
    session: &SessionId,
) -> anyhow::Result<()> {
    if let Some(kept) = store::waiting(db, session)? {
        store::remove(db, kept.id)?;
        out.broadcast::<OnLandingChanged>(&changed(&kept, None));
    }
    Ok(())
}

/// From the owner.
pub(crate) async fn cancel(
    core: &Arc<Core>,
    params: LandingCancelParams,
) -> Result<Empty, RpcError> {
    let Some(kept) = call_off(core, &params.session_id).await? else {
        return Err(conflict("Feresa does not wait to merge this any more."));
    };
    // Or a session that works by itself would be told to go on, and hand it over again.
    core.work_throughs.owner_stopped(&kept.chat);
    let text = format!(
        "You called off the merge of #{}. Claude can hand it over again.",
        kept.pull.unwrap_or_default()
    );
    core.threads
        .say(core, &kept.chat, NoticeKind::Info, text)
        .await;
    Ok(Empty {})
}

async fn call_off(core: &Arc<Core>, session: &SessionId) -> Result<Option<Kept>, RpcError> {
    let _acting = core.landings.acting.lock().await;
    let (of, session) = (core.clone(), session.clone());
    core.change(move |db, out| {
        let kept = store::waiting(db, &session)?;
        if let Some(kept) = &kept {
            with_waits(db, out, &session, || store::remove(db, kept.id))?;
            tell_windows(&of, db, out, &session)?;
        }
        Ok(kept)
    })
    .await
}

/// From the chat's Claude, which reads the answer.
pub(crate) async fn ask(
    core: &Arc<Core>,
    params: LandingAskParams,
) -> Result<LandingAnswer, RpcError> {
    let thread = core.chat(&params.thread_id).await?;
    let (session, _working) = core.work_in(&thread.session_id).await?;
    let text = if params.cancel {
        match call_off(core, &session.id).await?.and_then(|it| it.pull) {
            Some(number) => format!("Feresa does not merge #{number} any more."),
            None => "Feresa was not waiting to merge anything of this session.".into(),
        }
    } else {
        hand_over(core, &session, params).await?
    };
    Ok(LandingAnswer { text })
}

async fn hand_over(
    core: &Arc<Core>,
    session: &Session,
    params: LandingAskParams,
) -> Result<String, RpcError> {
    let (subject, body) = (params.subject.trim(), params.body.trim());
    if subject.is_empty() || subject.contains('\n') || body.is_empty() {
        return Err(bad_request(
            "Give the merge commit a subject of one line and a body.",
        ));
    }
    local_issues::look_for_remote(core, &session.project_id).await?;
    let project = core.project(&session.project_id).await?;
    if !git::is_repo(Path::new(&project.path)) {
        return Err(conflict(NO_GIT));
    }
    let folder = Path::new(session.folder());
    let head = git::text(folder, &["rev-parse", "HEAD"]);
    let head = head.await.map_err(internal)?.trim().to_owned();
    let id = session.project_id.clone();
    let settings = core.db(move |db| start_settings::get(db, &id)).await?;
    let install = install::known(core, &project, &settings, Some(&head)).await;
    let install = install.map_err(internal)?;
    let follows = follows(&settings, install.as_ref());
    let mut kept = Kept {
        id: 0,
        project: session.project_id.clone(),
        session: session.id.clone(),
        chat: params.thread_id,
        pull: None,
        head,
        subject: subject.to_owned(),
        body: body.to_owned(),
        step: Step::merged(now_ms(), install.is_some()),
        card: None,
    };

    let now = match &project.github {
        Some(repo) => match github::session_pull_now(core, session).await? {
            Some(pull) => Some((
                pull.number,
                github::pull_now(core, repo, pull.number).await?,
            )),
            None => None,
        },
        None => None,
    };
    if let Some((number, now)) = &now
        && now.state == GithubState::Open
    {
        if now.cross_repo {
            return Err(conflict(format!(
                "#{number} comes from a fork, so Feresa does not merge it by itself. Ask the owner."
            )));
        }
        if now.head != kept.head {
            return Err(conflict(format!(
                "#{number} ends at {} on GitHub and this session's branch at {}. Push first, or call this again in a moment if you just did.",
                short(&now.head),
                short(&kept.head)
            )));
        }
        kept.pull = Some(*number);
        kept.step = Step::Checks {
            since_ms: now_ms(),
            done: 0,
            total: 0,
            refused: 0,
        };
        keep(core, kept).await?;
        let after = match follows {
            Some(follows) => format!("After the merge Feresa does the rest by itself. {follows}"),
            None => "Nothing runs after a merge in this project. If something has to, such as a build or the install of an iPhone app, suggest it with propose_after_merge.".into(),
        };
        return Ok(format!(
            "Feresa merges #{number} once all of its checks have passed. Do not wait for them or look at them: say that it merges by itself and end your turn. Feresa writes in this chat if a check fails or the merge does not work. A push after this needs merge_when_passed again. Never say now that the session is safe to remove or can be deleted. If its work is finished, call finish_session now, before you end your turn: Feresa checks it once the merge and what follows it are done, and shows the owner then that it is safe to remove. {after}"
        ));
    }

    let merged = now.filter(|(_, now)| now.state == GithubState::Merged && now.head == kept.head);
    kept.pull = merged.map(|(number, _)| number);
    let mut beside = String::new();
    if project.github.is_none() {
        beside = ensure_on_main_here(&project, session).await?;
    } else if kept.pull.is_none() && !is_on_main(core, session, &kept.head).await? {
        return Err(conflict(
            "This session's branch has no open pull request, and its work is not on the main branch. Push it and open a pull request first.",
        ));
    }
    let Some(follows) = follows else {
        return Ok(format!(
            "This work is on the main branch already, and nothing runs after a merge in this project.{beside}"
        ));
    };
    keep(core, kept).await?;
    Ok(format!(
        "This work is on the main branch already. Feresa now does what follows a merge in this project. {follows}\nDo not wait for it: Feresa writes in this chat if it fails. If the work is finished, call finish_session now: Feresa shows the owner that the session is safe to remove once that has ended, and never say so before.{beside}"
    ))
}

/// What Claude is told of what follows a merge; `None` when nothing does.
fn follows(settings: &start_settings::Kept, install: Option<&AppInstall>) -> Option<String> {
    let command = settings.after_merge.as_ref().map(|command| {
        format!("It runs this project's command, so do not run it yourself: {command}")
    });
    let install = install.map(|install| {
        let when = match install.paths.is_empty() {
            true => String::new(),
            false => format!(" if the merge changes {}", install.paths.join(", ")),
        };
        format!("It builds and installs the iPhone app{when}, and waits for the iPhone when it is not there. So do not install the app yourself, also where your instructions say to after every change: the owner would get it twice.")
    });
    let told: Vec<String> = command.into_iter().chain(install).collect();
    (!told.is_empty()).then(|| told.join("\n"))
}

fn short(commit: &str) -> &str {
    commit.get(..7).unwrap_or(commit)
}

/// Whether the commit is in the main branch, as `origin` was when this was last pushed or fetched.
async fn is_on_main(core: &Core, session: &Session, head: &str) -> Result<bool, RpcError> {
    let Some(main) = core.pull_lookups.default_of(&session.project_id) else {
        return Ok(false);
    };
    let main = format!("refs/remotes/origin/{main}");
    let args = ["merge-base", "--is-ancestor", head, &main];
    let said = git::output(Path::new(session.folder()), &args).await;
    Ok(said.map_err(internal)?.status.success())
}

/// Without GitHub, work counts as merged once it is in the main branch on this PC. Answers what
/// Claude is told of files it may have left out.
async fn ensure_on_main_here(project: &Project, session: &Session) -> Result<String, RpcError> {
    let folder = Path::new(session.folder());
    let main = worktrees::main_here(Path::new(&project.path)).await;
    let main = main.map_err(internal)?;
    let uncommitted = github::uncommitted(folder).await?;
    // In the project's own folder they may be the owner's.
    let its_own = session.worktree.is_some() || session.works_in.is_some();
    let is_in = worktrees::is_work_in(folder, "HEAD", &main).await;
    let left = if its_own && uncommitted > 0 {
        "all committed"
    } else if !is_in.map_err(internal)? {
        "in it yet"
    } else {
        return Ok(match uncommitted {
            0 => String::new(),
            n => format!(
                "\nNot committed in {}, so not part of this: {n} file{}. If they are this session's, commit them and call merge_when_passed again.",
                folder.display(),
                if n == 1 { "" } else { "s" }
            ),
        });
    };
    Err(conflict(format!(
        "This project has no GitHub repository, so work counts as merged once it is in {main} on this PC, and this session's is not {left}. Commit it, bring it into {main}, then call merge_when_passed again."
    )))
}

/// In place of what the session handed over before and still waits.
async fn keep(core: &Arc<Core>, kept: Kept) -> Result<(), RpcError> {
    let _acting = core.landings.acting.lock().await;
    let of = core.clone();
    core.change(move |db, out| {
        with_waits(db, out, &kept.session, || {
            if let Some(before) = store::waiting(db, &kept.session)? {
                store::remove(db, before.id)?;
            }
            store::add(db, &kept)
        })?;
        // It may have been found safe before this.
        if let Some(session) = sessions::set_safe_to_remove(db, &kept.session, false)? {
            out.broadcast::<OnSessionChanged>(&session);
        }
        tell_windows(&of, db, out, &kept.session)
    })
    .await?;
    core.landings.changed.notify_one();
    Ok(())
}

pub(crate) async fn keep_going(core: Arc<Core>) {
    core.all_taken_back().await;
    install::take_up(&core).await;
    let mut commands = JoinSet::new();
    loop {
        while commands.try_join_next().is_some() {}
        let all = core.store.call(|db| store::list(db)).await;
        let all = all.unwrap_or_else(|err| {
            tracing::error!("reading the pull requests to merge failed: {err:#}");
            Vec::new()
        });
        let waits = all.iter().filter(|kept| kept.waits()).cloned();
        let looks = waits.map(async |kept| {
            let number = kept.pull;
            let (id, session) = (kept.id, kept.session.clone());
            let failed = look(&core, kept)
                .await
                .err()
                .map(|err| internal(err).message);
            if let Some(why) = &failed {
                tracing::warn!(number, "looking at a pull request to merge failed: {why}");
            }
            if note(&core, id, failed)
                && let Err(err) = show_now(&core, &session).await
            {
                tracing::error!("showing that GitHub cannot be asked failed: {err:#}");
            }
        });
        futures_util::future::join_all(looks).await;
        // Read again, as some may be merged now.
        let read = core.store.call(|db| {
            let all = store::list(db)?;
            let mut stuck = HashSet::new();
            for kept in all.iter().filter(|kept| kept.waits()) {
                let session = sessions::get(db, &kept.session)?;
                if session.is_some_and(|it| not_here(&it.place).is_some()) {
                    stuck.insert(kept.id);
                }
            }
            Ok((all, stuck))
        });
        match read.await {
            Ok((all, mut stuck)) => {
                let is_kept = |id: &i64| all.iter().any(|it| it.id == *id);
                lock(&core.landings.troubles).retain(|id, _| is_kept(id));
                lock(&core.landings.checks).retain(|id, _| is_kept(id));
                stuck.extend(
                    all.iter()
                        .map(|it| it.id)
                        .filter(|id| trouble(&core, *id).is_some()),
                );
                after::start_due(&core, &all, &stuck, &mut commands);
                check_ended(&core, all, &mut commands);
            }
            Err(err) => tracing::error!("reading what follows a merge failed: {err:#}"),
        }
        let look = tokio::time::sleep(core.config.landing.look_every);
        let next_try = install::next_try(&core);
        let try_again = tokio::time::sleep_until(next_try.unwrap_or_else(Instant::now));
        tokio::select! {
            () = core.landings.changed.notified() => {}
            () = look, if !all.is_empty() => {}
            () = try_again, if next_try.is_some() => {}
        }
    }
}

async fn look(core: &Arc<Core>, kept: Kept) -> anyhow::Result<()> {
    let (Some(number), Step::Checks { since_ms, .. }) = (kept.pull, kept.step.clone()) else {
        return Ok(());
    };
    let id = kept.session.clone();
    let Some(session) = core.store.call(move |db| sessions::get(db, &id)).await? else {
        return end(core, &kept, None, Way::Quiet).await.map(drop);
    };
    if not_here(&session.place).is_some() {
        return Ok(());
    }
    let project = core.project(&kept.project).await.map_err(said)?;
    let Some(repo) = project.github else {
        return Ok(());
    };
    let now = match github::pull_now(core, &repo, number).await {
        Ok(now) => now,
        Err(err) if err.code == ErrorCode::NotFound => {
            let why = format!("#{number} is not on GitHub any more.");
            return give_back(core, &kept, &why, Way::Quiet).await;
        }
        Err(err) => return Err(said(err)),
    };
    match now.state {
        GithubState::Open => {}
        GithubState::Merged => {
            let text = format!("#{number} is merged");
            return merged(core, kept, &session, text).await;
        }
        _ => {
            let why = format!("#{number} was closed without being merged.");
            return give_back(core, &kept, &why, Way::Quiet).await;
        }
    }
    if now.head != kept.head {
        // A chat that pushes again hands it over again in the same turn.
        if core.threads.doing(&kept.chat).await.turn.is_some() {
            return Ok(());
        }
        let why = format!(
            "#{number} was not merged: it has newer commits than the one you handed over. If they belong in it, call merge_when_passed again."
        );
        return give_back(core, &kept, &why, Way::not_merged(number)).await;
    }
    let Some(kept) = count(core, kept, &now).await? else {
        return Ok(());
    };
    let age = now_ms() - since_ms;
    match verdict(core, &repo, &now, &session, age).await? {
        Verdict::Wait => Ok(()),
        Verdict::Failed(failed) => {
            let names = failed.join(", ");
            let first = failed.first().map_or("a check", String::as_str);
            let way = Way::Failed(format!("Failed: {}", own_name(first)));
            lock(&core.landings.failed).insert(kept.session.clone(), (now.head.clone(), failed));
            let why = format!(
                "#{number} was not merged, as these checks failed: {names}. Read their logs and fix the cause, push, and call merge_when_passed again. Only when the change cannot be the cause, have the failed jobs run again first."
            );
            give_back(core, &kept, &why, way).await
        }
        Verdict::Passed => merge(core, &repo, kept, &session).await,
    }
}

/// Keeps whether GitHub could be asked, and says whether that changes what the owner sees.
fn note(core: &Core, row: i64, failed: Option<String>) -> bool {
    let before = trouble(core, row);
    {
        let mut troubles = lock(&core.landings.troubles);
        let times = troubles.remove(&row).map_or(0, |it| it.times);
        if let Some(why) = failed {
            let times = times.saturating_add(1);
            troubles.insert(row, Trouble { times, why });
        }
    }
    before != trouble(core, row)
}

/// A check is listed with its workflow's name before its own.
fn own_name(name: &str) -> &str {
    name.split_once(" / ").map_or(name, |(_, its)| its)
}

/// Keeps what GitHub says of the checks, and answers whether that is new.
fn note_checks(core: &Core, kept: &Kept, now: &PullNow) -> bool {
    let failed = lock(&core.landings.failed).get(&kept.session).cloned();
    let failed = failed.filter(|(head, _)| *head == now.head);
    let failed = failed.map(|(_, names)| names).unwrap_or_default();
    let mut checks: Vec<_> = now.checks.checks.iter().collect();
    checks.sort_by_key(|it| {
        let at = failed.iter().position(|name| *name == it.name);
        at.unwrap_or(failed.len())
    });
    let checks = checks.into_iter().map(|it| LandingCheck {
        name: own_name(&it.name).to_owned(),
        state: it.state,
        again: it.state == CheckState::Pending && failed.contains(&it.name),
    });
    let checks: Vec<LandingCheck> = checks.collect();
    let before = lock(&core.landings.checks).insert(kept.id, checks.clone());
    before.unwrap_or_default() != checks
}

/// Keeps how far the checks are; `None` when it does not wait any more.
async fn count(core: &Arc<Core>, mut kept: Kept, now: &PullNow) -> anyhow::Result<Option<Kept>> {
    let checks = &now.checks.checks;
    let ended = checks.iter().filter(|it| it.state != CheckState::Pending);
    let counted = (ended.count() as u32, checks.len() as u32);
    let told = note_checks(core, &kept, now);
    let Step::Checks { done, total, .. } = &mut kept.step else {
        return Ok(None);
    };
    let is_new = told || (*done, *total) != counted;
    (*done, *total) = counted;
    let of = core.clone();
    core.commit(move |db, out| {
        if !store::set(db, &kept)? {
            return Ok(None);
        }
        if is_new {
            tell_windows(&of, db, out, &kept.session)?;
        }
        Ok(Some(kept))
    })
    .await
}

enum Verdict {
    Wait,
    Passed,
    /// The names of the checks, the first to end first: one that sums up the others ends last.
    Failed(Vec<String>),
}

async fn verdict(
    core: &Core,
    repo: &GithubRepo,
    now: &PullNow,
    session: &Session,
    age_ms: i64,
) -> anyhow::Result<Verdict> {
    let named = now.checks.checks.iter();
    let named = named.filter(|check| check.state == CheckState::Failure);
    let mut named: Vec<_> = named.collect();
    named.sort_by_key(|check| check.completed_ms.unwrap_or(i64::MAX));
    let named: Vec<String> = named.iter().map(|check| check.name.clone()).collect();
    let summary = now.checks.summary.as_ref();
    let failed = !named.is_empty() || summary.is_some_and(|all| all.failed > 0);
    let pending = now
        .checks
        .checks
        .iter()
        .any(|check| check.state == CheckState::Pending)
        || summary.is_some_and(|all| all.pending > 0);
    if pending {
        return Ok(Verdict::Wait);
    }
    let times = &core.config.landing;
    let runs = github::workflow_runs(core, repo, &now.head)
        .await
        .map_err(said)?;
    if runs.going > 0 {
        return Ok(Verdict::Wait);
    }
    if failed || !runs.failed.is_empty() {
        let old = age_ms < millis(times.old_failures);
        return Ok(match old {
            true => Verdict::Wait,
            false if named.is_empty() => Verdict::Failed(runs.failed),
            false => Verdict::Failed(named),
        });
    }
    let may_come = runs.count == 0 && github::has_workflows(Path::new(session.folder()));
    if age_ms < millis(times.checks_appear) || (may_come && age_ms < millis(times.runs_appear)) {
        return Ok(Verdict::Wait);
    }
    Ok(Verdict::Passed)
}

async fn merge(
    core: &Arc<Core>,
    repo: &GithubRepo,
    mut kept: Kept,
    session: &Session,
) -> anyhow::Result<()> {
    let number = kept.pull.unwrap_or_default();
    let acting = core.landings.acting.lock().await;
    let (id, of) = (kept.id, kept.session.clone());
    let still = core.store.call(move |db| store::waiting(db, &of)).await?;
    if still.is_none_or(|still| still.id != id) {
        return Ok(());
    }
    let text = (kept.subject.as_str(), kept.body.as_str());
    let done = github::merge(core, repo, number, &kept.head, text).await;
    // An answer that was lost is no merge that failed.
    let is_merged = match &done {
        Ok(()) => true,
        Err(_) => github::pull_now(core, repo, number)
            .await
            .is_ok_and(|now| now.state == GithubState::Merged),
    };
    drop(acting);
    if is_merged {
        let text = match kept.step {
            Step::Checks { total: 0, .. } => format!("Merged #{number}"),
            _ => format!("Merged #{number}, as all of its checks have passed"),
        };
        return merged(core, kept, session, text).await;
    }
    let Step::Checks { refused, .. } = &mut kept.step else {
        return Ok(());
    };
    *refused += 1;
    if *refused < MOST_REFUSED {
        return core
            .store
            .call(move |db| store::set(db, &kept))
            .await
            .map(drop);
    }
    let why = done.err().map(|err| err.message).unwrap_or_default();
    let why = format!(
        "#{number} was not merged, as GitHub refused it. {why} Put that right, push, and call merge_when_passed again."
    );
    give_back(core, &kept, &why, Way::not_merged(number)).await
}

/// What the bar shows of an end before it goes.
enum Way {
    Merged,
    /// In these words.
    Failed(String),
    Quiet,
}

impl Way {
    fn not_merged(number: u32) -> Way {
        Way::Failed(format!("#{number} not merged"))
    }
}

/// Nothing is left to wait for. `next` is what it is kept as from now on. `false` when it was not
/// kept any more.
async fn end(core: &Arc<Core>, kept: &Kept, next: Option<Step>, way: Way) -> anyhow::Result<bool> {
    let (of, mut kept) = (core.clone(), kept.clone());
    let last = shown(core, &kept).and_then(|it| match way {
        Way::Merged => Some(Landing { merged: true, ..it }),
        Way::Failed(said) => Some(Landing {
            failed: Some(said),
            ..it
        }),
        Way::Quiet => None,
    });
    core.commit(move |db, out| {
        if let Some(next) = &next {
            kept.step = next.clone();
        }
        let was = with_waits(db, out, &kept.session, || match next {
            Some(_) => store::set(db, &kept),
            None => store::remove(db, kept.id),
        })?;
        if was {
            if last.is_some() {
                out.broadcast::<OnLandingChanged>(&changed(&kept, last));
            }
            tell_windows(&of, db, out, &kept.session)?;
        }
        Ok(was)
    })
    .await
}

/// `text` is the line the chat gets.
async fn merged(
    core: &Arc<Core>,
    kept: Kept,
    session: &Session,
    text: String,
) -> anyhow::Result<()> {
    let number = kept.pull.unwrap_or_default();
    let of = kept.clone();
    let read = core.store.call(move |db| {
        let settings = start_settings::get(db, &of.project)?;
        let by_itself = by_itself::is_by_itself(db, &of.session)?;
        let now = store::get(db, of.id)?;
        let finished = now.is_some_and(|now| now.card.is_some());
        let project = projects::get(db, &of.project)?;
        Ok((settings, project, by_itself, finished))
    });
    let (settings, project, by_itself, finished) = read.await?;
    let install = match &project {
        Some(project) => install::known(core, project, &settings, Some(&kept.head)).await,
        None => Ok(None),
    };
    let install = install.unwrap_or_else(|err| {
        tracing::error!("whether the merge is to be installed cannot be told: {err:#}");
        None
    });
    let installs = match &project {
        Some(project) if install.is_none() => {
            let asked = install::may_be_named(core, project, &settings, &kept.head).await;
            asked.unwrap_or_else(|err| {
                tracing::error!("whether the project has an iPhone app cannot be told: {err:#}");
                false
            })
        }
        _ => install.is_some(),
    };
    let is_due = installs || settings.after_merge.is_some();
    let due = is_due.then(|| Step::merged(now_ms(), installs));
    if by_itself && !finished {
        // Told while it still counts as waiting, or it would be asked to go on in between.
        github::link_session_pull_or_log(core, &session.id).await;
        let text = format!(
            "#{number} is merged. Call finish_session now, with completed and how_to_test."
        );
        let told = tell(core, &kept, &text).await;
        end(core, &kept, due, Way::Merged).await?;
        settle_fix(core, session).await;
        return told.map_err(said);
    }
    if !end(core, &kept, Some(due.unwrap_or(Step::Ended)), Way::Merged).await? {
        return Ok(());
    }
    settle_fix(core, session).await;
    github::link_session_pull_or_log(core, &session.id).await;
    core.threads
        .say(core, &kept.chat, NoticeKind::Info, text)
        .await;
    Ok(())
}

/// Only once the pull request no longer counts as waiting: what its Claude says before that is found
/// here, and what it says later stands at once.
async fn settle_fix(core: &Core, session: &Session) {
    if let Err(err) = trips::fix::merged(core, &session.id).await {
        tracing::error!("what the merge fixed stays on the list: {err:#}");
    }
}

/// Checks each session with nothing more to come, unless it is being checked already.
fn check_ended(core: &Arc<Core>, all: Vec<Kept>, checks: &mut JoinSet<()>) {
    for kept in all.into_iter().filter(|kept| kept.step == Step::Ended) {
        if !lock(&core.landings.checking).insert(kept.id) {
            continue;
        }
        let checking = Checking(core.clone(), kept.id);
        checks.spawn(async move {
            if let Err(err) = check(&checking.0, kept).await {
                tracing::error!("checking a session after its merge failed: {err:#}");
            }
        });
    }
}

struct Checking(Arc<Core>, i64);

impl Drop for Checking {
    fn drop(&mut self) {
        lock(&self.0.landings.checking).remove(&self.1);
    }
}

/// Shows that the session is safe to remove, or wakes its chat with what is left. The row stays
/// until one of the two is done, so a core that stops in between leaves it to the next one.
async fn check(core: &Arc<Core>, kept: Kept) -> anyhow::Result<()> {
    let of = kept.clone();
    let read = core.store.call(move |db| {
        let all = store::of_session(db, &of.session)?;
        let card = all.iter().find(|it| it.id == of.id);
        let card = card.and_then(|it| it.card.clone());
        let session = sessions::get(db, &of.session)?;
        let (Some(card), Some(session)) = (card, session) else {
            // Claude had not finished it, or works on it again.
            store::remove(db, of.id)?;
            return Ok(None);
        };
        if let Some(newer) = all.into_iter().next_back().filter(|it| it.id != of.id) {
            // It handed over more meanwhile, and is checked after that.
            if newer.card.is_none() {
                store::set_card(db, newer, Some(card))?;
            }
            store::remove(db, of.id)?;
            return Ok(None);
        }
        let chats = threads::list(db, &of.session)?;
        Ok(Some((card, session, chats)))
    });
    let Some((card, session, chats)) = read.await? else {
        return Ok(());
    };
    if not_here(&session.place).is_some() {
        return Ok(());
    }
    for chat in chats {
        // Such as Claude still writing its report. Looked at again once it has ended its turn.
        if core.threads.doing(&chat.id).await.turn.is_some() {
            return Ok(());
        }
    }
    let why = match finish::by_itself(core, &kept.session, kept.id).await {
        Ok(None) => return Ok(()),
        Ok(Some(report)) if report.safe => {
            let body = ItemBody::SafeToRemove {
                summary: card.summary,
                facts: report.facts,
                still_here: report.still_here,
                completed: card.completed,
                how_to_test: card.how_to_test,
                status: StepStatus::Done,
            };
            core.threads.show(core, &kept.chat, body).await;
            return Ok(());
        }
        Ok(Some(report)) => report.left.join("\n- "),
        Err(err) => err.message,
    };
    let text = format!(
        "The merge is done, but this session is not safe to remove yet:\n- {why}\nSort that out and call finish_session again."
    );
    give_back(core, &kept, &text, Way::Quiet).await
}

/// Wakes the chat with what is in the way. It is told first, as a core that stops in between tells
/// it twice then and not never.
async fn give_back(core: &Arc<Core>, kept: &Kept, why: &str, way: Way) -> anyhow::Result<()> {
    let told = tell(core, kept, why).await;
    let way = if told.is_ok() { way } else { Way::Quiet };
    end(core, kept, None, way).await?;
    told.map_err(said)
}

/// Writes in the chat as the owner would, so that its Claude goes on.
async fn tell(core: &Arc<Core>, kept: &Kept, text: &str) -> Result<(), RpcError> {
    let text = format!("From Feresa: {text}");
    work_through::tell(core, &kept.project, &kept.chat, text).await
}
