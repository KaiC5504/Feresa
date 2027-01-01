use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use feresa_protocol::{
    DeleteCheck, Empty, ErrorCode, GithubKind, GithubLink, MadeCheck, MadeSize, OnSessionChanged,
    OnSessionMaking, OnSessionRemoved, OnThreadChanged, Project, ProjectId, RpcError, Session,
    SessionCreate, SessionCreateParams, SessionDelete, SessionDeleteCheck,
    SessionDeleteCheckParams, SessionDeleteParams, SessionDeleted, SessionFinish, SessionFromOwn,
    SessionId, SessionList, SessionListParams, SessionMadeSizes, SessionMaking, SessionRemoved,
    SessionReorder, SessionReorderParams, SessionUpdate, SessionUpdateParams, WorktreeCheck,
};
use futures_util::future::join_all;

use super::{each_once, ensure_git, images, title};
use crate::events::Outbox;
use crate::landing::Stage;
use crate::local_issues::{is_local, with_title_of_now};
use crate::phone::videos;
use crate::router::{
    Ctx, Router, bad_request, conflict, github_unavailable, internal, no_such_project, not_found,
    refuse, unavailable,
};
use crate::session_work::on_the_move;
use crate::starts::Start;
use crate::store::outside::{Pull, take_code};
use crate::store::sessions::{self as store, Place};
use crate::store::{landings, made as made_store, new_id, now_ms, projects, threads};
use crate::threads::Scope;
use crate::worktrees::{Agreed, FetchFailed, Losses, Made, Removed, Sent, Survey};
use crate::{
    Core, chats, copied, finish, git, github, landing, leftovers, lock, made, moves, outside,
    start_settings, works_in, worktrees,
};

pub(super) fn register(router: &mut Router) {
    router.on::<SessionList, _, _>(list);
    router.on::<SessionCreate, _, _>(async |ctx, params| make(&ctx.core, params).await);
    router.on::<SessionFromOwn, _, _>(async |ctx, params| {
        let params = SessionCreateParams {
            project_id: params.project_id,
            title: None,
            worktree: true,
            from: None,
            more_issues: Vec::new(),
        };
        make_from(&ctx.core, SessionId(new_id()), params, true).await
    });
    router.on::<SessionUpdate, _, _>(update);
    router.on::<SessionReorder, _, _>(reorder);
    router.on::<SessionDelete, _, _>(delete);
    router.on::<SessionDeleteCheck, _, _>(delete_check);
    router.on::<SessionMadeSizes, _, _>(async |ctx, params| {
        let folders = made::of(&ctx.core, &params.session_id).await;
        let folders = folders.map_err(internal)?.into_iter();
        let sizes = folders.map(|folder| MadeSize {
            path: folder.path.to_string_lossy().into_owned(),
            bytes: folder.bytes,
        });
        Ok(sizes.collect())
    });
    router.on::<SessionFinish, _, _>(async |ctx, params| finish::finish(&ctx.core, params).await);
}

async fn list(ctx: Ctx, params: SessionListParams) -> Result<Vec<Session>, RpcError> {
    let mut sessions = ctx
        .core
        .db(move |db| store::list(db, params.project_id.as_ref()))
        .await?;
    for session in &mut sessions {
        if works_in::settle(&ctx.core, session)
            .await
            .map_err(internal)?
        {
            *session = ctx.core.session(&session.id).await?;
        }
    }
    // Folder sessions of one project share its folder, so git is asked once per folder.
    let folders: HashSet<String> = sessions
        .iter()
        .filter(|session| session.worktree.is_none())
        .map(|session| session.folder().to_owned())
        .collect();
    let branches: HashMap<String, Option<String>> =
        join_all(folders.into_iter().map(|folder| async move {
            let branch = folder_branch(Path::new(&folder)).await;
            (folder, branch)
        }))
        .await
        .into_iter()
        .collect();
    let (sessions, on_github) = ctx
        .core
        .db(move |db| {
            for session in &mut sessions {
                if let Some(branch) = branches.get(session.folder()) {
                    store::set_branch(db, &session.id, branch.as_deref())?;
                    session.branch.clone_from(branch);
                }
            }
            let on_github: HashSet<ProjectId> = projects::list(db)?
                .into_iter()
                .filter(|project| project.github.is_some())
                .map(|project| project.id)
                .collect();
            Ok((sessions, on_github))
        })
        .await?;
    let listed = sessions
        .iter()
        .filter(|session| !session.archived && on_github.contains(&session.project_id));
    github::link_listed_pulls(&ctx.core, listed);
    Ok(sessions)
}

