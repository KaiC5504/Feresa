//! A session's pull request: found by the branch its folder is on, wherever the pull request was
//! made, and kept as GitHub last answered for it.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use feresa_protocol::{
    ErrorCode, GithubKind, GithubLink, GithubRepo, GithubState, GithubSummary, OnSessionChanged,
    ProjectId, RpcError, Session, SessionId, SessionStatus,
};
use futures_util::StreamExt;
use serde_json::json;
use tokio::sync::Notify;

use super::parse::BranchPulls;
use super::{gql, linked, parse, queries, unreadable};
use crate::Core;
use crate::git::{self, Head};
use crate::router::internal;
use crate::store::sessions::Left;
use crate::store::{projects, sessions};

/// How long a listed folder's pull request is not looked up again, so a window that reconnects
/// again and again does not keep `gh` busy.
const LISTED_AGAIN_AFTER: Duration = Duration::from_secs(60);
const LOOKUPS_AT_ONCE: usize = 4;

/// A folder sessions work in: a worktree, or the project's own folder, which its folder sessions
/// share. Every session in it is on its branch, so one answer about that is for them all.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Folder {
    project_id: ProjectId,
    workdir: String,
}

impl Folder {
    fn of(session: &Session) -> Self {
        Folder {
            project_id: session.project_id.clone(),
            workdir: session.folder().to_owned(),
        }
    }
}

#[derive(Default)]
pub(crate) struct PullLookups {
    /// When each folder's pull request was last looked up for a list.
    listed: Mutex<HashMap<Folder, Instant>>,
    /// Folders with a lookup running, each with whether a turn ended in it during the pass under
    /// way: that turn may have pushed or opened a pull request the pass asked about too early.
    busy: Mutex<HashMap<Folder, bool>>,
    /// Told each time a folder is let go.
    freed: Notify,
    /// Each project's default branch, as GitHub last answered: no pull request comes from it,
    /// so a session on it is not asked about again.
    defaults: Mutex<HashMap<ProjectId, String>>,
}

impl PullLookups {
    /// Whether a lookup for `folder` is due at `now`, counting it as made when it is.
    fn due(&self, folder: &Folder, now: Instant) -> bool {
        let mut made = self.listed.lock().unwrap();
        made.retain(|_, at| now.saturating_duration_since(*at) < LISTED_AGAIN_AFTER);
        if made.contains_key(folder) {
            return false;
        }
        made.insert(folder.clone(), now);
        true
    }

    /// Holds `folder` for a lookup; `None` while another holds it, which looks once more when it
    /// is done if `again`.
    fn hold(&self, folder: Folder, again: bool) -> Option<Held<'_>> {
        let mut busy = self.busy.lock().unwrap();
        if let Some(asked) = busy.get_mut(&folder) {
            *asked |= again;
            return None;
        }
        busy.insert(folder.clone(), false);
        Some(Held {
            lookups: self,
            folder,
            let_go: false,
        })
    }

    fn is_default(&self, project_id: &ProjectId, branch: &str) -> bool {
        self.defaults
            .lock()
            .unwrap()
            .get(project_id)
            .is_some_and(|default| default == branch)
    }

    fn set_default(&self, project_id: &ProjectId, default: Option<String>) {
        let mut defaults = self.defaults.lock().unwrap();
        match default {
            Some(default) => defaults.insert(project_id.clone(), default),
            None => defaults.remove(project_id),
        };
    }
}

/// A folder's lookup, from `PullLookups::hold` until `finish` lets it go.
struct Held<'a> {
    lookups: &'a PullLookups,
    folder: Folder,
    let_go: bool,
}

impl Held<'_> {
    /// Starts a pass, which answers every turn that ended before it.
    fn begin(&self) {
        if let Some(asked) = self.lookups.busy.lock().unwrap().get_mut(&self.folder) {
            *asked = false;
        }
    }

    /// Whether a turn ended during the pass, which calls for another; if none did, lets the folder
    /// go in the same lock, so a turn ending meanwhile either is seen here or holds it afresh.
    fn finish(&mut self) -> bool {
        let mut busy = self.lookups.busy.lock().unwrap();
        if busy.get(&self.folder) == Some(&true) {
            return true;
        }
        busy.remove(&self.folder);
        self.let_go = true;
        self.lookups.freed.notify_waiters();
        false
    }
}

/// Lets the folder go when a lookup panics or is dropped before it finished.
impl Drop for Held<'_> {
    fn drop(&mut self) {
        if !self.let_go {
            self.lookups.busy.lock().unwrap().remove(&self.folder);
            self.lookups.freed.notify_waiters();
        }
    }
}

