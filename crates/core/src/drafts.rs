//! Issues Claude drafts in a chat, kept by the core until they are posted or discarded. Every
//! change is broadcast as `draft.changed`, so each card shows the draft as it is now.

use std::collections::BTreeSet;
use std::future::Future;
use std::sync::{Mutex, MutexGuard, PoisonError};

use feresa_protocol::{
    DraftCreateParams, DraftState, DraftUpdateParams, GithubLink, IssueDraft, OnDraftChanged,
    PRIORITIES, Project, ProjectId, RpcError, SessionId, ThreadId,
};
use rusqlite::Connection;

use crate::Core;
use crate::local_issues::{self, NewIssue};
use crate::router::{conflict, internal, not_found};
use crate::session_work::not_here;
use crate::store::drafts::{self as store, Refused};
use crate::store::{projects, sessions, threads};

/// Drafts whose issue is being made now. Nothing else may change them meanwhile, so what is
/// posted is what the card shows, and a second Post cannot make a second issue.
static POSTING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

pub(crate) const BEING_POSTED: &str = "That draft is being posted.";

/// GitHub's own labels that say what an issue is.
const TYPES: [&str; 4] = ["bug", "enhancement", "documentation", "question"];

/// What an issue of Claude's lacks to say what it is and how soon it should be done.
pub(crate) fn type_and_priority(labels: &[String]) -> Result<(), String> {
    let count = |known: &[&str]| {
        let is_known = |label: &&String| known.iter().any(|k| k.eq_ignore_ascii_case(label));
        labels.iter().filter(is_known).count()
    };
    if count(&TYPES) > 0 && count(&PRIORITIES) == 1 {
        return Ok(());
    }
    Err(format!(
        "An issue's labels must have its type, one of {TYPES:?}, and exactly one priority of {PRIORITIES:?}."
    ))
}

pub async fn list(core: &Core, project_id: ProjectId) -> Result<Vec<IssueDraft>, RpcError> {
    core.store
        .call(move |db| store::list(db, &project_id))
        .await
        .map_err(internal)
}

pub async fn get(core: &Core, draft_id: String) -> Result<IssueDraft, RpcError> {
    core.store
        .call(move |db| store::get(db, &draft_id))
        .await
        .map_err(internal)?
        .ok_or_else(gone)
}

/// The project an open draft's issue goes to.
pub(crate) async fn project_of(core: &Core, draft_id: String) -> Result<Project, RpcError> {
    core.store
        .call(move |db| {
            let draft = match open(db, &draft_id)? {
                Ok((draft, _)) => draft,
                Err(refused) => return Ok(Err(refused)),
            };
            Ok(projects::get(db, &draft.project_id)?.ok_or_else(gone))
        })
        .await
        .map_err(internal)?
}

/// Whether the owner can still post or discard it here.
pub(crate) async fn is_open(core: &Core, draft_id: String) -> Result<bool, RpcError> {
    let draft = core.store.call(move |db| store::open(db, &draft_id)).await;
    Ok(draft.map_err(internal)?.is_ok())
}

pub async fn create(core: &Core, params: DraftCreateParams) -> Result<IssueDraft, RpcError> {
    let chat = params.thread_id.clone();
    let project = core.store.call(move |db| {
        let Some(thread) = threads::get(db, &chat)? else {
            return Ok(None);
        };
        let session = sessions::get(db, &thread.session_id)?;
        Ok(session.map(|session| session.project_id))
    });
    // Before the card shows, as it says where the issue would go.
    if let Some(project) = project.await.map_err(internal)? {
        local_issues::look_for_remote(core, &project).await?;
    }
    core.commit(move |db, out| {
        if let Err(refused) = session_of(db, Some(&params.thread_id))? {
            return Ok(Err(refused));
        }
        let draft = store::create(db, params)?;
        if let Some(draft) = &draft {
            out.broadcast::<OnDraftChanged>(draft);
        }
        Ok(draft.ok_or_else(|| not_found("That chat does not exist.")))
    })
    .await
    .map_err(internal)?
}

pub async fn update(core: &Core, params: DraftUpdateParams) -> Result<IssueDraft, RpcError> {
    core.commit(move |db, out| {
        if posting().contains(&params.draft_id) {
            return Ok(Err(conflict(BEING_POSTED)));
        }
        if let Err(refused) = open(db, &params.draft_id)? {
            return Ok(Err(refused));
        }
        let changed = store::update(db, params)?;
        Ok(announce(changed, out))
    })
    .await
    .map_err(internal)?
}

pub async fn discard(core: &Core, draft_id: String) -> Result<IssueDraft, RpcError> {
    core.commit(move |db, out| {
        if posting().contains(&draft_id) {
            return Ok(Err(conflict(BEING_POSTED)));
        }
        if let Err(refused) = open(db, &draft_id)? {
            return Ok(Err(refused));
        }
        let changed = store::discard(db, &draft_id)?;
        Ok(announce(changed, out))
    })
    .await
    .map_err(internal)?
}