pub(crate) async fn make(core: &Core, params: SessionCreateParams) -> Result<Session, RpcError> {
    make_as(core, SessionId(new_id()), params).await
}

/// `make` under an id made elsewhere.
pub(crate) async fn make_as(
    core: &Core,
    id: SessionId,
    params: SessionCreateParams,
) -> Result<Session, RpcError> {
    make_from(core, id, params, false).await
}

/// With `from_own`, its worktree starts from what is checked out in the project folder.
async fn make_from(
    core: &Core,
    id: SessionId,
    params: SessionCreateParams,
    from_own: bool,
) -> Result<Session, RpcError> {
    let title = params.title.as_deref().map(title).transpose()?;
    check_more_issues(params.from.as_ref(), &params.more_issues)?;
    let project = core.project(&params.project_id).await?;
    if project.chats {
        if params.worktree || params.from.is_some() {
            return Err(bad_request(
                "A chat without a project has no worktree and no issue.",
            ));
        }
        return make_chat(core, id, &project, title).await;
    }
    let starts_from = params.from.iter().chain(&params.more_issues);
    outside::may_start(core, &project, starts_from).await?;
    let in_folder = !project.is_git && params.from.as_ref().is_some_and(is_local);
    let mut code = Vec::new();
    let start = begin(core, &project, params.from.clone());
    let place = if !in_folder && (params.worktree || params.from.is_some()) {
        ensure_git(&project)?;
        let folder = Path::new(&project.path);
        let hooks = outside::code::project_hooks(core, folder, from_own).await;
        let start = start.with_hooks(hooks);
        let made = match &params.from {
            Some(from) => {
                let made = worktree_for(core, &project, from, &params.more_issues, &start).await?;
                code = made.1;
                made.0
            }
            None => worktrees::create(&project, now_ms(), from_own, &start)
                .await
                .map_err(internal)?,
        };
        with_its_files(core, &project, made, &start).await?
    } else {
        Place::Folder {
            branch: folder_branch(Path::new(&project.path)).await,
        }
    };
    let (issue, pull) = links(params.from.clone());
    core.change(move |db, out| {
        let mut session = store::create_as(db, id, &params.project_id, title, place)?;
        let now = |link| with_title_of_now(db, &params.project_id, link);
        let issue = issue.map(now).transpose()?;
        let more = params.more_issues.into_iter().map(now);
        let more = more.collect::<anyhow::Result<Vec<_>>>()?;
        if let Some(made) = &session {
            for code in &code {
                take_code(db, &made.id, code)?;
            }
        }
        if let Some(made) = &session
            && (issue.is_some() || pull.is_some())
        {
            session = store::set_links(db, &made.id, issue.as_ref(), pull.as_ref())?;
        }
        if let Some(made) = &session
            && !more.is_empty()
        {
            session = store::set_more_issues(db, &made.id, &more)?;
        }
        if let Some(session) = &session {
            out.broadcast::<OnSessionChanged>(session);
        }
        Ok(session)
    })
    .await?
    .ok_or_else(no_such_project)
}

/// A session of `project` about to get a worktree; its steps are told until it is dropped.
pub(super) fn begin(core: &Core, project: &Project, from: Option<GithubLink>) -> Start {
    let (events, project_id) = (core.events.clone(), project.id.clone());
    let name = match &from {
        Some(from) => format!("{} #{}", project.name, from.number),
        None => project.name.clone(),
    };
    let tell = move |step| {
        let mut out = Outbox::default();
        out.broadcast::<OnSessionMaking>(&SessionMaking {
            project_id: project_id.clone(),
            from: from.clone(),
            step,
        });
        events.publish(out);
    };
    core.starts
        .begin(Path::new(&project.path), name, Box::new(tell))
}