/// Looks up the pull request of the branch checked out in the session's folder, for every session
/// in that folder. When a lookup there is already under way, that one looks once more instead.
pub async fn link_session_pull(core: &Core, session_id: &SessionId) -> Result<(), RpcError> {
    let id = session_id.clone();
    let session = core
        .store
        .call(move |db| sessions::get(db, &id))
        .await
        .map_err(internal)?;
    let Some(session) = session else {
        return Ok(());
    };
    match core.pull_lookups.hold(Folder::of(&session), true) {
        Some(held) => look_up(core, held).await,
        None => Ok(()),
    }
}

/// The session's pull request as GitHub has it now, looked up after a lookup already under way.
pub(crate) async fn session_pull_now(
    core: &Core,
    session: &Session,
) -> Result<Option<GithubLink>, RpcError> {
    let held = loop {
        let mut freed = pin!(core.pull_lookups.freed.notified());
        freed.as_mut().enable();
        match core.pull_lookups.hold(Folder::of(session), false) {
            Some(held) => break held,
            None => freed.await,
        }
    };
    look_up(core, held).await?;
    Ok(core.session(&session.id).await?.pull)
}

async fn look_up(core: &Core, mut held: Held<'_>) -> Result<(), RpcError> {
    loop {
        held.begin();
        let looked_up = link_folder_pull(core, &held.folder).await;
        if !held.finish() {
            return looked_up;
        }
        log_failure(looked_up);
    }
}

/// Links the sessions in `folder` to the pull request GitHub has from the branch checked out
/// there and keeps a linked one's title and state current. A link found by its branch gives way
/// to another branch's pull request once the folder is on that branch, and goes when that branch
/// has none, or when the folder is on the default branch or a detached HEAD. Changes nothing when
/// git cannot say where HEAD is, or a rebase has it detached for a while. Asks nothing of GitHub
/// about the folder without a GitHub remote, on a detached HEAD, or on the default branch once
/// GitHub has named it.
///
/// A session back in the project's folder keeps the pull request of the worktree it left until the
/// folder has one of its own. GitHub is asked about that worktree's branch once the session is
/// idle, and again only while its pull request is open.
async fn link_folder_pull(core: &Core, folder: &Folder) -> Result<(), RpcError> {
    let held = {
        let folder = folder.clone();
        core.store
            .call(move |db| {
                let repo =
                    projects::get(db, &folder.project_id)?.and_then(|project| project.github);
                let Some(repo) = repo else {
                    return Ok(None);
                };
                Ok(Some((repo, sessions_in(db, &folder)?)))
            })
            .await
            .map_err(internal)?
    };
    let Some((repo, stored)) = held else {
        return Ok(());
    };
    let path = Path::new(&folder.workdir);
    if !git::is_repo(path) {
        return Ok(());
    }
    let (on, found) = match git::head(path).await {
        Head::Unknown => return Ok(()),
        Head::Branch(branch) if !core.pull_lookups.is_default(&folder.project_id, &branch) => {
            let answer = branch_pulls(core, &repo, &branch).await?;
            let on = (answer.default_branch.as_ref() != Some(&branch)).then_some(branch);
            core.pull_lookups
                .set_default(&folder.project_id, answer.default_branch);
            (on, answer.pull)
        }
        Head::Branch(_) | Head::Detached => (None, None),
    };
    let mut answers: HashMap<String, Option<GithubLink>> = HashMap::new();
    if found.is_none() {
        for branch in stored.iter().flat_map(Stored::asks) {
            if on.as_ref() == Some(branch) || answers.contains_key(branch) {
                continue;
            }
            let pull = if core.pull_lookups.is_default(&folder.project_id, branch) {
                None
            } else {
                branch_pulls(core, &repo, branch).await?.pull
            };
            answers.insert(branch.clone(), pull);
        }
    }
    let next = move |one: &Stored| {
        let in_project_folder = one.session.worktree.is_none();
        let pull = relinked(
            one.pull.as_ref(),
            on.as_deref(),
            found.clone(),
            in_project_folder,
        );
        let left = one.left_after(found.is_some(), &answers);
        (pull, (left != one.left).then_some(left))
    };
    if stored.iter().all(|one| next(one) == (None, None)) {
        return Ok(());
    }
    let folder = folder.clone();
    core.commit(move |db, out| {
        for one in sessions_in(db, &folder)? {
            let (pull, left) = next(&one);
            let Stored { session, .. } = one;
            if let Some(left) = &left {
                sessions::set_left(db, &session.id, left)?;
            }
            let changed = match pull {
                Some(pull) => {
                    sessions::set_links(db, &session.id, session.issue.as_ref(), pull.as_ref())?
                }
                None => sessions::get(db, &session.id)?,
            };
            if let Some(changed) = changed.filter(|changed| *changed != session) {
                out.broadcast::<OnSessionChanged>(&changed);
            }
        }
        Ok(())
    })
    .await
    .map_err(internal)
}

