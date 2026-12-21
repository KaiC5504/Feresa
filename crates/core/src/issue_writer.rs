//! Claude writes an issue from the owner's words on the New issue page: the installed `claude` on
//! the owner's own login, in the project's folder with tools that only read. Its answer fills the
//! form; nothing is posted.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, VecDeque};
use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use feresa_agents::Install;
use feresa_agents::claude::oneshot::{self, OneShot, System};
use feresa_protocol::{GithubWriteIssueParams, ProjectId, RpcError, WrittenIssue};
use futures_util::future::BoxFuture;
use tokio::sync::oneshot::error::TryRecvError;
use tokio::sync::oneshot::{Receiver, Sender, channel};

use crate::Core;
use crate::github;
use crate::prefs;
use crate::router::{agent_missing, bad_request, conflict, internal, unavailable};

const TIMEOUT: Duration = Duration::from_secs(5 * 60);
const TOOLS: [&str; 3] = ["Read", "Grep", "Glob"];
const SCHEMA: &str = r#"{"type":"object","properties":{"title":{"type":"string"},"body":{"type":"string"},"labels":{"type":"array","items":{"type":"string"}}},"required":["title","body","labels"],"additionalProperties":false}"#;
const ASK: &str = "The user describes a problem in this project. Write it up as a GitHub issue: a short title, and a body in GitHub Markdown that says what happens and what should happen instead. Read the project's CLAUDE.md first if there is one, and follow it. Read the project's other files if that helps, and change nothing.";
const STOPPED: &str = "Stopped before Claude finished.";
/// How many runs stopped before they began are remembered.
const STOPPED_EARLY: usize = 64;

pub struct IssueAsk {
    /// The owner's words, sent as the prompt.
    pub text: String,
    /// The project's folder, which Claude may read.
    pub cwd: PathBuf,
    /// The project's labels, the only ones Claude is offered.
    pub labels: Vec<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

pub trait IssueWriter: Send + Sync {
    /// Claude's issue as it answered. Once `stop` is ready the run ends, answering `Interrupted`.
    fn write(
        &self,
        ask: IssueAsk,
        stop: BoxFuture<'static, ()>,
    ) -> BoxFuture<'static, io::Result<WrittenIssue>>;
}

/// Asks the installed `claude` on the owner's own login.
pub struct ClaudeIssueWriter {
    pub install: Install,
}

impl IssueWriter for ClaudeIssueWriter {
    fn write(
        &self,
        ask: IssueAsk,
        stop: BoxFuture<'static, ()>,
    ) -> BoxFuture<'static, io::Result<WrittenIssue>> {
        let install = self.install.clone();
        let opts = OneShot {
            model: ask.model,
            effort: ask.effort,
            system: System::Append(system_prompt(&ask.labels)),
            tools: TOOLS.map(String::from).to_vec(),
            cwd: ask.cwd,
            timeout: TIMEOUT,
        };
        Box::pin(async move {
            let answer = oneshot::ask_json(&install, &ask.text, &opts, SCHEMA, stop).await?;
            serde_json::from_value(answer)
                .map_err(|_| io::Error::other("Claude's answer was not an issue."))
        })
    }
}

/// Refuses at once; the default, for a core that found no Claude Code.
pub struct NoIssueWriter;

impl IssueWriter for NoIssueWriter {
    fn write(
        &self,
        _: IssueAsk,
        _: BoxFuture<'static, ()>,
    ) -> BoxFuture<'static, io::Result<WrittenIssue>> {
        Box::pin(std::future::ready(Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this core has no issue writer",
        ))))
    }
}

/// What Feresa adds to Claude Code's own system prompt.
pub fn system_prompt(labels: &[String]) -> String {
    if labels.is_empty() {
        format!("{ASK} Leave the labels empty.")
    } else {
        format!(
            "{ASK} Pick labels only from these, or none: {}.",
            labels.join(", ")
        )
    }
}

/// The runs going on, at most one per project, each known by the window's name for it.
#[derive(Default)]
pub(crate) struct Runs {
    state: Mutex<RunsState>,
}

#[derive(Default)]
struct RunsState {
    next: u64,
    running: HashMap<ProjectId, Running>,
    /// Runs stopped before they began, oldest first.
    stopped_early: VecDeque<String>,
    closed: bool,
}

struct Running {
    id: u64,
    run: String,
    stop: Sender<()>,
}