/// A chat without a project, in a folder of its own.
async fn make_chat(
    core: &Core,
    id: SessionId,
    project: &Project,
    title: Option<String>,
) -> Result<Session, RpcError> {
    let folder = chats::new_folder(project, &id).await?;
    let (project, own) = (project.id.clone(), folder.clone());
    let made = core.change(move |db, out| {
        let tx = db.transaction()?;
        let place = Place::Chat {
            workdir: own.to_string_lossy().into_owned(),
        };
        let session = store::create_as(&tx, id, &project, title, place)?;
        if let Some(session) = &session {
            made_store::add(&tx, &session.id, &own, made::Kind::Chat)?;
        }
        tx.commit()?;
        if let Some(session) = &session {
            out.broadcast::<OnSessionChanged>(session);
        }
        Ok(session)
    });
    let made = made.await;
    if !matches!(made, Ok(Some(_))) {
        // Goes only while it is empty.
        let _ = std::fs::remove_dir(&folder);
    }
    made?.ok_or_else(no_such_project)
}

/// With whose code is in it, when that is not the owner's.
async fn worktree_for(
    core: &Core,
    project: &Project,
    from: &GithubLink,
    more_issues: &[GithubLink],
    start: &Start,
) -> Result<(Made, Vec<Pull>), RpcError> {
    let mut code = None;
    let head = match from.kind {
        GithubKind::Issue => None,
        GithubKind::Pull => {
            let repo = project.github.as_ref();
            let repo = repo.ok_or_else(|| github_unavailable(github::NO_REMOTE))?;
            let head = github::pull_head(core, repo, from.number).await?;
            let pull = outside::code::of(core, repo, from.number, &head, true).await;
            code = pull.map(|pull| (pull, head.base.clone()));
            Some(head)
        }
    };
    let made = if more_issues.is_empty() {
        worktrees::create_for(project, from, head.as_ref(), start).await
    } else {
        let issues = std::iter::once(from).chain(more_issues);
        let numbers: Vec<u32> = issues.map(|issue| issue.number).collect();
        worktrees::create_for_issues(project, &numbers, start).await
    };
    let made = made.map_err(|err| match err.downcast_ref::<FetchFailed>() {
        Some(FetchFailed(said)) => unavailable(format!(
            "Fetching pull request #{} failed: {said}",
            from.number
        )),
        None => internal(err),
    })?;
    let code = match code {
        Some((pull, onto)) => {
            // Its commits as they came, which can be newer than what was looked up.
            let there = outside::code::checked_out(core, &made.path, &pull, &onto).await;
            there.unwrap_or_else(|err| {
                tracing::error!("whose code a new worktree has is not known: {err:#}");
                vec![Pull { here: true, ..pull }]
            })
        }
        None => Vec::new(),
    };
    Ok((made, code))
}

/// Copies what the project's start settings name into its new worktree. When that fails the
/// worktree goes again, as a session would start without what the project needs.
pub(super) async fn with_its_files(
    core: &Core,
    project: &Project,
    made: Made,
    start: &Start,
) -> Result<Place, RpcError> {
    let id = project.id.clone();
    let copied = async {
        let settings = core.store.call(move |db| start_settings::get(db, &id));
        let files = settings.await?.files;
        copied::into_worktree(Path::new(&project.path), &made.path, &files, start).await
    };
    if let Err(err) = copied.await {
        tracing::error!("copying into {} failed: {err:#}", made.path.display());
        worktrees::discard(project, &made, &core.config.session_temps).await;
        return Err(unavailable(format!(
            "The files in the project's start settings could not be copied into the new worktree: {err:#}."
        )));
    }
    Ok(Place::Worktree {
        workdir: made.path.to_string_lossy().into_owned(),
        branch: made.branch,
        base: made.base,
        made_branch: made.made_branch,
    })
}

/// More issues join only a session started from an issue, and each issue is given once.
fn check_more_issues(from: Option<&GithubLink>, more: &[GithubLink]) -> Result<(), RpcError> {
    if more.is_empty() {
        return Ok(());
    }
    let Some(from) = from.filter(|from| from.kind == GithubKind::Issue) else {
        return Err(bad_request(
            "Only a session started from an issue can take more issues.",
        ));
    };
    // An issue Feresa keeps can have the number of one on GitHub.
    let key = |link: &GithubLink| (link.number, is_local(link));
    let mut seen = HashSet::from([key(from)]);
    for link in more {
        if link.kind != GithubKind::Issue {
            return Err(bad_request(format!(
                "Pull request #{} cannot be one of a session's issues.",
                link.number
            )));
        }
        if !seen.insert(key(link)) {
            return Err(bad_request(format!(
                "Issue #{} is given twice.",
                link.number
            )));
        }
    }
    Ok(())
}