async fn branch_pulls(
    core: &Core,
    repo: &GithubRepo,
    branch: &str,
) -> Result<BranchPulls, RpcError> {
    let vars = json!({ "owner": repo.owner, "name": repo.repo, "branch": branch });
    let data = gql(core, queries::BRANCH_PULLS, vars).await?;
    parse::branch_pulls(data, branch).map_err(unreadable)
}

struct Stored {
    session: Session,
    /// The link of the folder it is in. `session.pull` can be of a worktree it left.
    pull: Option<GithubLink>,
    left: Left,
}

impl Stored {
    /// The branches of worktrees it left whose pull requests can still change what it shows.
    fn asks(&self) -> impl Iterator<Item = &String> {
        let shown = self.session.works_in.is_none().then_some(&self.left);
        let open = |pull: &&GithubLink| pull.state == Some(GithubState::Open);
        shown.into_iter().flat_map(move |left| {
            let pull = left.pull.as_ref().filter(open);
            let head = pull.and_then(|pull| pull.head.as_ref());
            left.ask.iter().chain(head)
        })
    }

    /// What stays of those worktrees, given the pull requests GitHub has from their branches:
    /// nothing once the project's folder has one of its own.
    fn left_after(
        &self,
        folder_has_one: bool,
        answers: &HashMap<String, Option<GithubLink>>,
    ) -> Left {
        let mut left = self.left.clone();
        if self.session.works_in.is_some() {
            return left;
        }
        if folder_has_one {
            return Left::default();
        }
        match left.ask.as_ref().and_then(|ask| answers.get(ask)) {
            Some(Some(pull)) => {
                return Left {
                    pull: Some(pull.clone()),
                    ask: None,
                };
            }
            // A chat still at work may open one yet.
            Some(None)
                if matches!(
                    self.session.status,
                    SessionStatus::Idle | SessionStatus::Failed
                ) =>
            {
                left.ask = None;
            }
            _ => {}
        }
        let head = left.pull.as_ref().and_then(|pull| pull.head.as_ref());
        if let Some(Some(pull)) = head.and_then(|head| answers.get(head)) {
            left.pull = Some(pull.clone());
        }
        left
    }
}

fn sessions_in(db: &rusqlite::Connection, folder: &Folder) -> anyhow::Result<Vec<Stored>> {
    sessions::list(db, Some(&folder.project_id))?
        .into_iter()
        .filter(|session| !session.archived && session.folder() == folder.workdir)
        .map(|session| {
            let (pull, left) = sessions::pull_and_left(db, &session.id)?;
            Ok(Stored {
                session,
                pull,
                left,
            })
        })
        .collect()
}

/// What a session's link becomes, `None` keeping it, once GitHub `found` the pull request from
/// `on`, the branch its folder is on (`None` when HEAD is detached or on the default branch, which
/// no pull request comes from).
///
/// A link with a head goes with that branch: replaced by the new branch's pull request in any
/// state, or gone when it has none. A worktree's link without one, as the pull request its session
/// started from, is held by its number wherever the branch goes and never given a head. Over a
/// link that stays, another pull request takes it only while open, as one made after the linked
/// one was closed or merged.
fn relinked(
    stored: Option<&GithubLink>,
    on: Option<&str>,
    found: Option<GithubLink>,
    in_project_folder: bool,
) -> Option<Option<GithubLink>> {
    // Only a lookup by branch or Create pull request writes a pull link in the project's folder
    // (sessions start from a pull request in a worktree), so one there without a head came from
    // a branch, which is never the default one.
    let left = stored.is_some_and(|stored| match stored.head.as_deref() {
        Some(head) => Some(head) != on,
        None => in_project_folder && on.is_none(),
    });
    match (stored.filter(|_| !left), found) {
        (None, found) => (left || found.is_some()).then_some(found),
        (Some(_), None) => None,
        (Some(stored), Some(found)) if stored.number == found.number => {
            let found = if stored.head.is_none() && !in_project_folder {
                GithubLink {
                    head: None,
                    ..found
                }
            } else {
                found
            };
            (*stored != found).then_some(Some(found))
        }
        (Some(_), Some(found)) => (found.state == Some(GithubState::Open)).then_some(Some(found)),
    }
}

