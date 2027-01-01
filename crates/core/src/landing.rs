//! Pull requests that chats hand over: each is merged once all of its checks have passed, and its
//! chat hears of it again only when something is in the way. What they wait for is kept in the
//! database, so a restart carries on.

pub(crate) mod after;

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feresa_protocol::{
    CheckState, Empty, ErrorCode, GithubRepo, GithubState, Landing, LandingAnswer,
    LandingAskParams, LandingCancelParams, LandingChanged, NoticeKind, OnLandingChanged, ProjectId,
    RpcError, Session, SessionId,
};
use tokio::sync::Notify;
use tokio::task::JoinSet;

use crate::github::{self, PullNow};
use crate::router::{bad_request, conflict, github_unavailable, internal};
use crate::session_work::not_here;
use crate::store::landings::{self as store, Kept, Step};
use crate::store::{now_ms, sessions, work_through as by_itself};
use crate::{Core, git, lock, start_settings, work_through};

/// GitHub can refuse a merge for a moment, such as while it works out whether there are conflicts.
const MOST_REFUSED: u8 = 3;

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
        }
    }
}

#[derive(Default)]
pub(crate) struct Landings {
    changed: Notify,
    /// Held while one is merged, so that it is not called off in the same moment.
    acting: tokio::sync::Mutex<()>,
    /// The projects whose command runs.
    running: Mutex<HashSet<ProjectId>>,
}

impl Landings {
    /// How many projects' commands run.
    pub(crate) fn under_way(&self) -> u32 {
        lock(&self.running).len() as u32
    }
}

fn millis(time: Duration) -> i64 {
    i64::try_from(time.as_millis()).unwrap_or(i64::MAX)
}

fn shown(kept: &Kept) -> Option<Landing> {
    let Step::Checks { done, total, .. } = kept.step else {
        return None;
    };
    Some(Landing {
        session_id: kept.session.clone(),
        pull: kept.pull?,
        done,
        total,
    })
}

fn changed(kept: &Kept, now: Option<Landing>) -> LandingChanged {
    LandingChanged {
        session_id: kept.session.clone(),
        now,
    }
}

pub(crate) async fn list(core: &Core) -> Result<Vec<Landing>, RpcError> {
    let kept = core.db(|db| store::list(db)).await?;
    Ok(kept.iter().filter_map(shown).collect())
}