fn links(from: Option<GithubLink>) -> (Option<GithubLink>, Option<GithubLink>) {
    match from {
        Some(link) if link.kind == GithubKind::Issue => (Some(link), None),
        Some(link) => (None, Some(link)),
        None => (None, None),
    }
}

async fn update(ctx: Ctx, params: SessionUpdateParams) -> Result<Session, RpcError> {
    let title = params.title.as_deref().map(title).transpose()?;
    let nothing_to_change = title.is_none() && params.pinned.is_none() && params.archived.is_none();
    ctx.core
        .change(move |db, out| {
            if nothing_to_change {
                return store::get(db, &params.session_id);
            }
            let tx = db.transaction()?;
            let session = store::update(
                &tx,
                &params.session_id,
                title.as_deref(),
                params.pinned,
                params.archived,
            )?;
            let chat = match &title {
                Some(title) => threads::rename_first(&tx, &params.session_id, title)?,
                None => None,
            };
            tx.commit()?;
            if let Some(session) = &session {
                out.broadcast::<OnSessionChanged>(session);
            }
            if let Some(chat) = &chat {
                out.broadcast::<OnThreadChanged>(chat);
            }
            Ok(session)
        })
        .await?
        .ok_or_else(|| not_found("That session does not exist."))
}

async fn reorder(ctx: Ctx, params: SessionReorderParams) -> Result<Empty, RpcError> {
    each_once(&params.session_ids)?;
    ctx.core
        .change(move |db, out| {
            let Some(moved) = store::reorder(db, &params.session_ids)? else {
                return Err(refuse(bad_request(
                    "Pinned sessions are ordered apart from their projects' lists.",
                )));
            };
            for session in moved {
                out.broadcast::<OnSessionChanged>(&session);
            }
            Ok(Empty {})
        })
        .await
}

async fn delete_check(ctx: Ctx, params: SessionDeleteCheckParams) -> Result<DeleteCheck, RpcError> {
    let (session, _working) = ctx
        .core
        .work_unless(&params.session_id, on_the_move)
        .await?;
    let session = with_its_branch(&ctx.core, session).await;
    let shared = shares_worktree(&ctx.core, &session).await?;
    let (own, unreadable) = if shared {
        (None, None)
    } else {
        match worktrees::survey(&session, &sent_of(&ctx.core, &session).await).await {
            Ok(own) => (own, None),
            Err(err) => (None, Some(err.message)),
        }
    };
    let made = made_besides(&ctx.core, &session, shared).await?;
    let mut losses = Losses::default();
    let mut worktree = None;
    if let Some(Survey { check, losses: own }) = own {
        let id = params.session_id.clone();
        let kept = ctx.core.db(move |db| store::reuses_branch(db, &id)).await?;
        losses = own;
        worktree = Some(WorktreeCheck {
            branch_kept: kept,
            ..check
        });
    }
    let made: Vec<MadeCheck> = made
        .into_iter()
        .map(|folder| made_check(folder, &mut losses))
        .collect();
    let stage = stage(&ctx.core, &session.id).await?;
    let merging: Vec<u32> = stage.and_then(Stage::merging).into_iter().collect();
    losses.merging.clone_from(&merging);
    let told = worktree.is_some() || !made.is_empty() || !merging.is_empty();
    let id = told.then(|| remember(&ctx.core, losses));
    Ok(DeleteCheck {
        worktree,
        shared,
        id,
        unreadable,
        made,
        after_merge: stage.is_some() && merging.is_empty(),
        merging,
    })
}

async fn stage(core: &Core, id: &SessionId) -> Result<Option<Stage>, RpcError> {
    let id = id.clone();
    let kept = core.db(move |db| landings::of_session(db, &id)).await?;
    Ok(landing::stage_in(&kept))
}

/// Tells of the folder, adding what would be lost with it.
pub(super) fn made_check(folder: made::Found, losses: &mut Losses) -> MadeCheck {
    let (check, stays) = match folder.holds {
        Ok(survey) => {
            losses.add(survey.losses);
            (Some(survey.check), None)
        }
        Err(why) => (None, why.stays()),
    };
    MadeCheck {
        path: folder.path.to_string_lossy().into_owned(),
        kind: folder.kind,
        uncommitted: check.as_ref().map_or(0, |check| check.uncommitted),
        unbranched: check.as_ref().map_or(0, |check| check.unbranched),
        stays,
    }
}