/// `link_session_pull` where nobody waits for the answer.
pub(crate) async fn link_session_pull_or_log(core: &Core, session_id: &SessionId) {
    log_failure(link_session_pull(core, session_id).await);
}

/// A `gh` that is missing, signed out or not answering is the GitHub page's to say, not the log's
/// after every turn; so is a repository GitHub no longer has or no longer shows this login.
fn log_failure(looked_up: Result<(), RpcError>) {
    match looked_up {
        Ok(()) => {}
        Err(err) if matches!(err.code, ErrorCode::GithubUnavailable | ErrorCode::NotFound) => {
            tracing::debug!("looking up the session's pull request: {}", err.message);
        }
        Err(err) => tracing::warn!(
            "looking up the session's pull request failed: {}",
            err.message
        ),
    }
}

/// Looks up the pull requests of sessions the window listed, off the request and a few at a
/// time: once for each folder they are in, at most once a minute, and not while a lookup there
/// is still under way when its turn comes.
pub(crate) fn link_listed_pulls<'a>(
    core: &Arc<Core>,
    listed: impl IntoIterator<Item = &'a Session>,
) {
    let now = Instant::now();
    let folders: HashSet<Folder> = listed.into_iter().map(Folder::of).collect();
    let due: Vec<Folder> = folders
        .into_iter()
        .filter(|folder| core.pull_lookups.due(folder, now))
        .collect();
    if due.is_empty() {
        return;
    }
    let core = core.clone();
    tokio::spawn(async move {
        futures_util::stream::iter(due)
            .for_each_concurrent(LOOKUPS_AT_ONCE, |folder| {
                let core = &core;
                async move {
                    if let Some(held) = core.pull_lookups.hold(folder, false) {
                        log_failure(look_up(core, held).await);
                    }
                }
            })
            .await;
    });
}