impl Runs {
    /// Starts the project's run, stopping the one it already has. The run counts as going on
    /// until the guard is dropped. The receiver hears when it is stopped, and at once when it
    /// was stopped before it began or after `close`.
    fn begin(&self, project: &ProjectId, run: &str) -> (Run<'_>, Receiver<()>) {
        let (stop, stopped) = channel();
        let mut state = lock(&self.state);
        state.next += 1;
        let id = state.next;
        let early = state.stopped_early.iter().position(|name| name == run);
        if let Some(at) = early {
            state.stopped_early.remove(at);
        }
        if state.closed || early.is_some() {
            let _ = stop.send(());
        } else {
            let running = Running {
                id,
                run: run.to_owned(),
                stop,
            };
            if let Some(old) = state.running.insert(project.clone(), running) {
                let _ = old.stop.send(());
            }
        }
        drop(state);
        let guard = Run {
            runs: self,
            project: project.clone(),
            id,
        };
        (guard, stopped)
    }

    /// Stops the project's run named `run`, or that run as it begins.
    pub(crate) fn stop(&self, project: &ProjectId, run: &str) {
        let mut state = lock(&self.state);
        match state.running.entry(project.clone()) {
            Entry::Occupied(running) if running.get().run == run => {
                let _ = running.remove().stop.send(());
            }
            _ => {
                if state.stopped_early.len() == STOPPED_EARLY {
                    state.stopped_early.pop_front();
                }
                state.stopped_early.push_back(run.to_owned());
            }
        }
    }

    /// Stops every run and every one started from now on. A stopping core waits for its
    /// requests to finish, and a run would otherwise hold it for minutes.
    pub(crate) fn close(&self) {
        let mut state = lock(&self.state);
        state.closed = true;
        for (_, running) in state.running.drain() {
            let _ = running.stop.send(());
        }
    }
}

struct Run<'a> {
    runs: &'a Runs,
    project: ProjectId,
    id: u64,
}

impl Drop for Run<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.runs.state);
        if let Entry::Occupied(running) = state.running.entry(self.project.clone())
            && running.get().id == self.id
        {
            running.remove();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) async fn write(
    core: &Core,
    params: GithubWriteIssueParams,
) -> Result<WrittenIssue, RpcError> {
    let text = params.text.trim();
    if text.is_empty() {
        return Err(bad_request("Describe the problem first."));
    }
    // Begun before any await, so a stop that comes while the project is looked up finds it.
    let (_run, mut stopped) = core.issue_runs.begin(&params.project_id, &params.run);
    let (project, _) = github::repo_of(core, &params.project_id).await?;
    let labels: Vec<String> = match github::meta(core, &project.id).await {
        Ok(meta) => meta.labels.into_iter().map(|label| label.name).collect(),
        Err(err) => {
            tracing::info!(project = %project.id.0, "writing an issue with no labels: {}", err.message);
            Vec::new()
        }
    };
    let picks = core
        .store
        .call(|db| prefs::picks(db))
        .await
        .map_err(internal)?;
    if !matches!(stopped.try_recv(), Err(TryRecvError::Empty)) {
        return Err(conflict(STOPPED));
    }
    let ask = IssueAsk {
        text: text.to_owned(),
        cwd: PathBuf::from(&project.path),
        labels: labels.clone(),
        model: picks.model,
        effort: picks.effort,
    };
    let stop = Box::pin(async move {
        let _ = stopped.await;
    });
    let written = core
        .config
        .issue_writer
        .write(ask, stop)
        .await
        .map_err(failed)?;
    tidy(written, &labels)
}

fn failed(err: io::Error) -> RpcError {
    match err.kind() {
        io::ErrorKind::Interrupted => conflict(STOPPED),
        io::ErrorKind::TimedOut => unavailable(format!(
            "Claude did not finish within {} minutes.",
            TIMEOUT.as_secs() / 60
        )),
        io::ErrorKind::PermissionDenied => unavailable(format!("{err}, so Feresa stopped it.")),
        io::ErrorKind::Unsupported => agent_missing(
            "Claude Code is not installed, or Feresa did not find it when it started.",
        ),
        _ => unavailable(err.to_string()),
    }
}