/// What the session made besides its own worktree, whose check covers what is inside it.
async fn made_besides(
    core: &Core,
    session: &Session,
    shared: bool,
) -> Result<Vec<made::Found>, RpcError> {
    let mut found = made::found(core, &session.id).await.map_err(internal)?;
    let own = session.worktree.as_ref().filter(|w| w.made_by_feresa);
    if own.is_some() && !shared {
        let inside = format!("{}/", worktrees::path_key(Path::new(&session.workdir)));
        found.retain(|folder| !worktrees::path_key(&folder.path).starts_with(&inside));
    }
    Ok(found)
}

async fn delete(ctx: Ctx, params: SessionDeleteParams) -> Result<SessionDeleted, RpcError> {
    delete_as(&ctx.core, params, false).await
}

impl Core {
    /// Deletes a session that is safe to remove, and nothing else: for who sees no more of it than
    /// that, and can agree to no loss. One that is gone already is deleted too.
    pub async fn delete_finished(
        self: &Arc<Self>,
        session_id: SessionId,
    ) -> Result<SessionDeleted, RpcError> {
        let id = session_id.clone();
        let params = SessionDeleteParams {
            session_id,
            delete_branch: true,
            force: false,
            agreed: None,
        };
        let deleted = async {
            let _going = self.hold_to_delete(&id).await?;
            // Asked first too, so what works in the session is held no longer than this takes.
            ensure_finished(self, &id).await?;
            delete_as(self, params, true).await
        };
        let deleted = deleted.await;
        if deleted.is_err() {
            let is_gone = |it: RpcError| it.code == ErrorCode::NotFound;
            if self.session(&id).await.is_err_and(is_gone) {
                return Ok(SessionDeleted::default());
            }
            // A chat that was about to start its agent was kept from it.
            self.threads.wake(self, &id).await;
        }
        deleted
    }
}

/// Refuses unless the session is still marked safe to remove and nothing of it is left to do.
/// That stays so only while the session is held for its delete.
async fn ensure_finished(core: &Arc<Core>, id: &SessionId) -> Result<(), RpcError> {
    if !core.session(id).await?.safe_to_remove {
        return Err(conflict("It is not marked as safe to remove any more."));
    }
    if let Some(stage) = stage(core, id).await? {
        return Err(conflict(stage.left()));
    }
    let running = core.threads.running(core, id, None).await;
    if !running.map_err(internal)?.is_empty() {
        return Err(conflict("Something is still running in it."));
    }
    let unsent = core.threads.has_unsent(core, id).await;
    if unsent.map_err(internal)? {
        return Err(conflict("A message in it was not sent yet."));
    }
    if !core.terminals.busy_at_rest(core, id).await?.is_empty() {
        return Err(conflict("A program is still running in its terminal."));
    }
    Ok(())
}