/// The pull request of the session that waits for its checks.
pub(crate) async fn waiting(core: &Core, session: &SessionId) -> anyhow::Result<Option<u32>> {
    let id = session.clone();
    let kept = core.store.call(move |db| store::waiting(db, &id)).await?;
    Ok(kept.and_then(|kept| kept.pull))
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

async fn call_off(core: &Core, session: &SessionId) -> Result<Option<Kept>, RpcError> {
    let _acting = core.landings.acting.lock().await;
    let session = session.clone();
    core.change(move |db, out| {
        let kept = store::waiting(db, &session)?;
        if let Some(kept) = &kept {
            store::remove(db, kept.id)?;
            out.broadcast::<OnLandingChanged>(&changed(kept, None));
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
    let project = core.project(&session.project_id).await?;
    let repo = project.github.ok_or_else(|| {
        github_unavailable("This project has no GitHub repository, so there is no pull request.")
    })?;
    let folder = Path::new(session.folder());
    let head = git::text(folder, &["rev-parse", "HEAD"]);
    let head = head.await.map_err(internal)?.trim().to_owned();
    let command = {
        let id = session.project_id.clone();
        let settings = core.db(move |db| start_settings::get(db, &id));
        settings.await?.after_merge
    };
    let mut kept = Kept {
        id: 0,
        project: session.project_id.clone(),
        session: session.id.clone(),
        chat: params.thread_id,
        pull: None,
        head,
        subject: subject.to_owned(),
        body: body.to_owned(),
        step: Step::Merged { at_ms: now_ms() },
    };

    let pull = github::session_pull_now(core, session).await?;
    let now = match &pull {
        Some(pull) => Some((
            pull.number,
            github::pull_now(core, &repo, pull.number).await?,
        )),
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
        let after = match command {
            Some(command) => format!(
                "After the merge Feresa runs this project's command, so do not run it yourself: {command}"
            ),
            None => "Nothing runs after a merge in this project. If something has to, such as a build, suggest it with propose_after_merge.".into(),
        };
        return Ok(format!(
            "Feresa merges #{number} once all of its checks have passed. Do not wait for them or look at them: say that it merges by itself and end your turn. Feresa writes in this chat if a check fails or the merge does not work. A push after this needs merge_when_passed again. {after}"
        ));
    }

    let merged = now.filter(|(_, now)| now.state == GithubState::Merged && now.head == kept.head);
    kept.pull = merged.map(|(number, _)| number);
    if kept.pull.is_none() && !is_on_main(core, session, &kept.head).await? {
        return Err(conflict(
            "This session's branch has no open pull request, and its work is not on the main branch. Push it and open a pull request first.",
        ));
    }
    let Some(command) = command else {
        return Ok("This work is on the main branch already, and nothing runs after a merge in this project.".into());
    };
    keep(core, kept).await?;
    Ok(format!(
        "This work is on the main branch already. Feresa now runs what this project runs after a merge, so do not run it yourself: {command}\nDo not wait for it: Feresa writes in this chat if it fails."
    ))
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

/// In place of what the session handed over before and still waits.
async fn keep(core: &Core, kept: Kept) -> Result<(), RpcError> {
    let _acting = core.landings.acting.lock().await;
    core.change(move |db, out| {
        if let Some(before) = store::waiting(db, &kept.session)? {
            store::remove(db, before.id)?;
        }
        store::add(db, &kept)?;
        if let Some(now) = shown(&kept) {
            out.broadcast::<OnLandingChanged>(&changed(&kept, Some(now)));
        }
        Ok(())
    })
    .await?;
    core.landings.changed.notify_one();
    Ok(())
}

pub(crate) async fn keep_going(core: Arc<Core>) {
    core.all_taken_back().await;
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
            if let Err(err) = look(&core, kept).await {
                tracing::warn!(number, "looking at a pull request to merge failed: {err:#}");
            }
        });
        futures_util::future::join_all(looks).await;
        // Read again, as some may be merged now.
        match core.store.call(|db| store::list(db)).await {
            Ok(all) => after::start_due(&core, &all, &mut commands),
            Err(err) => tracing::error!("reading what follows a merge failed: {err:#}"),
        }
        let look = tokio::time::sleep(core.config.landing.look_every);
        tokio::select! {
            () = core.landings.changed.notified() => {}
            () = look, if !all.is_empty() => {}
        }
    }
}

async fn look(core: &Arc<Core>, kept: Kept) -> anyhow::Result<()> {
    let (Some(number), Step::Checks { since_ms, .. }) = (kept.pull, kept.step.clone()) else {
        return Ok(());
    };
    let id = kept.session.clone();
    let Some(session) = core.store.call(move |db| sessions::get(db, &id)).await? else {
        return finish(core, &kept, None).await.map(drop);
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
            return give_back(core, &kept, &why).await;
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
            return give_back(core, &kept, &why).await;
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
        return give_back(core, &kept, &why).await;
    }
    let Some(kept) = count(core, kept, &now).await? else {
        return Ok(());
    };
    let age = now_ms() - since_ms;
    match verdict(core, &repo, &now, &session, age).await? {
        Verdict::Wait => Ok(()),
        Verdict::Failed(names) => {
            let why = format!(
                "#{number} was not merged, as these checks failed: {names}. Read their logs and fix the cause, push, and call merge_when_passed again. Only when the change cannot be the cause, have the failed jobs run again first."
            );
            give_back(core, &kept, &why).await
        }
        Verdict::Passed => merge(core, &repo, kept, &session).await,
    }
}

fn said(err: RpcError) -> anyhow::Error {
    anyhow::anyhow!(err.message)
}

/// Keeps how far the checks are; `None` when it does not wait any more.
async fn count(core: &Core, mut kept: Kept, now: &PullNow) -> anyhow::Result<Option<Kept>> {
    let checks = &now.checks.checks;
    let ended = checks.iter().filter(|it| it.state != CheckState::Pending);
    let counted = (ended.count() as u32, checks.len() as u32);
    let Step::Checks { done, total, .. } = &mut kept.step else {
        return Ok(None);
    };
    let is_new = (*done, *total) != counted;
    (*done, *total) = counted;
    core.commit(move |db, out| {
        if !store::set(db, &kept)? {
            return Ok(None);
        }
        if is_new {
            out.broadcast::<OnLandingChanged>(&changed(&kept, shown(&kept)));
        }
        Ok(Some(kept))
    })
    .await
}

enum Verdict {
    Wait,
    Passed,
    /// The names of the checks.
    Failed(String),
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
    let named: Vec<&str> = named.map(|check| check.name.as_str()).collect();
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
            false if named.is_empty() => Verdict::Failed(runs.failed.join(", ")),
            false => Verdict::Failed(named.join(", ")),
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
    give_back(core, &kept, &why).await
}

/// Nothing is left to wait for. `next` is what it is kept as from now on. `false` when it was
/// not kept any more.
async fn finish(core: &Core, kept: &Kept, next: Option<Step>) -> anyhow::Result<bool> {
    let mut kept = kept.clone();
    core.commit(move |db, out| {
        let was = match next {
            Some(next) => {
                kept.step = next;
                store::set(db, &kept)?
            }
            None => store::remove(db, kept.id)?,
        };
        if was {
            out.broadcast::<OnLandingChanged>(&changed(&kept, None));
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
    let (project, id) = (kept.project.clone(), kept.session.clone());
    let read = core.store.call(move |db| {
        let settings = start_settings::get(db, &project)?;
        Ok((settings.after_merge, by_itself::is_by_itself(db, &id)?))
    });
    let (command, by_itself) = read.await?;
    let next = command.is_some().then(|| Step::Merged { at_ms: now_ms() });
    if by_itself {
        // Told while it still counts as waiting, or it would be asked to go on in between.
        github::link_session_pull_or_log(core, &session.id).await;
        let text = format!(
            "#{number} is merged. Call finish_session now, with completed and how_to_test."
        );
        let told = tell(core, &kept, &text).await;
        finish(core, &kept, next).await?;
        return told.map_err(said);
    }
    if !finish(core, &kept, next).await? {
        return Ok(());
    }
    github::link_session_pull_or_log(core, &session.id).await;
    core.threads
        .say(core, &kept.chat, NoticeKind::Info, text)
        .await;
    Ok(())
}

/// Wakes the chat with what is in the way. It is told first, as a core that stops in between tells
/// it twice then and not never.
async fn give_back(core: &Arc<Core>, kept: &Kept, why: &str) -> anyhow::Result<()> {
    let told = tell(core, kept, why).await;
    finish(core, kept, None).await?;
    told.map_err(said)
}

/// Writes in the chat as the owner would, so that its Claude goes on.
async fn tell(core: &Arc<Core>, kept: &Kept, text: &str) -> Result<(), RpcError> {
    let text = format!("From Feresa: {text}");
    work_through::tell(core, &kept.project, &kept.chat, text).await
}
