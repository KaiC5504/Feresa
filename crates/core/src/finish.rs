//! Whether a session can go without losing anything, asked by its Claude once the work is done.
//! The delete dialog asks the same of `worktrees::survey`, so a session found safe here gets no
//! warning there.

use std::path::{Path, PathBuf};

use feresa_protocol::{
    FinishCard, FinishReport, GithubLink, GithubState, OnSessionChanged, RpcError, Session,
    SessionFinishParams, SessionId, ThreadId, WorktreeCheck,
};
use sha2::{Digest, Sha256};

use crate::handlers::sessions::{shares_worktree, with_its_branch};
use crate::landing::Stage;
use crate::made::{self, Agreed, Kind, Outcome, Scope, Why};
use crate::moves::latest;
use crate::moves::wire::hex;
use crate::router::internal;
use crate::store::{landings, sessions, threads, work_through};
use crate::worktrees::{Losses, path_key};
use crate::{Core, chats, git, github, landing, works_in, worktrees};

pub(crate) async fn finish(
    core: &Core,
    params: SessionFinishParams,
) -> Result<FinishReport, RpcError> {
    let SessionFinishParams {
        thread_id: chat,
        scratch_repositories,
        card,
    } = params;
    let thread = core.chat(&chat).await?;
    let asks = Asks {
        chat: Some(&chat),
        given_up: scratch_repositories.as_deref(),
        card,
    };
    check(core, &thread.session_id, asks).await
}

/// The same from Feresa itself, once a merge and what follows it are done.
pub(crate) async fn by_itself(core: &Core, session: &SessionId) -> Result<FinishReport, RpcError> {
    let folder = core.session(session).await?;
    // The merge was made on GitHub, and git here knows of it only after this.
    latest::compare(Path::new(folder.folder()), false).await;
    let asks = Asks {
        chat: None,
        given_up: None,
        card: None,
    };
    check(core, session, asks).await
}

struct Asks<'a> {
    /// Its own turn does not count as work still running.
    chat: Option<&'a ThreadId>,
    /// The code of the scratch repositories that may go.
    given_up: Option<&'a str>,
    card: Option<FinishCard>,
}

async fn check(core: &Core, id: &SessionId, asks: Asks<'_>) -> Result<FinishReport, RpcError> {
    // Held to the end: a move must not pack what this removes.
    let (session, _working) = core.work_in(id).await?;
    let session = with_its_branch(core, session).await;
    let id = session.id.clone();
    let by_itself = core.db(move |db| work_through::is_by_itself(db, &id));
    let waits = to_come(core, &session).await?.and_then(Stage::merging);
    let merged = if by_itself.await? && waits.is_none() {
        merged(core, &session).await?
    } else {
        Ok(None)
    };
    let mut report = match merged {
        Ok(merged) => {
            let mut report = look(core, &session, asks).await;
            if let (Ok(report), Some(merged)) = (&mut report, merged) {
                report.facts.insert(0, merged);
            }
            report
        }
        Err(open) => Ok(not_safe(vec![open], Vec::new())),
    };
    if let Ok(report) = &mut report {
        report.still_here = made::asked::still_here(core, &session)
            .await
            .map_err(internal)?;
    }
    // One that was safe before is not any more once something is left, or nobody can tell.
    let safe = report.as_ref().is_ok_and(|report| report.safe);
    let came = core.change(move |db, out| {
        // A pull request may have been handed over while this looked.
        let came = landing::stage_in(&landings::of_session(db, &session.id)?);
        let safe = safe && came.is_none();
        if let Some(session) = sessions::set_safe_to_remove(db, &session.id, safe)? {
            out.broadcast::<OnSessionChanged>(&session);
        }
        Ok(came)
    });
    match (came.await?, report) {
        (Some(stage), Ok(report)) if report.safe => Ok(not_safe(vec![stage.left()], report.facts)),
        (_, report) => report,
    }
}

/// What is still to come of a pull request the session handed over.
async fn to_come(core: &Core, session: &Session) -> Result<Option<Stage>, RpcError> {
    let id = session.id.clone();
    let kept = core.db(move |db| landings::of_session(db, &id)).await?;
    Ok(landing::stage_in(&kept))
}

/// What became of the pull request of a session Claude works in by itself: the fact that it is
/// merged, or why the session is not finished.
async fn merged(
    core: &Core,
    session: &Session,
) -> Result<Result<Option<String>, String>, RpcError> {
    let Some(pull) = github::session_pull_now(core, session).await? else {
        return Ok(Ok(None));
    };
    Ok(match pull.state {
        Some(GithubState::Merged) => Ok(Some(format!("Merged in #{}", pull.number))),
        Some(GithubState::Open) => Err(format!(
            "Pull request #{} is not merged yet. Hand it to merge_when_passed.",
            pull.number
        )),
        _ => Ok(None),
    })
}

