//! Issues Claude drafts in a chat, kept by the core until they are posted or discarded. Every
//! change is broadcast as `draft.changed`, so each card shows the draft as it is now.

use std::collections::BTreeSet;
use std::future::Future;
use std::sync::{Mutex, MutexGuard};

use feresa_protocol::{
    DraftCreateParams, DraftState, DraftUpdateParams, GithubLink, IssueDraft, OnDraftChanged,
    Project, ProjectId, RpcError, SessionId, ThreadId,
};
use rusqlite::Connection;

use crate::events::Outbox;
use crate::issue_rules::matching;
use crate::local_issues::{self, NewIssue};
use crate::router::{conflict, no_such_chat, not_found, refuse};
use crate::session_work::not_here;
use crate::store::drafts::{self as store, Refused};
use crate::store::{projects, sessions, threads};
use crate::{Core, lock};

/// Drafts whose issue is being made now. Nothing else may change them meanwhile, so what is
/// posted is what the card shows, and a second Post cannot make a second issue.
static POSTING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

pub(crate) const BEING_POSTED: &str = "That draft is being posted.";

pub async fn list(core: &Core, project_id: ProjectId) -> Result<Vec<IssueDraft>, RpcError> {
    core.db(move |db| store::list(db, &project_id)).await
}

pub async fn get(core: &Core, draft_id: String) -> Result<IssueDraft, RpcError> {
    let draft = core.db(move |db| store::get(db, &draft_id)).await?;
    draft.ok_or_else(gone)
}

/// The project an open draft's issue goes to.
pub(crate) async fn project_of(core: &Core, draft_id: String) -> Result<Project, RpcError> {
    core.db(move |db| project(db, &open(db, &draft_id)?.0))
        .await
}

/// Whether the owner can still post or discard it here.
pub(crate) async fn is_open(core: &Core, draft_id: String) -> Result<bool, RpcError> {
    let draft = core.db(move |db| store::open(db, &draft_id)).await?;
    Ok(draft.is_ok())
}

pub async fn create(core: &Core, params: DraftCreateParams) -> Result<IssueDraft, RpcError> {
    let chat = params.thread_id.clone();
    let project = core.db(move |db| {
        let Some(thread) = threads::get(db, &chat)? else {
            return Ok(None);
        };
        let session = sessions::get(db, &thread.session_id)?;
        Ok(session.map(|session| session.project_id))
    });
    // Before the card shows, as it says where the issue would go.
    if let Some(project) = project.await? {
        local_issues::look_for_remote(core, &project).await?;
    }
    let params = DraftCreateParams {
        labels: matching(&params.title, params.labels),
        ..params
    };
    core.change(move |db, out| {
        session_of(db, Some(&params.thread_id))?;
        let draft = store::create(db, params)?.ok_or_else(|| refuse(no_such_chat()))?;
        out.broadcast::<OnDraftChanged>(&draft);
        Ok(draft)
    })
    .await
}

pub async fn update(core: &Core, params: DraftUpdateParams) -> Result<IssueDraft, RpcError> {
    core.change(move |db, out| {
        ensure_not_posting(&params.draft_id)?;
        let (draft, _) = open(db, &params.draft_id)?;
        let title = params.title.as_deref().unwrap_or(&draft.title);
        let labels = matching(title, params.labels.unwrap_or(draft.labels));
        let params = DraftUpdateParams {
            labels: Some(labels),
            ..params
        };
        announce(store::update(db, params)?, out)
    })
    .await
}

pub async fn discard(core: &Core, draft_id: String) -> Result<IssueDraft, RpcError> {
    core.change(move |db, out| {
        ensure_not_posting(&draft_id)?;
        open(db, &draft_id)?;
        announce(store::discard(db, &draft_id)?, out)
    })
    .await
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
        .db(move |db| {
            let (draft, session) = open(db, &id)?;
            let project = project(db, &draft)?;
            if !posting().insert(id) {
                return Err(refuse(conflict(BEING_POSTED)));
            }
            let working = session.map(|session| work.begin(&session));
            Ok((draft, project, working))
        })
        .await?;
    let _claim = Claim(draft_id.clone());
    let issue = create_issue(project, draft).await?;
    core.change(move |db, out| announce(store::mark_posted(db, &draft_id, issue)?, out))
        .await
}

/// Posts the draft of a project without a GitHub remote into Feresa, in one step, so that no core
/// that ends can leave the issue made and the draft open. `None` when the project is on GitHub.
pub(crate) async fn post_here(
    core: &Core,
    draft_id: String,
) -> Result<Option<IssueDraft>, RpcError> {
    core.change(move |db, out| {
        let (draft, _) = open(db, &draft_id)?;
        let project = project(db, &draft)?;
        if project.github.is_some() {
            return Ok(None);
        }
        ensure_not_posting(&draft_id)?;
        let new = NewIssue {
            title: draft.title,
            body: draft.body,
            labels: draft.labels,
            assignees: draft.assignees,
            author: local_issues::CLAUDE,
        };
        let link = local_issues::make(db, out, &project.id, new)?;
        let link = link.ok_or_else(|| refuse(gone()))?;
        announce(store::mark_posted(db, &draft_id, link)?, out).map(Some)
    })
    .await
}

/// The draft while it may still be changed or posted here, and its chat's session.
fn open(db: &Connection, id: &str) -> anyhow::Result<(IssueDraft, Option<SessionId>)> {
    let draft = store::open(db, id)?.map_err(refusal)?;
    let session = session_of(db, draft.thread_id.as_ref())?;
    Ok((draft, session))
}

fn project(db: &Connection, draft: &IssueDraft) -> anyhow::Result<Project> {
    projects::get(db, &draft.project_id)?.ok_or_else(|| refuse(gone()))
}

/// The chat's session, or why its drafts cannot be changed on this device. A draft outlives its
/// chat, and then has no session to ask about.
fn session_of(db: &Connection, thread: Option<&ThreadId>) -> anyhow::Result<Option<SessionId>> {
    let thread = match thread {
        Some(id) => threads::get(db, id)?,
        None => None,
    };
    let Some(thread) = thread else {
        return Ok(None);
    };
    let session = sessions::get(db, &thread.session_id)?;
    match session.and_then(|session| not_here(&session.place)) {
        Some(refused) => Err(refuse(refused)),
        None => Ok(Some(thread.session_id)),
    }
}

struct Claim(String);

impl Drop for Claim {
    fn drop(&mut self) {
        posting().remove(&self.0);
    }
}

fn posting() -> MutexGuard<'static, BTreeSet<String>> {
    lock(&POSTING)
}

fn ensure_not_posting(id: &str) -> anyhow::Result<()> {
    if posting().contains(id) {
        return Err(refuse(conflict(BEING_POSTED)));
    }
    Ok(())
}

fn announce(changed: Result<IssueDraft, Refused>, out: &mut Outbox) -> anyhow::Result<IssueDraft> {
    let draft = changed.map_err(refusal)?;
    out.broadcast::<OnDraftChanged>(&draft);
    Ok(draft)
}

fn refusal(refused: Refused) -> anyhow::Error {
    refuse(match refused {
        Refused::Missing => gone(),
        Refused::Closed(DraftState::Posted) => conflict("That draft was posted already."),
        Refused::Closed(_) => conflict("That draft was discarded."),
        Refused::Elsewhere => conflict("That draft is on your other device, with its session."),
    })
}

fn gone() -> RpcError {
    not_found("That draft is gone.")
}
