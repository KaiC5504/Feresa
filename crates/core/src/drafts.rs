//! Issues Claude drafts in a chat, kept by the core until they are posted or discarded. Every
//! change is broadcast as `draft.changed`, so each card shows the draft as it is now.

use std::collections::BTreeSet;
use std::future::Future;
use std::sync::{Mutex, MutexGuard, PoisonError};

use feresa_protocol::{
    DraftCreateParams, DraftState, DraftUpdateParams, GithubLink, IssueDraft, OnDraftChanged,
    Project, ProjectId, RpcError,
};

use crate::Core;
use crate::router::{conflict, internal, not_found};
use crate::store::drafts::{self as store, Refused};
use crate::store::projects;

/// Drafts whose issue GitHub is making now. Nothing else may change them meanwhile, so what is
/// posted is what the card shows, and a second Post cannot make a second issue.
static POSTING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

const BEING_POSTED: &str = "That draft is being posted.";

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

pub async fn create(core: &Core, params: DraftCreateParams) -> Result<IssueDraft, RpcError> {
    core.commit(move |db, out| {
        let draft = store::create(db, params)?;
        if let Some(draft) = &draft {
            out.broadcast::<OnDraftChanged>(draft);
        }
        Ok(draft)
    })
    .await
    .map_err(internal)?
    .ok_or_else(|| not_found("That chat does not exist."))
}

pub async fn update(core: &Core, params: DraftUpdateParams) -> Result<IssueDraft, RpcError> {
    core.commit(move |db, out| {
        if posting().contains(&params.draft_id) {
            return Ok(Err(conflict(BEING_POSTED)));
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
        let changed = store::discard(db, &draft_id)?;
        Ok(announce(changed, out))
    })
    .await
    .map_err(internal)?
}

/// Posts the draft as it is stored now, edits included, through `create_issue`, which the
/// handler gives as `github::create_issue`. A post that fails leaves the draft as it was.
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
    // Claimed under the database lock, where every other change to a draft checks for it.
    let (draft, project) = core
        .store
        .call(move |db| {
            let draft = match store::open(db, &id)? {
                Ok(draft) => draft,
                Err(refused) => return Ok(Err(refusal(refused))),
            };
            let Some(project) = projects::get(db, &draft.project_id)? else {
                return Ok(Err(gone()));
            };
            if !posting().insert(id) {
                return Ok(Err(conflict(BEING_POSTED)));
            }
            Ok(Ok((draft, project)))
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