async fn delete_as(
    core: &Arc<Core>,
    params: SessionDeleteParams,
    only_finished: bool,
) -> Result<SessionDeleted, RpcError> {
    let (session, _working) = core.work_to_delete(&params.session_id).await?;
    let session = with_its_branch(core, session).await;
    let id = params.session_id.clone();
    let reused = core.db(move |db| store::reuses_branch(db, &id)).await?;
    let delete_branch = params.delete_branch && !reused;
    let told = agreed_to(core, params.agreed)?;
    let agreed = if params.force {
        &Agreed::Anything
    } else {
        &told
    };
    let shared = shares_worktree(core, &session).await?;
    let sent = sent_of(core, &session).await;
    let see_all = if only_finished {
        ""
    } else {
        " Delete the session again to see all it would lose."
    };
    let ensure_nothing_lost = async |shared: bool| {
        let stage = stage(core, &session.id).await?;
        if let Some(number) = stage.and_then(Stage::merging)
            && !agreed.covers_merge(number)
        {
            return Err(conflict(format!(
                "Feresa still waits to merge #{number}, and would not merge it any more.{see_all}"
            )));
        }
        if !shared {
            worktrees::ensure_nothing_lost(&session, &sent, delete_branch, agreed).await?;
        }
        for folder in made_besides(core, &session, shared).await? {
            if let Ok(survey) = &folder.holds
                && !told.covers(&survey.losses)
            {
                return Err(conflict(format!(
                    "{} has work that is not saved.{see_all}",
                    folder.path.display()
                )));
            }
        }
        if only_finished {
            ensure_finished(core, &session.id).await?;
        }
        Ok(())
    };
    // Refused before anything stops, so a refusal leaves running chats running.
    ensure_nothing_lost(shared).await?;
    // The agents and terminals working in the folder end before the folder goes.
    core.threads
        .forget(Scope::Session(params.session_id.clone()))
        .await;
    core.terminals.close_session(core, &session.id).await?;
    // One at a time, and asked again: of two sessions deleted from one folder, the last takes it.
    let removing = core.worktree_removals.lock().await;
    let shared = shares_worktree(core, &session).await?;
    ensure_nothing_lost(shared).await?;
    let besides = made::Scope::Delete(told.clone());
    let folders = made::remove_alone(core, &session.id, &besides, &removing).await;
    let folders_stay = match folders {
        Ok(folders) => folders_stay(&folders),
        // The session can still go; its folders could keep it here for good.
        Err(err) => {
            tracing::error!("removing what the session made failed: {err:#}");
            Some("The session is deleted, but not every folder it made could be.".into())
        }
    };
    let Removed { left, branch_stays } = if shared {
        Removed::default()
    } else {
        worktrees::remove(&session, &sent, delete_branch, agreed).await?
    };
    moves::forget_work(core, &session).await;
    let id = params.session_id.clone();
    let has_leftover = left.is_some();
    // One being merged right now is merged, and what follows it still runs.
    let held = landing::hold(core).await;
    let deleted = core
        .change(move |db, out| {
            let threads = threads::list(db, &id)?;
            let deleted = store::delete(db, &id)?;
            landing::drop_waiting(db, out, &id)?;
            if let Some(left) = left {
                leftovers::add(db, left.to_string_lossy().into_owned())?;
            }
            if deleted {
                out.broadcast::<OnSessionRemoved>(&SessionRemoved { session_id: id });
            }
            let threads = threads.into_iter().map(|thread| thread.id);
            Ok(deleted.then(|| threads.collect::<Vec<_>>()))
        })
        .await?;
    drop((removing, held));
    if has_leftover {
        core.leftover_added.notify_one();
    }
    let Some(threads) = deleted else {
        return Err(not_found("That session does not exist."));
    };
    core.threads.forget(Scope::Session(params.session_id)).await;
    images::delete(&core.config.data_dir, threads.clone()).await;
    videos::delete(core, threads).await;
    crate::rewind::forget(&core.config.data_dir, &session.id).await;
    Ok(SessionDeleted {
        branch_stays,
        folders_stay,
    })
}

/// Names the folders left for a reason the owner can do something about.
fn folders_stay(folders: &[made::Outcome]) -> Option<String> {
    let left: Vec<String> = folders
        .iter()
        // One inside the session's own worktree went with it.
        .filter(|folder| folder.path.exists())
        .filter_map(|folder| {
            let why = folder.kept.as_ref()?.stays()?;
            Some(format!("{}: {why}", folder.path.display()))
        })
        .collect();
    (!left.is_empty()).then(|| {
        format!(
            "The session is deleted, but not all it made. Still there:\n{}",
            left.join("\n")
        )
    })
}

/// Delete checks remembered at once; each open delete dialog needs its own, as does each card in
/// a chat that asks to delete folders.
const CHECKS_KEPT: usize = 32;

/// Keeps what a delete would lose, and names it for the owner to agree to.
pub(super) fn remember(core: &Core, losses: Losses) -> String {
    let named = new_id();
    let mut told = lock(&core.told_losses);
    told.truncate(CHECKS_KEPT - 1);
    told.push_front((named.clone(), losses));
    named
}

pub(super) fn agreed_to(core: &Core, id: Option<String>) -> Result<Agreed, RpcError> {
    let Some(id) = id else {
        return Ok(Agreed::Nothing);
    };
    let told = lock(&core.told_losses)
        .iter()
        .find(|(told, _)| *told == id)
        .map(|(_, losses)| losses.clone());
    // Not known after a restart of the core, or once many others were checked.
    Ok(Agreed::Losses(told.ok_or_else(|| {
        conflict("Feresa has to check it again. Delete it again to see what it would lose.")
    })?))
}