/// Repositories that began in the session's temp folder and never left it, with work saved nowhere
/// else. Test runs leave them behind by the hundred, so they are told as one.
#[derive(Default)]
struct Scratch {
    repos: Vec<PathBuf>,
    losses: Losses,
}

impl Scratch {
    /// The same only for the same repositories with the same unsaved work.
    fn code(&self) -> String {
        let mut names: Vec<String> = self.repos.iter().map(|it| path_key(it)).collect();
        names.extend(self.losses.names().map(str::to_owned));
        names.sort();
        hex(&Sha256::digest(names.join("\n"))[..4])
    }

    /// Its Claude gives them up by a code it has only from being told of these very ones; where
    /// anything about them changed since, it is told again.
    fn given_up(self, code: Option<&str>, temp: &Path) -> Result<Agreed, String> {
        const NAMED: usize = 10;
        let n = self.repos.len();
        if n == 0 {
            return Ok(Agreed::Nothing);
        }
        let own = self.code();
        if code == Some(own.as_str()) {
            return Ok(Agreed::Losses(self.losses));
        }
        let name = |repo: &PathBuf| {
            repo.strip_prefix(temp)
                .unwrap_or(repo)
                .display()
                .to_string()
        };
        let names: Vec<String> = self.repos.iter().take(NAMED).map(name).collect();
        let more = match n.saturating_sub(NAMED) {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        Err(format!(
            "{} in {} with work saved nowhere else: {}{more}. If this session's own commands made all of them and nothing in them is wanted, such as what tests left behind, call finish_session with scratch_repositories \"{own}\", and Feresa deletes them.",
            scratch_repositories(n),
            temp.display(),
            names.join(", ")
        ))
    }
}

fn scratch_repositories(n: usize) -> String {
    let ending = if n == 1 { "y" } else { "ies" };
    format!("{n} scratch repositor{ending}")
}

/// Checks the session, and cleans up what else it made when nothing is left.
async fn look(core: &Core, session: &Session, asks: Asks<'_>) -> Result<FinishReport, RpcError> {
    let mut facts = Vec::new();
    let mut left = still_working(core, session, asks.chat).await?;
    let stage = to_come(core, session).await?;
    let waits = stage.and_then(Stage::merging).is_some();
    match own_place(core, session, waits).await? {
        Ok(fact) => {
            facts.push(fact);
            if stage.is_none() {
                left.extend(open_pull(core, session).await?);
            }
        }
        Err(unsaved) => left.extend(unsaved),
    }
    let mut branches = Vec::new();
    let temp = made::temp_dir(core, &session.id);
    let mut scratch = Scratch::default();
    for folder in made::found(core, &session.id).await.map_err(internal)? {
        if let Ok(survey) = &folder.holds {
            branches.push(survey.check.branch.clone());
            if folder.kind != Kind::Chat
                && !survey.losses.is_empty()
                && made::is_apart(&temp, &folder.path)
                && worktrees::is_only_in(&temp, &folder.path).await
            {
                scratch.losses.add(survey.losses.clone());
                scratch.repos.push(folder.path);
                continue;
            }
        }
        if let Some(why) = made::kept_by(&Agreed::Nothing, folder.holds) {
            left.extend(told(&folder.path, folder.kind, &why));
        }
    }
    let repos = scratch.repos.clone();
    let agreed = scratch
        .given_up(asks.given_up, &temp)
        .unwrap_or_else(|told| {
            left.push(told);
            Agreed::Nothing
        });
    if let Some(stage) = stage {
        let later = match asks.card {
            Some(card) if left.is_empty() => landing::finish_later(core, &session.id, card).await?,
            _ => false,
        };
        left.push(stage.left());
        return Ok(FinishReport {
            later,
            ..not_safe(left, Vec::new())
        });
    }
    if !left.is_empty() {
        return Ok(not_safe(left, Vec::new()));
    }
    facts.extend(unmerged(session, branches).await);

    let outcomes = made::remove(core, &session.id, Scope::Finish(agreed))
        .await
        .map_err(internal)?;
    works_in::settle(core, session).await.map_err(internal)?;
    for one in &outcomes {
        match &one.kept {
            Some(Why::Shared | Why::NotOurs) => facts.push(format!(
                "{} stays, as it is not only this session's",
                one.path.display()
            )),
            Some(Why::Around) => facts.push(format!(
                "{} stays, as a worktree inside it does",
                one.path.display()
            )),
            Some(why) => left.extend(told(&one.path, one.kind, why)),
            None => {}
        }
    }
    let went = |repo: &&PathBuf| {
        let mut kept = outcomes.iter().filter(|one| one.kept.is_some());
        !kept.any(|one| one.path == **repo)
    };
    match repos.iter().filter(went).count() {
        0 => {}
        n => facts.push(format!("{} deleted", scratch_repositories(n))),
    }
    facts.extend(removed(&outcomes));
    // Another chat may have begun while the folders went.
    left.extend(still_working(core, session, asks.chat).await?);
    if !left.is_empty() {
        return Ok(not_safe(left, facts));
    }
    facts.push("Nothing is still running".into());
    Ok(FinishReport {
        safe: true,
        ..not_safe(left, facts)
    })
}

/// Names the branches that stay and hold work the session's base does not have.
async fn unmerged(session: &Session, mut branches: Vec<String>) -> Option<String> {
    let folder = Path::new(&session.workdir);
    let on = git::branch(folder).await;
    let base = match &session.worktree {
        Some(worktree) => {
            branches.splice(0..0, on.filter(|on| *on != worktree.branch));
            worktree.base.clone()
        }
        None => on?,
    };
    let mut staying: Vec<String> = Vec::new();
    for branch in branches {
        if branch.is_empty() || staying.contains(&branch) {
            continue;
        }
        match worktrees::is_merged(folder, &branch, &base).await {
            Ok(true) => {}
            Ok(false) => staying.push(branch),
            Err(err) => tracing::warn!("cannot tell whether {branch} is merged: {err:#}"),
        }
    }
    let last = staying.pop()?;
    let (names, stay) = if staying.is_empty() {
        (format!("The branch {last}"), "stays")
    } else {
        (
            format!("The branches {} and {last}", staying.join(", ")),
            "stay",
        )
    };
    Some(format!("{names} {stay}, not merged into {base}"))
}

fn not_safe(left: Vec<String>, facts: Vec<String>) -> FinishReport {
    FinishReport {
        safe: false,
        later: false,
        left,
        facts,
        still_here: Vec::new(),
    }
}

/// What the session's chats still do, apart from the turn of the one that asks.
async fn still_working(
    core: &Core,
    session: &Session,
    asks: Option<&ThreadId>,
) -> Result<Vec<String>, RpcError> {
    let id = session.id.clone();
    let chats = core.db(move |db| threads::list(db, &id)).await?;
    let mut left = Vec::new();
    for chat in chats {
        let doing = core.threads.doing(&chat.id).await;
        if !doing.background.is_empty() {
            let tasks: Vec<_> = doing.background.iter().map(|it| it.name.as_str()).collect();
            left.push(format!(
                "Still running in the background: {}. Wait for it or stop it.",
                tasks.join(", ")
            ));
        } else if doing.turn.is_some() && asks != Some(&chat.id) {
            left.push(format!(
                "{} of this session, \"{}\", is still working.",
                if asks.is_some() {
                    "Another chat"
                } else {
                    "A chat"
                },
                chat.title
            ));
        }
    }
    Ok(left)
}

/// Says so when the session's pull request is open and nobody waits to merge it: the owner would
/// take the work for done. One on a branch of the owner's own is theirs.
async fn open_pull(core: &Core, session: &Session) -> Result<Option<String>, RpcError> {
    let is_open = |pull: &GithubLink| pull.state == Some(GithubState::Open) && pull.head.is_some();
    if !session.pull.as_ref().is_some_and(is_open) {
        return Ok(None);
    }
    let id = session.id.clone();
    if core.db(move |db| sessions::reuses_branch(db, &id)).await? {
        return Ok(None);
    }
    // Without GitHub, what was last known of it counts.
    let now = match github::session_pull_now(core, session).await {
        Ok(now) => now,
        Err(_) => session.pull.clone(),
    };
    Ok(now.filter(is_open).map(|pull| {
        format!(
            "Pull request #{} is not merged yet. Hand it to merge_when_passed if you may merge it. Otherwise tell the owner that it waits for them, and that the session stays until then.",
            pull.number
        )
    }))
}

/// What the session's own folder and branch hold: a fact when all is saved, or what is not. A
/// branch that Feresa `waits` to merge is no more than that.
async fn own_place(
    core: &Core,
    session: &Session,
    waits: bool,
) -> Result<Result<String, Vec<String>>, RpcError> {
    let Some(worktree) = &session.worktree else {
        if chats::has(core, &session.id).await.map_err(internal)? {
            return Ok(Ok(match &session.became {
                Some(project) => format!("Its files are in the project {project}"),
                None => "It worked in a folder of its own, not in a project".into(),
            }));
        }
        return Ok(Ok(
            "It worked in the project's own folder, whose files all stay".into(),
        ));
    };
    if !worktree.made_by_feresa || shares_worktree(core, session).await? {
        return Ok(Ok("Its folder stays with everything in it".into()));
    }
    let id = session.id.clone();
    let branch_kept = core.db(move |db| sessions::reuses_branch(db, &id)).await?;
    let check = match worktrees::survey(session, false).await {
        Ok(survey) => survey.map(|survey| survey.check),
        Err(err) => return Ok(Err(vec![err.message])),
    };
    let base = worktree.base.trim_start_matches("origin/");
    let Some(check) = check else {
        return Ok(Ok("All work is committed".into()));
    };
    let mut left = unsaved(&check);
    if !branch_kept && !check.merged && !(waits && check.unpushed == 0) {
        let branch = &check.branch;
        left.push(match check.unpushed {
            0 => format!(
                "The branch {branch} is pushed but not merged into {}, as far as this PC knows. If it was merged on GitHub, run git fetch.",
                worktree.base
            ),
            n => format!(
                "The branch {branch} has {} that {} not pushed, and is not merged into {}.",
                count(n, "commit"),
                if n == 1 { "is" } else { "are" },
                worktree.base
            ),
        });
    }
    if !left.is_empty() {
        return Ok(Err(left));
    }
    Ok(Ok(if branch_kept {
        format!(
            "All work is committed, and the branch {} stays",
            worktree.branch
        )
    } else if check.branch.is_empty()
        || git::branch(Path::new(&session.workdir)).await.as_ref() != Some(&worktree.branch)
    {
        "All work is committed".into()
    } else {
        format!("All work is committed and merged into {base}")
    }))
}

fn unsaved(check: &WorktreeCheck) -> Vec<String> {
    let mut left = Vec::new();
    if check.uncommitted > 0 {
        left.push(format!(
            "{} in {} not committed.",
            count(check.uncommitted, "file"),
            check.path
        ));
    }
    if check.unbranched > 0 {
        left.push(format!(
            "{} in {} saved nowhere else.",
            count(check.unbranched, "commit"),
            check.path
        ));
    }
    left
}

fn told(path: &Path, kind: Kind, why: &Why) -> Vec<String> {
    let path = path.display();
    match why {
        Why::Unsaved(check) if kind == Kind::Chat => vec![format!(
            "{} in {path} would go with this chat. Ask the owner whether they want to keep any of it.",
            count(check.uncommitted, "file")
        )],
        Why::Unsaved(check) => unsaved(check),
        Why::InUse => vec![format!("{path} is locked, or a program still works in it.")],
        Why::Unreadable => vec![format!("Git cannot tell what {path} holds.")],
        Why::Around | Why::Shared | Why::NotOurs => Vec::new(),
    }
}

fn removed(outcomes: &[Outcome]) -> Vec<String> {
    let of = |kind: Kind| {
        let gone = outcomes
            .iter()
            .filter(move |one| one.kind == kind && one.kept.is_none());
        let freed: Option<u64> = gone.clone().map(|one| one.freed).sum();
        (gone.count(), freed)
    };
    let freed = |bytes: Option<u64>| {
        bytes.map_or_else(String::new, |bytes| format!(", {} freed", size(bytes)))
    };
    let mut facts = Vec::new();
    let (worktrees, bytes) = of(Kind::Worktree);
    if worktrees > 0 {
        let n = u32::try_from(worktrees).unwrap_or(u32::MAX);
        facts.push(format!(
            "{} removed{}",
            count(n, "extra worktree"),
            freed(bytes)
        ));
    }
    let (_, bytes) = of(Kind::Temp);
    if bytes != Some(0) {
        facts.push(format!("Temp files removed{}", freed(bytes)));
    }
    facts
}

fn count(n: u32, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

fn size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    const GB: u64 = MB * 1024;
    match bytes {
        GB.. => format!("{:.1} GB", bytes as f64 / GB as f64),
        MB.. => format!("{} MB", bytes / MB),
        _ => format!("{} KB", bytes.div_ceil(KB)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_windows_shows_them() {
        assert_eq!(size(9_771_050_598), "9.1 GB");
        assert_eq!(size(671_088_640), "640 MB");
        assert_eq!(size(500), "1 KB");
    }
}
