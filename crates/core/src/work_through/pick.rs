//! Claude picking the issues of a run: the first list, which waits for the owner's Start, and the
//! next ones of a run that goes on until the owner stops it.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use feresa_protocol::{
    GithubSummary, OnWorkThroughChanged, ProjectId, RpcError, WorkGroup, WorkIssue, WorkIssueState,
    WorkPick, WorkState, WorkThrough, WorkThroughPickParams, WorkThroughStartPickedParams,
};
use tokio::task::JoinSet;
use tokio::time::Instant;

use super::{
    MOST_FAILURES, change, check_at_once, count, is_under_way, new_run, plan_is_full, said, settle,
    waiting,
};
use crate::issue_picker::{Offered, PickAsk, Picks};
use crate::router::{bad_request, conflict, github_unavailable, internal, refuse};
use crate::store::random_id;
use crate::store::work_through::{self as store, Kept};
use crate::{Core, github, lock, prefs};

const MOST_ISSUES: u8 = 20;
/// How many are picked at a time in a run that goes on until the owner stops it.
const NEXT_ONES: u8 = 5;
const NOT_NOW: &str = "Claude found none that can be worked on now";

pub(crate) async fn pick(
    core: &Core,
    params: WorkThroughPickParams,
) -> Result<WorkThrough, RpcError> {
    check_at_once(params.at_once)?;
    if params
        .how_many
        .is_some_and(|many| !(1..=MOST_ISSUES).contains(&many))
    {
        return Err(bad_request(format!(
            "Claude can pick between 1 and {MOST_ISSUES} issues."
        )));
    }
    if core.project(&params.project_id).await?.github.is_none() {
        return Err(github_unavailable(github::NO_REMOTE));
    }
    let mut kept = Kept::new(WorkThrough {
        project_id: params.project_id,
        state: WorkState::Proposed,
        at_once: params.at_once,
        issues: Vec::new(),
        held: None,
        pick: Some(WorkPick {
            how_many: params.how_many,
            low_too: params.low_too,
            under_way: true,
            picked_from: None,
            left_out: 0,
        }),
    });
    kept.pick_id = random_id("").map_err(internal)?;
    // Picked again: what was taken out of the list before this one stays out too.
    let project = kept.shown.project_id.clone();
    let before = core.db(move |db| store::get(db, &project)).await?;
    let before = before.filter(|it| it.shown.state == WorkState::Proposed);
    kept.without = before.map(|it| it.without).unwrap_or_default();
    kept.without.extend(params.without);
    new_run(core, kept).await
}

/// Starts these issues of Claude's list; the others are never picked in this run.
pub(crate) async fn start_picked(
    core: &Core,
    params: WorkThroughStartPickedParams,
) -> Result<WorkThrough, RpcError> {
    let started = core.change(move |db, out| {
        let kept = store::get(db, &params.project_id)?;
        let kept = kept.filter(|it| it.shown.state == WorkState::Proposed && !it.is_picking());
        let Some(mut kept) = kept else {
            return Err(refuse(conflict("Claude has no list to start here.")));
        };
        let (left_in, taken_out): (Vec<_>, Vec<_>) = std::mem::take(&mut kept.shown.issues)
            .into_iter()
            .partition(|issue| params.issues.contains(&issue.link.number));
        if left_in.is_empty() {
            return Err(refuse(conflict(
                "None of these issues is on Claude's list.",
            )));
        }
        kept.shown.issues = left_in;
        let taken_out = taken_out.iter().map(|issue| issue.link.number);
        kept.without.extend(taken_out);
        kept.shown.state = WorkState::On;
        kept.shown.held = None;
        store::set(db, &kept)?;
        out.broadcast::<OnWorkThroughChanged>(&said(&kept));
        Ok(kept.shown)
    });
    let started = started.await?;
    core.work_throughs.changed.notify_one();
    Ok(started)
}

/// Has Claude pick for a run that waits for it, unless it does already. Dropping `picks` ends
/// what was started.
pub(super) fn ensure(core: &Arc<Core>, kept: &Kept, picks: &mut JoinSet<()>) {
    if !kept.is_picking() {
        return;
    }
    let project = &kept.shown.project_id;
    let mut picking = lock(&core.work_throughs.picking);
    if let Some((id, task)) = picking.get(project)
        && *id == kept.pick_id
        && !task.is_finished()
    {
        return;
    }
    let task = picks.spawn(run(core.clone(), kept.clone()));
    let before = picking.insert(project.clone(), (kept.pick_id.clone(), task));
    if let Some((_, task)) = before {
        task.abort();
    }
}

