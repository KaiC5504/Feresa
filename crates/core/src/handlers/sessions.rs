use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use feresa_protocol::{
    DeleteCheck, Empty, FinishReport, GithubKind, GithubLink, MadeCheck, MadeSize,
    OnSessionChanged, OnSessionRemoved, OnThreadChanged, Project, ProjectId, RpcError, Session,
    SessionCreateParams, SessionDeleteCheckParams, SessionDeleteParams, SessionDeleted,
    SessionFinishParams, SessionFromOwnParams, SessionId, SessionListParams, SessionRemoved,
    SessionReorderParams, SessionUpdateParams, WorktreeCheck,
};
use futures_util::future::join_all;

use super::{each_once, images, title};
use crate::local_issues::{is_local, with_title_of_now};
use crate::router::{
    Ctx, bad_request, conflict, github_unavailable, internal, not_found, unavailable,
};
use crate::session_work::on_the_move;
use crate::store::sessions::{self as store, Place};
use crate::store::{new_id, now_ms};
use crate::store::{projects, threads};
use crate::threads::Scope;
use crate::worktrees::{Agreed, FetchFailed, Losses, Made, Removed, Survey};
use crate::{
    Core, copied, finish, git, github, leftovers, made, moves, start_settings, works_in, worktrees,
};