/// Brings every link to this pull request in the project up to what GitHub just answered, so a
/// session's mark follows the tab row's mark, also for a pull request from a fork.
pub(super) async fn refresh_pull_links(
    core: &Core,
    project_id: &ProjectId,
    summary: &GithubSummary,
) -> Result<(), RpcError> {
    if summary.kind != GithubKind::Pull {
        return Ok(());
    }
    let fresh = GithubLink {
        kind: GithubKind::Pull,
        number: summary.number,
        title: summary.title.clone(),
        url: summary.url.clone(),
        state: Some(summary.state),
        head: None,
    };
    let project_id = project_id.clone();
    core.commit(move |db, out| {
        for session in sessions::list(db, Some(&project_id))? {
            let Some(stored) = session
                .pull
                .as_ref()
                .filter(|_| linked(&session, GithubKind::Pull, fresh.number))
            else {
                continue;
            };
            let pull = GithubLink {
                head: stored.head.clone(),
                ..fresh.clone()
            };
            if *stored == pull {
                continue;
            }
            if let Some(session) =
                sessions::set_links(db, &session.id, session.issue.as_ref(), Some(&pull))?
            {
                out.broadcast::<OnSessionChanged>(&session);
            }
        }
        Ok(())
    })
    .await
    .map_err(internal)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pull(number: u32, title: &str, state: GithubState) -> GithubLink {
        GithubLink {
            kind: GithubKind::Pull,
            number,
            title: title.into(),
            url: format!("https://github.com/acme/app/pull/{number}"),
            state: Some(state),
            head: None,
        }
    }

    fn from(head: &str, link: GithubLink) -> GithubLink {
        GithubLink {
            head: Some(head.into()),
            ..link
        }
    }

    #[test]
    fn a_found_pull_request_is_linked_by_these_rules() {
        use GithubState::*;
        let stateless = GithubLink {
            state: None,
            ..pull(7, "Fix", Open)
        };
        let fix = Some("fix");
        let cases = [
            // Nothing linked: any state is linked, and nothing found changes nothing.
            (
                None,
                fix,
                Some(from("fix", pull(7, "Fix", Merged))),
                Some(Some(from("fix", pull(7, "Fix", Merged)))),
            ),
            (None, fix, None, None),
            // The same one: its title and state follow GitHub.
            (
                Some(from("fix", pull(7, "Fix", Open))),
                fix,
                Some(from("fix", pull(7, "Fix", Open))),
                None,
            ),
            (
                Some(from("fix", pull(7, "Fix", Open))),
                fix,
                Some(from("fix", pull(7, "Fix it", Merged))),
                Some(Some(from("fix", pull(7, "Fix it", Merged)))),
            ),
            // Another one: only an open one replaces it.
            (
                Some(from("fix", pull(7, "Fix", Merged))),
                fix,
                Some(from("fix", pull(9, "Again", Open))),
                Some(Some(from("fix", pull(9, "Again", Open)))),
            ),
            (
                Some(from("fix", pull(7, "Fix", Open))),
                fix,
                Some(from("fix", pull(5, "Old", Closed))),
                None,
            ),
            // Its branch still checked out with nothing found for it: it stays.
            (Some(from("fix", pull(7, "Fix", Open))), fix, None, None),
            // The folder left its branch, for the default one, none or another: the link goes,
            // or becomes the new branch's of any state.
            (
                Some(from("fix", pull(7, "Fix", Open))),
                None,
                None,
                Some(None),
            ),
            (
                Some(from("fix", pull(7, "Fix", Open))),
                Some("other"),
                None,
                Some(None),
            ),
            (
                Some(from("fix", pull(7, "Fix", Open))),
                Some("old"),
                Some(from("old", pull(3, "Old", Merged))),
                Some(Some(from("old", pull(3, "Old", Merged)))),
            ),
            // One linked without its branch, on a branch that may be its own: it stays...
            (Some(pull(7, "Fix", Open)), Some("other"), None, None),
            (
                Some(pull(7, "Fix", Closed)),
                fix,
                Some(from("fix", pull(5, "Old", Merged))),
                None,
            ),
        ];
        for (stored, on, found, expected) in cases {
            for in_project_folder in [true, false] {
                assert_eq!(
                    relinked(stored.as_ref(), on, found.clone(), in_project_folder),
                    expected,
                    "{stored:?} on {on:?} then {found:?}, in the project folder: {in_project_folder}"
                );
            }
        }
        // One without its branch in a worktree is the pull request its session started from:
        // kept on the default branch or none, and kept head-less when its own branch answers.
        let found = || Some(from("fix", pull(7, "Fix", Open)));
        assert_eq!(
            relinked(Some(&pull(7, "Fix", Open)), None, None, false),
            None
        );
        assert_eq!(
            relinked(Some(&pull(7, "Fix", Open)), fix, found(), false),
            None
        );
        assert_eq!(
            relinked(Some(&stateless), fix, found(), false),
            Some(Some(pull(7, "Fix", Open)))
        );
        // In the project's folder, one came from a branch: it goes from the default branch or
        // none, and takes the branch that answers with it.
        assert_eq!(
            relinked(Some(&pull(7, "Fix", Open)), None, None, true),
            Some(None)
        );
        assert_eq!(
            relinked(Some(&pull(7, "Fix", Open)), fix, found(), true),
            Some(found())
        );
        assert_eq!(
            relinked(Some(&stateless), fix, found(), true),
            Some(found())
        );
    }

    fn folder(workdir: &str) -> Folder {
        Folder {
            project_id: ProjectId("p".into()),
            workdir: workdir.into(),
        }
    }

    #[test]
    fn a_listed_folder_is_looked_up_once_a_minute() {
        let lookups = PullLookups::default();
        let (one, two) = (folder("one"), folder("two"));
        let start = Instant::now();
        assert!(lookups.due(&one, start));
        assert!(!lookups.due(&one, start + Duration::from_secs(59)));
        assert!(lookups.due(&two, start + Duration::from_secs(59)));
        assert!(lookups.due(&one, start + LISTED_AGAIN_AFTER));
        assert!(!lookups.due(&two, start + LISTED_AGAIN_AFTER));
    }

    #[test]
    fn a_folder_is_looked_up_once_at_a_time() {
        let lookups = PullLookups::default();
        let mut held = lookups.hold(folder("one"), false).unwrap();
        assert!(lookups.hold(folder("two"), false).is_some());
        assert!(lookups.hold(folder("one"), false).is_none());
        // A turn's end before a pass is that pass's to answer.
        assert!(lookups.hold(folder("one"), true).is_none());
        held.begin();
        // One during it is one more pass, however many ended.
        assert!(lookups.hold(folder("one"), true).is_none());
        assert!(lookups.hold(folder("one"), true).is_none());
        assert!(held.finish());
        held.begin();
        assert!(!held.finish());
        assert!(lookups.hold(folder("one"), false).is_some());
        // Finished, the old hold lets go of nothing it no longer has.
        let again = lookups.hold(folder("one"), false).unwrap();
        drop(held);
        assert!(lookups.hold(folder("one"), false).is_none());
        drop(again);
        // A lookup dropped unfinished lets its folder go.
        assert!(lookups.hold(folder("one"), false).is_some());
    }
}
