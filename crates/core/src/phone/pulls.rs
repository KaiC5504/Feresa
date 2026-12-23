//! How the checks of the sessions' pull requests go, asked of GitHub only while a phone is here:
//! when it connects, when a chat stops, and again and again while checks run.

use std::collections::HashMap;
use std::sync::Arc;

use feresa_phone_protocol::{PullMark, PullState};
use feresa_protocol::{CheckState, GithubKind, GithubLink, GithubState, ProjectId, Session};
use tokio::sync::{Notify, watch};

use crate::Core;
use crate::github;
use crate::store::sessions;

/// The pull requests that can matter to Home at once.
const MOST: usize = 20;

pub(super) type Checks = HashMap<(ProjectId, u32), CheckState>;

#[derive(Default)]
pub(super) struct Pulls {
    checks: watch::Sender<Checks>,
    /// Whether any phone is connected.
    here: watch::Sender<bool>,
    look: Notify,
}

impl Pulls {
    pub fn checks(&self) -> watch::Receiver<Checks> {
        self.checks.subscribe()
    }

    pub fn phones_are_here(&self, here: bool) {
        self.here
            .send_if_modified(|was| std::mem::replace(was, here) != here);
    }

    /// Something may have been pushed.
    pub fn look_again(&self) {
        self.look.notify_one();
    }
}

pub(super) async fn keep(core: Arc<Core>) {
    let pulls = &core.phones.pulls;
    let waits = core.config.phone_waits;
    let mut here = pulls.here.subscribe();
    while here.wait_for(|here| *here).await.is_ok() {
        let running = look(&core).await;
        tokio::select! {
            () = tokio::time::sleep(waits.checks), if running => {}
            () = pulls.look.notified() => {}
            _ = here.wait_for(|here| !here) => {}
        }
    }
}

/// Whether any checks are still running.
async fn look(core: &Arc<Core>) -> bool {
    let sessions = core.store.call(|db| sessions::list(db, None)).await;
    let mut sessions = sessions.unwrap_or_else(|err| {
        tracing::error!("reading the sessions to look at their pull requests failed: {err:#}");
        Vec::new()
    });
    sessions.sort_by_key(|session| std::cmp::Reverse(session.updated_ms));
    let mut open: Vec<(ProjectId, u32)> = Vec::new();
    for session in sessions.iter().filter(|session| !session.archived) {
        let Some(pull) = session.pull.as_ref().filter(|pull| is_open(pull)) else {
            continue;
        };
        let pull = (session.project_id.clone(), pull.number);
        if open.len() < MOST && !open.contains(&pull) {
            open.push(pull);
        }
    }
    let checks = &core.phones.pulls.checks;
    checks.send_if_modified(|checks| {
        let before = checks.len();
        checks.retain(|pull, _| open.contains(pull));
        checks.len() != before
    });
    for pull in &open {
        let (project_id, number) = pull;
        let summary = github::summary(core, project_id, GithubKind::Pull, *number).await;
        let state = match summary {
            Ok(summary) => summary.checks.map(|checks| checks.state),
            Err(err) => {
                tracing::debug!("asking for the checks of #{number} failed: {}", err.message);
                continue;
            }
        };
        checks.send_if_modified(|checks| {
            let before = match state {
                Some(state) => checks.insert(pull.clone(), state),
                None => checks.remove(pull),
            };
            before != state
        });
    }
    let running = |state: &CheckState| *state == CheckState::Pending;
    checks.borrow().values().any(running)
}

fn is_open(pull: &GithubLink) -> bool {
    pull.state.is_none_or(|state| state == GithubState::Open)
}

pub(super) fn mark(session: &Session, checks: &Checks) -> Option<PullMark> {
    let pull = session.pull.as_ref()?;
    let known = checks.get(&(session.project_id.clone(), pull.number));
    let state = match (pull.state, known) {
        (Some(GithubState::Merged), _) => PullState::Merged,
        (Some(GithubState::Closed | GithubState::Completed), _) => PullState::Closed,
        (_, Some(CheckState::Pending)) => PullState::Checking,
        (_, Some(CheckState::Success)) => PullState::Passed,
        (_, Some(CheckState::Failure)) => PullState::Failed,
        (_, Some(CheckState::Neutral) | None) => PullState::Open,
    };
    Some(PullMark {
        number: pull.number,
        state,
    })
}