/// The issue with a trimmed title and only the project's own labels, in the project's spelling.
fn tidy(mut issue: WrittenIssue, labels: &[String]) -> Result<WrittenIssue, RpcError> {
    issue.title = issue.title.trim().to_owned();
    if issue.title.is_empty() {
        return Err(unavailable("Claude's answer had no title."));
    }
    let mut kept: Vec<String> = Vec::new();
    for wanted in &issue.labels {
        if let Some(label) = labels
            .iter()
            .find(|l| l.eq_ignore_ascii_case(wanted.trim()))
            && !kept.contains(label)
        {
            kept.push(label.clone());
        }
    }
    issue.labels = kept;
    Ok(issue)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    fn issue(title: &str, labels: &[&str]) -> WrittenIssue {
        WrittenIssue {
            title: title.into(),
            body: "It crashes.".into(),
            labels: names(labels),
        }
    }

    #[test]
    fn the_prompt_offers_the_projects_labels_or_none() {
        let prompt = system_prompt(&names(&["bug", "good first issue"]));
        assert!(prompt.starts_with(ASK), "{prompt}");
        assert!(
            prompt.ends_with(" Pick labels only from these, or none: bug, good first issue."),
            "{prompt}"
        );
        assert!(system_prompt(&[]).ends_with(" Leave the labels empty."));
    }

    #[test]
    fn only_the_projects_labels_stay_in_its_spelling_once() {
        let tidied = tidy(
            issue("  Crash on start ", &["Bug", "made-up", "bug", " ui "]),
            &names(&["bug", "ui", "docs"]),
        )
        .unwrap();
        assert_eq!(tidied.title, "Crash on start");
        assert_eq!(tidied.labels, ["bug", "ui"]);
    }

    #[test]
    fn an_issue_without_a_title_is_refused() {
        let err = tidy(issue("  ", &[]), &[]).unwrap_err();
        assert_eq!(err.message, "Claude's answer had no title.");
    }

    fn running(runs: &Runs) -> Vec<String> {
        lock(&runs.state)
            .running
            .values()
            .map(|running| running.run.clone())
            .collect()
    }

    #[test]
    fn a_second_run_stops_the_first_and_only_its_own_end_clears_it() {
        let runs = Runs::default();
        let project = ProjectId("p".into());
        let (first, mut first_stopped) = runs.begin(&project, "a");
        let (second, mut second_stopped) = runs.begin(&project, "b");
        assert_eq!(first_stopped.try_recv(), Ok(()));
        drop(first);
        assert_eq!(running(&runs), ["b"]);
        assert_eq!(second_stopped.try_recv(), Err(TryRecvError::Empty));

        runs.stop(&project, "b");
        assert_eq!(second_stopped.try_recv(), Ok(()));
        assert!(running(&runs).is_empty());
        drop(second);
    }

    #[test]
    fn a_stop_ends_only_the_run_it_names() {
        let runs = Runs::default();
        let project = ProjectId("p".into());
        let (_run, mut stopped) = runs.begin(&project, "b");
        runs.stop(&project, "a");
        runs.stop(&ProjectId("q".into()), "b");
        assert_eq!(stopped.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(running(&runs), ["b"]);
    }

    #[test]
    fn a_run_stopped_before_it_began_stops_as_it_begins_and_leaves_the_project_be() {
        let runs = Runs::default();
        let project = ProjectId("p".into());
        let (_other, mut other_stopped) = runs.begin(&project, "a");
        runs.stop(&project, "b");
        let (_late, mut late) = runs.begin(&project, "b");
        assert_eq!(late.try_recv(), Ok(()));
        assert_eq!(other_stopped.try_recv(), Err(TryRecvError::Empty));
        assert_eq!(running(&runs), ["a"]);

        // Remembered once: the name is free again after.
        let (_again, mut again) = runs.begin(&ProjectId("q".into()), "b");
        assert_eq!(again.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn only_the_latest_early_stops_are_remembered() {
        let runs = Runs::default();
        let project = ProjectId("p".into());
        for n in 0..=STOPPED_EARLY {
            runs.stop(&project, &n.to_string());
        }
        let (_first, mut first) = runs.begin(&ProjectId("q".into()), "0");
        assert_eq!(first.try_recv(), Err(TryRecvError::Empty));
        let (_last, mut last) = runs.begin(&project, &STOPPED_EARLY.to_string());
        assert_eq!(last.try_recv(), Ok(()));
    }

    #[test]
    fn closing_stops_every_run_and_any_started_after() {
        let runs = Runs::default();
        let (_running, mut stopped) = runs.begin(&ProjectId("p".into()), "a");
        runs.close();
        assert_eq!(stopped.try_recv(), Ok(()));
        let (_late, mut late) = runs.begin(&ProjectId("q".into()), "b");
        assert_eq!(late.try_recv(), Ok(()));
        assert!(running(&runs).is_empty());
    }
}