/// Ends the project's picking, and Claude with it.
pub(super) fn call_off(core: &Core, project: &ProjectId) {
    if let Some((_, task)) = lock(&core.work_throughs.picking).remove(project) {
        task.abort();
    }
}

/// Has the next ones picked, for a run without an end that has room for one.
pub(super) async fn next(core: &Core, kept: &Kept) -> anyhow::Result<()> {
    if !kept.picks_on() || kept.is_picking() {
        return Ok(());
    }
    let project = &kept.shown.project_id;
    let pick_at = lock(&core.work_throughs.pick_at).get(project).copied();
    // Once nothing is at work any more, what the last ones filed is looked for before the run ends.
    let last_look = !is_at_work(kept) && kept.shown.held.is_none();
    if pick_at.is_some_and(|at| at > Instant::now()) && !last_look {
        return Ok(());
    }
    let full = plan_is_full(core).await?;
    let picks = full.is_none();
    let id = random_id("")?;
    change(core, project, move |kept| {
        if kept.shown.state != WorkState::On {
            return;
        }
        kept.shown.held = full;
        if picks && let Some(pick) = &mut kept.shown.pick {
            pick.under_way = true;
            kept.pick_id = id;
        }
    })
    .await?;
    if picks {
        core.work_throughs.changed.notify_one();
    }
    Ok(())
}

fn is_at_work(kept: &Kept) -> bool {
    let mut issues = kept.shown.issues.iter();
    issues.any(|issue| is_under_way(issue.state))
}