/// How much of the session's work here the device it moved to has had. When that cannot be told,
/// the delete warns as for any other session.
async fn sent_of(core: &Core, session: &Session) -> Sent {
    moves::sent_of(core, session).await.unwrap_or_else(|err| {
        tracing::warn!("cannot tell what of a moved session was sent: {err:#}");
        Sent::Nothing
    })
}

/// Whether another session works in this one's folder: once an agent has removed its worktree, a
/// later session from the same branch gets the same one.
pub(crate) async fn shares_worktree(core: &Core, session: &Session) -> Result<bool, RpcError> {
    let (workdir, id) = (session.workdir.clone(), session.id.clone());
    core.db(move |db| store::has_workdir(db, &workdir, Some(&id)))
        .await
}

/// Reads the session's branch and looks up its pull request in the background, so git and gh
/// never hold up a chat.
pub(crate) fn look_again(core: &Arc<Core>, id: &SessionId) {
    let (core, id) = (core.clone(), id.clone());
    tokio::spawn(async move {
        // Both write to the session, whose row is packed once it is locked.
        let Ok((_, _working)) = core.work_in(&id).await else {
            return;
        };
        if let Err(err) = refresh_branch(&core, id.clone()).await {
            tracing::warn!("reading the session's branch failed: {err:#}");
        }
        github::link_session_pull_or_log(&core, &id).await;
    });
}

/// Reads a folder session's branch again, which the agent or a terminal may have switched, and
/// tells clients when it moved.
pub(crate) async fn refresh_branch(core: &Core, id: SessionId) -> anyhow::Result<()> {
    let read = async || {
        let id = id.clone();
        core.store.call(move |db| store::get(db, &id)).await
    };
    let mut session = read().await?;
    if let Some(it) = &session
        && works_in::settle(core, it).await?
    {
        session = read().await?;
    }
    let Some(session) = session.filter(|session| session.worktree.is_none()) else {
        return Ok(());
    };
    let branch = folder_branch(Path::new(session.folder())).await;
    core.commit(move |db, out| {
        // It may have moved on while git was asked.
        let still_there =
            store::get(db, &session.id)?.is_some_and(|it| it.folder() == session.folder());
        if still_there
            && store::set_branch(db, &session.id, branch.as_deref())?
            && let Some(session) = store::get(db, &session.id)?
        {
            out.broadcast::<OnSessionChanged>(&session);
        }
        Ok(())
    })
    .await
}

/// `None` for a folder that is not a repository of its own, which git would otherwise answer
/// for with the branch of a repository the folder sits in.
async fn folder_branch(folder: &Path) -> Option<String> {
    if git::is_repo(folder) {
        git::current_branch(folder).await
    } else {
        None
    }
}

/// Names a fresh worktree's branch after the session's new title and tells clients.
pub(crate) async fn follow_title(core: &Core, session: &Session) {
    // A move is packing the branch, or has taken it along.
    let Ok((_, _working)) = core.work_in(&session.id).await else {
        return;
    };
    let renamed = match worktrees::follow_title(session, &session.title).await {
        Ok(Some(branch)) => branch,
        Ok(None) => return,
        Err(err) => {
            tracing::warn!("naming the worktree's branch failed: {err:#}");
            return;
        }
    };
    let Some(from) = session.worktree.as_ref().map(|w| w.branch.clone()) else {
        return;
    };
    save_branch(core, &session.id, from, renamed).await;
}

/// The session with the name its branch has now, which the agent may have changed.
pub(crate) async fn with_its_branch(core: &Core, mut session: Session) -> Session {
    let Some(name) = worktrees::renamed(&session).await else {
        return session;
    };
    if let Some(worktree) = &mut session.worktree {
        let from = std::mem::replace(&mut worktree.branch, name.clone());
        save_branch(core, &session.id, from, name).await;
    }
    session
}

async fn save_branch(core: &Core, id: &SessionId, from: String, to: String) {
    let id = id.clone();
    let saved = core
        .commit(move |db, out| {
            if let Some(session) = store::rename_worktree_branch(db, &id, &from, &to)? {
                out.broadcast::<OnSessionChanged>(&session);
            }
            Ok(())
        })
        .await;
    if let Err(err) = saved {
        tracing::error!("saving the worktree's new branch failed: {err:#}");
    }
}