pub(super) async fn list(ctx: Ctx, params: SessionListParams) -> Result<Vec<Session>, RpcError> {
    let mut sessions = ctx
        .core
        .store
        .call(move |db| store::list(db, params.project_id.as_ref()))
        .await
        .map_err(internal)?;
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
        .store
        .call(move |db| {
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
        .await
        .map_err(internal)?;
    let listed = sessions
        .iter()
        .filter(|session| !session.archived && on_github.contains(&session.project_id));
    github::link_listed_pulls(&ctx.core, listed);
    Ok(sessions)
}

pub(super) async fn create(ctx: Ctx, params: SessionCreateParams) -> Result<Session, RpcError> {
    make(&ctx.core, params).await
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
    let title = params.title.as_deref().map(title).transpose()?;
    check_more_issues(params.from.as_ref(), &params.more_issues)?;
    let project_id = params.project_id.clone();
    let project = core
        .store
        .call(move |db| projects::get(db, &project_id))
        .await
        .map_err(internal)?
        .ok_or_else(|| not_found("That project is not in Feresa."))?;
    let in_folder = !project.is_git && params.from.as_ref().is_some_and(is_local);
    let from = params.from.as_ref().filter(|_| !in_folder);
    let place = if let Some(from) = from {
        if !project.is_git {
            return Err(bad_request("This project folder is not a git repository."));
        }
        let head = match from.kind {
            GithubKind::Issue => None,
            GithubKind::Pull => {
                let repo = project
                    .github
                    .as_ref()
                    .ok_or_else(|| github_unavailable("This project has no GitHub remote."))?;
                Some(github::pull_head(core, repo, from.number).await?)
            }
        };
        let made = if params.more_issues.is_empty() {
            worktrees::create_for(&project, from, head.as_ref()).await
        } else {
            let numbers: Vec<u32> = std::iter::once(from)
                .chain(&params.more_issues)
                .map(|issue| issue.number)
                .collect();
            worktrees::create_for_issues(&project, &numbers).await
        }
        .map_err(|err| match err.downcast_ref::<FetchFailed>() {
            Some(FetchFailed(said)) => unavailable(format!(
                "Fetching pull request #{} failed: {said}",
                from.number
            )),
            None => internal(err),
        })?;
        with_its_files(core, &project, made).await?
    } else if params.worktree && !in_folder {
        if !project.is_git {
            return Err(bad_request("This project folder is not a git repository."));
        }
        let made = worktrees::create(&project, now_ms(), false)
            .await
            .map_err(internal)?;
        with_its_files(core, &project, made).await?
    } else {
        Place::Folder {
            branch: folder_branch(Path::new(&project.path)).await,
        }
    };
    let (issue, pull) = links(params.from.clone());
    core.commit(move |db, out| {
        let mut session = store::create_as(db, id, &params.project_id, title, place)?;
        let now = |link| with_title_of_now(db, &params.project_id, link);
        let issue = issue.map(now).transpose()?;
        let more = params.more_issues.into_iter().map(now);
        let more = more.collect::<anyhow::Result<Vec<_>>>()?;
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
    .await
    .map_err(internal)?
    .ok_or_else(|| not_found("That project is not in Feresa."))
}

pub(super) async fn create_from_own(
    ctx: Ctx,
    params: SessionFromOwnParams,
) -> Result<Session, RpcError> {
    let core = &ctx.core;
    let project_id = params.project_id.clone();
    let project = core
        .store
        .call(move |db| projects::get(db, &project_id))
        .await
        .map_err(internal)?
        .ok_or_else(|| not_found("That project is not in Feresa."))?;
    if !project.is_git {
        return Err(bad_request("This project folder is not a git repository."));
    }
    let made = worktrees::create(&project, now_ms(), true)
        .await
        .map_err(internal)?;
    let place = with_its_files(core, &project, made).await?;
    core.commit(move |db, out| {
        let session = store::create(db, &params.project_id, None, place)?;
        if let Some(session) = &session {
            out.broadcast::<OnSessionChanged>(session);
        }
        Ok(session)
    })
    .await
    .map_err(internal)?
    .ok_or_else(|| not_found("That project is not in Feresa."))
}

/// Copies what the project's start settings name into its new worktree. When that fails the
/// worktree goes again, as a session would start without what the project needs.
pub(super) async fn with_its_files(
    core: &Core,
    project: &Project,
    made: Made,
) -> Result<Place, RpcError> {
    let id = project.id.clone();
    let copied = async {
        let settings = core.store.call(move |db| start_settings::get(db, &id));
        copied::into_worktree(Path::new(&project.path), &made.path, &settings.await?.files).await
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

pub(super) async fn update(ctx: Ctx, params: SessionUpdateParams) -> Result<Session, RpcError> {
    let title = params.title.as_deref().map(title).transpose()?;
    let nothing_to_change = title.is_none() && params.pinned.is_none() && params.archived.is_none();
    ctx.core
        .commit(move |db, out| {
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
        .await
        .map_err(internal)?
        .ok_or_else(|| not_found("That session does not exist."))
}

pub(super) async fn reorder(ctx: Ctx, params: SessionReorderParams) -> Result<Empty, RpcError> {
    each_once(&params.session_ids)?;
    ctx.core
        .commit(move |db, out| {
            let Some(moved) = store::reorder(db, &params.session_ids)? else {
                return Ok(Err(bad_request(
                    "Pinned sessions are ordered apart from their projects' lists.",
                )));
            };
            for session in moved {
                out.broadcast::<OnSessionChanged>(&session);
            }
            Ok(Ok(Empty {}))
        })
        .await
        .map_err(internal)?
}

pub(super) async fn finish(
    ctx: Ctx,
    params: SessionFinishParams,
) -> Result<FinishReport, RpcError> {
    finish::finish(&ctx.core, params).await
}

pub(super) async fn delete_check(
    ctx: Ctx,
    params: SessionDeleteCheckParams,
) -> Result<DeleteCheck, RpcError> {
    let (session, _working) = ctx
        .core
        .work_unless(&params.session_id, on_the_move)
        .await?;
    let session = with_its_branch(&ctx.core, session).await;
    let shared = shares_worktree(&ctx.core, &session).await?;
    let (own, unreadable) = if shared {
        (None, None)
    } else {
        match worktrees::survey(&session, is_as_sent(&ctx.core, &session).await).await {
            Ok(own) => (own, None),
            Err(err) => (None, Some(err.message)),
        }
    };
    let made = made_besides(&ctx.core, &session, shared).await?;
    let mut losses = Losses::default();
    let mut worktree = None;
    if let Some(Survey { check, losses: own }) = own {
        let id = params.session_id.clone();
        let kept = ctx
            .core
            .store
            .call(move |db| store::reuses_branch(db, &id))
            .await
            .map_err(internal)?;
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
    let id = (worktree.is_some() || !made.is_empty()).then(|| remember(&ctx.core, losses));
    Ok(DeleteCheck {
        worktree,
        shared,
        id,
        unreadable,
        made,
    })
}

/// Tells of the folder, adding what would be lost with it.
pub(super) fn made_check(folder: made::Found, losses: &mut Losses) -> MadeCheck {
    let (check, stays) = match folder.holds {
        Ok(survey) => {
            losses.add(survey.losses);
            (Some(survey.check), None)
        }
        Err(why) => (None, why.stays().map(String::from)),
    };
    MadeCheck {
        path: folder.path.to_string_lossy().into_owned(),
        kind: folder.kind,
        uncommitted: check.as_ref().map_or(0, |check| check.uncommitted),
        unbranched: check.as_ref().map_or(0, |check| check.unbranched),
        stays,
    }
}

pub(super) async fn made_sizes(
    ctx: Ctx,
    params: SessionDeleteCheckParams,
) -> Result<Vec<MadeSize>, RpcError> {
    let folders = made::of(&ctx.core, &params.session_id)
        .await
        .map_err(internal)?;
    Ok(folders
        .into_iter()
        .map(|folder| MadeSize {
            path: folder.path.to_string_lossy().into_owned(),
            bytes: folder.bytes,
        })
        .collect())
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

/// Refuses a delete that would lose more than was agreed to.
async fn ensure_nothing_lost(
    core: &Core,
    session: &Session,
    shared: bool,
    sent: bool,
    delete_branch: bool,
    agreed: &Agreed,
    agreed_besides: &Agreed,
) -> Result<(), RpcError> {
    if !shared {
        worktrees::ensure_nothing_lost(session, sent, delete_branch, agreed).await?;
    }
    for folder in made_besides(core, session, shared).await? {
        if let Ok(survey) = &folder.holds
            && !agreed_besides.covers(&survey.losses)
        {
            return Err(conflict(format!(
                "{} has work that is not saved. Delete the session again to see all it would lose.",
                folder.path.display()
            )));
        }
    }
    Ok(())
}

pub(super) async fn delete(
    ctx: Ctx,
    params: SessionDeleteParams,
) -> Result<SessionDeleted, RpcError> {
    let (session, _working) = ctx
        .core
        .work_unless(&params.session_id, on_the_move)
        .await?;
    let session = with_its_branch(&ctx.core, session).await;
    let id = params.session_id.clone();
    let reused = ctx
        .core
        .store
        .call(move |db| store::reuses_branch(db, &id))
        .await
        .map_err(internal)?;
    let delete_branch = params.delete_branch && !reused;
    let told = agreed_to(&ctx.core, params.agreed)?;
    let agreed = if params.force {
        &Agreed::Anything
    } else {
        &told
    };
    let shared = shares_worktree(&ctx.core, &session).await?;
    let sent = is_as_sent(&ctx.core, &session).await;
    // Refused before anything stops, so a refusal leaves running chats running.
    ensure_nothing_lost(
        &ctx.core,
        &session,
        shared,
        sent,
        delete_branch,
        agreed,
        &told,
    )
    .await?;
    // The agents and terminals working in the folder end before the folder goes.
    ctx.core
        .threads
        .forget(Scope::Session(params.session_id.clone()))
        .await;
    ctx.core
        .terminals
        .close_session(&ctx.core, &session.id)
        .await?;
    // One at a time, and asked again: of two sessions deleted from one folder, the last takes it.
    let removing = ctx.core.worktree_removals.lock().await;
    let shared = shares_worktree(&ctx.core, &session).await?;
    ensure_nothing_lost(
        &ctx.core,
        &session,
        shared,
        sent,
        delete_branch,
        agreed,
        &told,
    )
    .await?;
    let besides = made::Scope::Delete(told.clone());
    let folders = made::remove_alone(&ctx.core, &session.id, &besides, &removing).await;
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
        worktrees::remove(&session, sent, delete_branch, agreed).await?
    };
    moves::forget_work(&ctx.core, &session).await;
    let id = params.session_id.clone();
    let has_leftover = left.is_some();
    let deleted = ctx
        .core
        .commit(move |db, out| {
            let threads = threads::list(db, &id)?;
            let deleted = store::delete(db, &id)?;
            if let Some(left) = left {
                leftovers::add(db, left.to_string_lossy().into_owned())?;
            }
            if deleted {
                out.broadcast::<OnSessionRemoved>(&SessionRemoved { session_id: id });
            }
            Ok(deleted.then(|| threads.into_iter().map(|thread| thread.id).collect()))
        })
        .await
        .map_err(internal)?;
    drop(removing);
    if has_leftover {
        ctx.core.leftover_added.notify_one();
    }
    let Some(threads) = deleted else {
        return Err(not_found("That session does not exist."));
    };
    ctx.core
        .threads
        .forget(Scope::Session(params.session_id))
        .await;
    images::delete(&ctx.core.config.data_dir, threads).await;
    crate::rewind::forget(&ctx.core.config.data_dir, &session.id).await;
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

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the session's work here is all on the device it moved to. When that cannot be told, the
/// delete warns as for any other session.
async fn is_as_sent(core: &Core, session: &Session) -> bool {
    moves::is_as_sent(core, session)
        .await
        .unwrap_or_else(|err| {
            tracing::warn!("cannot tell whether a moved session is as it was sent: {err:#}");
            false
        })
}

/// Whether another session works in this one's folder: once an agent has removed its worktree, a
/// later session from the same branch gets the same one.
pub(crate) async fn shares_worktree(core: &Core, session: &Session) -> Result<bool, RpcError> {
    let (workdir, id) = (session.workdir.clone(), session.id.clone());
    core.store
        .call(move |db| store::has_workdir(db, &workdir, Some(&id)))
        .await
        .map_err(internal)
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