enum Found {
    Picked(Vec<GithubSummary>, Picks),
    /// There was none to pick among these, and why.
    Nothing(Vec<u32>, &'static str),
    /// Claude was not asked, as GitHub did not answer.
    Unread(String),
    Failed(String),
}

async fn run(core: Arc<Core>, kept: Kept) {
    let project = kept.shown.project_id.clone();
    let id = kept.pick_id.clone();
    let done = count(&kept, WorkIssueState::Done);
    let is_last = !is_at_work(&kept);
    let found = match find(&core, kept).await {
        Ok(Some(found)) => found,
        Ok(None) => return,
        Err(err) => {
            tracing::warn!(project = %project.0, "picking issues failed: {}", err.message);
            Found::Unread(err.message)
        }
    };
    if !matches!(found, Found::Picked(..)) {
        let later = Instant::now() + core.config.work_through.pick_again;
        lock(&core.work_throughs.pick_at).insert(project.clone(), later);
    }
    let written = change(&core, &project, move |kept| {
        if kept.pick_id == id && kept.is_picking() {
            write(kept, found, done, is_last);
        }
    });
    if let Err(err) = written.await {
        tracing::error!("keeping the issues Claude picked failed: {err:#}");
    }
    core.work_throughs.changed.notify_one();
}

/// `None` once the owner has called this picking off, before Claude is asked.
async fn find(core: &Core, kept: Kept) -> Result<Option<Found>, RpcError> {
    let project = core.project(&kept.shown.project_id).await?;
    let low_too = kept.shown.pick.as_ref().is_some_and(|pick| pick.low_too);
    let how_many = kept.shown.pick.as_ref().and_then(|pick| pick.how_many);
    let of_run = kept.shown.issues.iter().map(|issue| issue.link.number);
    let passed_over: HashSet<u32> = of_run.chain(kept.without.iter().copied()).collect();
    let read = github::candidates_to_read(core, &project.id).await?;
    let free = read
        .into_iter()
        .filter(|(issue, _)| issue.session_id.is_none() && !passed_over.contains(&issue.number));
    let (left_out, offered): (Vec<_>, Vec<_>) =
        free.partition(|(issue, _)| !low_too && github::is_low(issue));
    let (from, left_out) = (offered.len() as u32, left_out.len() as u32);
    let id = kept.pick_id.clone();
    let counted = change(core, &project.id, move |kept| {
        if kept.pick_id == id
            && let Some(pick) = &mut kept.shown.pick
        {
            pick.picked_from = Some(from);
            pick.left_out = left_out;
        }
    });
    let now = counted.await.map_err(internal)?;
    if now.is_none_or(|now| now.pick_id != kept.pick_id || !now.is_picking()) {
        return Ok(None);
    }

    let numbers: Vec<u32> = offered.iter().map(|(issue, _)| issue.number).collect();
    if numbers.is_empty() {
        let why = match left_out {
            0 => "No open issue of yours is free",
            _ => "Only rare or low priority issues are free",
        };
        return Ok(Some(Found::Nothing(numbers, why)));
    }
    let none_done_since = count(&kept, WorkIssueState::Done) == kept.passed_with;
    if none_done_since && numbers.iter().all(|number| kept.passed.contains(number)) {
        return Ok(Some(Found::Nothing(numbers, NOT_NOW)));
    }
    let how_many = usize::from(how_many.unwrap_or(NEXT_ONES)).min(offered.len());
    let at_work = kept.shown.issues.iter();
    let ask = PickAsk {
        issues: offered
            .iter()
            .map(|(issue, text)| Offered {
                number: issue.number,
                title: issue.title.clone(),
                labels: issue.labels.iter().map(|it| it.name.clone()).collect(),
                text: text.clone(),
            })
            .collect(),
        how_many,
        under_way: at_work
            .filter(|issue| is_under_way(issue.state))
            .map(|issue| (issue.link.number, issue.link.title.clone()))
            .collect(),
        cwd: PathBuf::from(&project.path),
        model: core.db(|db| prefs::picks(db)).await?.model,
    };
    let picks = match core.config.issue_picker.pick(ask).await {
        Ok(picks) => picks.tidy(&numbers.iter().copied().collect(), how_many),
        Err(err) => return Ok(Some(Found::Failed(err.to_string()))),
    };
    if picks.sessions.is_empty() {
        return Ok(Some(Found::Nothing(numbers, NOT_NOW)));
    }
    let issues = offered.into_iter().map(|(issue, _)| issue).collect();
    Ok(Some(Found::Picked(issues, picks)))
}

/// `done` is how many issues were when this look for more began, and `is_last` that nothing was at
/// work then. After any other look, the end of what was at work can have made room for more.
fn write(kept: &mut Kept, found: Found, done: usize, is_last: bool) {
    let first = kept.shown.state == WorkState::Proposed;
    if let Some(pick) = &mut kept.shown.pick {
        pick.under_way = false;
    }
    match found {
        Found::Picked(issues, picks) => {
            kept.failures = 0;
            kept.passed.clear();
            kept.shown.held = None;
            add(kept, issues, picks);
        }
        Found::Nothing(passed, why) => {
            kept.failures = 0;
            kept.passed = passed;
            kept.passed_with = done;
            kept.shown.held = first.then(|| why.to_owned());
            if !first && is_last {
                kept.shown.state = WorkState::Ended;
            }
        }
        Found::Unread(why) | Found::Failed(why) if first => kept.shown.held = Some(why),
        Found::Unread(why) => kept.shown.held = Some(later(&why)),
        Found::Failed(why) => {
            kept.failures += 1;
            kept.shown.held = Some(later(&why));
            if kept.failures >= MOST_FAILURES {
                kept.shown.held = Some(format!("Could not pick the next ones: {why}"));
                kept.shown.state = WorkState::Stopping;
                settle(kept);
            }
        }
    }
}

fn later(why: &str) -> String {
    format!("Picks the next ones later: {why}")
}

fn add(kept: &mut Kept, mut issues: Vec<GithubSummary>, picks: Picks) {
    let groups = kept.shown.issues.iter().filter_map(|it| it.group.as_ref());
    let last = groups.map(|group| group.number).max().unwrap_or(0);
    for (session, number) in picks.sessions.into_iter().zip(last + 1..) {
        let group = WorkGroup {
            number,
            why: session.why,
        };
        for picked in session.issues {
            let at = issues.iter().position(|it| it.number == picked.number);
            let Some(at) = at else {
                continue;
            };
            kept.shown.issues.push(WorkIssue {
                why: Some(picked.why),
                group: Some(group.clone()),
                ..waiting(issues.swap_remove(at))
            });
        }
    }
}