/// Posts the draft as it is stored now, edits included, through `create_issue`, which the
/// handler gives. A post that fails leaves the draft as it was.
pub async fn post<F, Fut>(
    core: &Core,
    draft_id: String,
    create_issue: F,
) -> Result<IssueDraft, RpcError>
where
    F: FnOnce(Project, IssueDraft) -> Fut,
    Fut: Future<Output = Result<GithubLink, RpcError>>,
{
    let id = draft_id.clone();
    let work = core.session_work.clone();
    // Claimed under the database lock, where every other change to a draft checks for it.
    let (draft, project, _working) = core
        .store
        .call(move |db| {
            let (draft, session) = match open(db, &id)? {
                Ok(open) => open,
                Err(refused) => return Ok(Err(refused)),
            };
            let Some(project) = projects::get(db, &draft.project_id)? else {
                return Ok(Err(gone()));
            };
            if !posting().insert(id) {
                return Ok(Err(conflict(BEING_POSTED)));
            }
            let working = session.map(|session| work.begin(&session));
            Ok(Ok((draft, project, working)))
        })
        .await
        .map_err(internal)??;
    let _claim = Claim(draft_id.clone());
    let issue = create_issue(project, draft).await?;
    core.commit(move |db, out| {
        let changed = store::mark_posted(db, &draft_id, issue)?;
        Ok(announce(changed, out))
    })
    .await
    .map_err(internal)?
}

/// Posts the draft of a project without a GitHub remote into Feresa, in one step, so that no core
/// that ends can leave the issue made and the draft open. `None` when the project is on GitHub.
pub(crate) async fn post_here(
    core: &Core,
    draft_id: String,
) -> Result<Option<IssueDraft>, RpcError> {
    core.commit(move |db, out| {
        let draft = match open(db, &draft_id)? {
            Ok((draft, _)) => draft,
            Err(refused) => return Ok(Err(refused)),
        };
        let Some(project) = projects::get(db, &draft.project_id)? else {
            return Ok(Err(gone()));
        };
        if project.github.is_some() {
            return Ok(Ok(None));
        }
        if posting().contains(&draft_id) {
            return Ok(Err(conflict(BEING_POSTED)));
        }
        let new = NewIssue {
            title: draft.title,
            body: draft.body,
            labels: draft.labels,
            assignees: draft.assignees,
            author: local_issues::CLAUDE,
        };
        let Some(link) = local_issues::make(db, out, &project.id, new)? else {
            return Ok(Err(gone()));
        };
        let changed = store::mark_posted(db, &draft_id, link)?;
        Ok(announce(changed, out).map(Some))
    })
    .await
    .map_err(internal)?
}

/// The draft while it may still be changed or posted here, and its chat's session.
fn open(
    db: &Connection,
    id: &str,
) -> anyhow::Result<Result<(IssueDraft, Option<SessionId>), RpcError>> {
    let draft = match store::open(db, id)? {
        Ok(draft) => draft,
        Err(refused) => return Ok(Err(refusal(refused))),
    };
    Ok(session_of(db, draft.thread_id.as_ref())?.map(|session| (draft, session)))
}

/// The chat's session, or why its drafts cannot be changed on this device. A draft outlives its
/// chat, and then has no session to ask about.
fn session_of(
    db: &Connection,
    thread: Option<&ThreadId>,
) -> anyhow::Result<Result<Option<SessionId>, RpcError>> {
    let thread = match thread {
        Some(id) => threads::get(db, id)?,
        None => None,
    };
    let Some(thread) = thread else {
        return Ok(Ok(None));
    };
    let refused =
        sessions::get(db, &thread.session_id)?.and_then(|session| not_here(&session.place));
    Ok(refused.map_or(Ok(Some(thread.session_id)), Err))
}

struct Claim(String);

impl Drop for Claim {
    fn drop(&mut self) {
        posting().remove(&self.0);
    }
}

fn posting() -> MutexGuard<'static, BTreeSet<String>> {
    POSTING.lock().unwrap_or_else(PoisonError::into_inner)
}

fn announce(
    changed: Result<IssueDraft, Refused>,
    out: &mut crate::events::Outbox,
) -> Result<IssueDraft, RpcError> {
    let draft = changed.map_err(refusal)?;
    out.broadcast::<OnDraftChanged>(&draft);
    Ok(draft)
}

fn refusal(refused: Refused) -> RpcError {
    match refused {
        Refused::Missing => gone(),
        Refused::Closed(DraftState::Posted) => conflict("That draft was posted already."),
        Refused::Closed(_) => conflict("That draft was discarded."),
        Refused::Elsewhere => conflict("That draft is on your other device, with its session."),
    }
}

fn gone() -> RpcError {
    not_found("That draft is gone.")
}
