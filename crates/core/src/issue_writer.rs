//! Claude writes an issue from the owner's words on the New issue page: the installed `claude` on
//! the owner's own login, in the project's folder with tools that only read. Its answer fills the
//! form; nothing is posted.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_agents::Install;
use feresa_agents::claude::oneshot::{self, OneShot, System};
use feresa_protocol::{
    GithubWriteIssueParams, IssueFile, IssueSoFar, OnIssueSoFar, PRIORITIES, ProjectId, RpcError,
    WrittenIssue,
};
use futures_util::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::oneshot::error::TryRecvError;
use tokio::sync::oneshot::{Receiver, Sender, channel};

use crate::Core;
use crate::events::Conn;
use crate::github;
use crate::issue_rules::{
    CATEGORIES, is_set_by_feresa, issue_rules, matching, reasoned, says_category, titled,
};
use crate::prefs;
use crate::router::{agent_missing, bad_request, blocking, conflict, internal, unavailable};
use crate::store::random_id;

const TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Whatever the chats run at: it understands the owner as well as a higher one, a quarter to two
/// fifths sooner.
const EFFORT: &str = "medium";
const TOOLS: [&str; 3] = ["Read", "Grep", "Glob"];
/// `schema` puts the categories in. The category comes first, so that the form can show it in front
/// of the title while Claude still writes.
const SCHEMA: &str = r#"{"type":"object","properties":{"category":{"type":"string","enum":$categories},"title":{"type":"string"},"body":{"type":"string"},"labels":{"type":"array","items":{"type":"string"}},"priority":{"type":"string","enum":["high","medium","low"]},"why_low":{"type":"string"},"why_rare":{"type":"string"}},"required":["category","title","body","labels","priority","why_low","why_rare"],"additionalProperties":false}"#;
const ASK: &str = concat!(
    "The user, who owns this project, describes a problem in it. Write it up as a GitHub issue: a short title, and a body in GitHub Markdown that says what happens and what should happen instead. Read the project's CLAUDE.md first if there is one, and follow it. Read the project's other files if that helps, and change nothing. Give it a category, which Feresa puts in front of the title, so leave it out there, and a priority. For low, why_rare says what makes it truly rare, or why_low what it waits for; otherwise both are empty. Low without either becomes medium, and Feresa adds the label rare itself.\n",
    issue_rules!()
);
/// After the owner's words. The issue may be public, and the files cannot go with it.
const FILES_ASK: &str = "The user added these files to show the problem. Read every one before you write. They are not attached to the issue, so put what matters in them into words:";
/// Under the data folder; holds a folder for each run that was given files.
const FILES_DIR: &str = "issue-files";
/// The most characters of a file's own name that its copy keeps, from the end.
const LONGEST_NAME: usize = 80;
const STOPPED: &str = "Stopped before Claude finished.";
/// How many runs stopped before they began are remembered.
const STOPPED_EARLY: usize = 64;

pub struct IssueAsk {
    /// The owner's words, sent as the prompt.
    pub text: String,
    /// The project's folder, which Claude may read.
    pub cwd: PathBuf,
    /// The folder with the owner's files, if there are any, which Claude may read too.
    pub files: Option<PathBuf>,
    /// The project's labels, the only ones Claude is offered.
    pub labels: Vec<String>,
    pub model: Option<String>,
}

/// Claude's issue as it answered.
#[derive(Debug, Clone, Deserialize)]
pub struct IssueAnswer {
    /// One of `CATEGORIES`, which goes in front of the title.
    pub category: String,
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
    /// `high`, `medium` or `low`.
    pub priority: String,
    /// What it waits for. Without this and `why_rare`, `low` becomes `medium`.
    #[serde(default)]
    pub why_low: String,
    /// What makes it rare, for the label of that name.
    #[serde(default)]
    pub why_rare: String,
}

/// Hears the title and the body as far as they are written.
pub type SoFar = Box<dyn FnMut(&str, &str) + Send>;

pub trait IssueWriter: Send + Sync {
    /// Once `stop` is ready the run ends, answering `Interrupted`.
    fn write(
        &self,
        ask: IssueAsk,
        so_far: SoFar,
        stop: BoxFuture<'static, ()>,
    ) -> BoxFuture<'static, io::Result<IssueAnswer>>;
}

/// Asks the installed `claude` on the owner's own login.
pub struct ClaudeIssueWriter {
    pub install: Install,
}

impl IssueWriter for ClaudeIssueWriter {
    fn write(
        &self,
        ask: IssueAsk,
        mut so_far: SoFar,
        stop: BoxFuture<'static, ()>,
    ) -> BoxFuture<'static, io::Result<IssueAnswer>> {
        let install = self.install.clone();
        let opts = OneShot {
            model: ask.model,
            effort: Some(EFFORT.into()),
            system: System::Append(system_prompt(&ask.labels)),
            tools: TOOLS.map(String::from).to_vec(),
            cwd: ask.cwd,
            folders: ask.files.into_iter().collect(),
            timeout: TIMEOUT,
        };
        Box::pin(async move {
            let mut heard = |answer: Value| {
                let text = |key: &str| answer[key].as_str().unwrap_or_default();
                so_far(
                    &titled(text("category"), text("title")).unwrap_or_default(),
                    text("body"),
                );
            };
            let answer =
                oneshot::ask_json_live(&install, &ask.text, &opts, &schema(), &mut heard, stop)
                    .await?;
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
        _: SoFar,
        _: BoxFuture<'static, ()>,
    ) -> BoxFuture<'static, io::Result<IssueAnswer>> {
        Box::pin(std::future::ready(Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "this core has no issue writer",
        ))))
    }
}

fn schema() -> String {
    SCHEMA.replace("$categories", &json!(CATEGORIES).to_string())
}

/// What Feresa adds to Claude Code's own system prompt. What decides Feresa's own labels is asked for
/// apart, so those are not among the ones offered.
pub fn system_prompt(labels: &[String]) -> String {
    let labels: Vec<&str> = labels
        .iter()
        .map(String::as_str)
        .filter(|label| !is_set_by_feresa(label))
        .collect();
    if labels.is_empty() {
        format!("{ASK}\nLeave the labels empty.")
    } else {
        format!(
            "{ASK}\nPick labels only from these, or none: {}.",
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

/// The owner's files for one run, deleted when it is over.
struct Files {
    folder: PathBuf,
    paths: Vec<PathBuf>,
}

impl Files {
    fn write(folder: PathBuf, files: Vec<IssueFile>) -> Result<Self, RpcError> {
        let mut kept = Files {
            folder,
            paths: Vec::new(),
        };
        let failed = |err: io::Error| internal(anyhow::anyhow!("keeping a file for Claude: {err}"));
        fs::create_dir_all(&kept.folder).map_err(failed)?;
        for (at, file) in files.into_iter().enumerate() {
            let bytes = BASE64
                .decode(&file.data_base64)
                .map_err(|_| bad_request("A file is not valid base64."))?;
            let path = kept.folder.join(copy_name(at + 1, &file.name));
            fs::write(&path, bytes).map_err(failed)?;
            kept.paths.push(path);
        }
        Ok(kept)
    }

    fn ask(&self) -> String {
        let paths: Vec<String> = self
            .paths
            .iter()
            .map(|path| format!("- {}", path.display()))
            .collect();
        format!("{FILES_ASK}\n{}", paths.join("\n"))
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        if let Err(err) = fs::remove_dir_all(&self.folder) {
            tracing::warn!("cannot delete {}: {err}", self.folder.display());
        }
    }
}

/// A name Windows takes, whatever the window sent. The number keeps two files of one name apart
/// and makes no copy a `CLAUDE.md` or a `CON`.
fn copy_name(number: usize, name: &str) -> String {
    let safe: Vec<char> = name
        .chars()
        .map(|c| match c {
            '.' | '-' | '_' | ' ' | '(' | ')' => c,
            c if c.is_alphanumeric() => c,
            _ => '_',
        })
        .collect();
    let end: String = safe[safe.len().saturating_sub(LONGEST_NAME)..]
        .iter()
        .collect();
    let named = format!("{number}-{end}");
    named.trim_end_matches(['.', ' ']).to_owned()
}

/// Deletes what a core that did not end by itself left of the owner's files.
pub(crate) fn delete_left_files(data_dir: &Path) {
    let folder = data_dir.join(FILES_DIR);
    match fs::remove_dir_all(&folder) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => {
            tracing::warn!("cannot delete {}: {err}", folder.display());
        }
        _ => {}
    }
}

pub(crate) async fn write(
    core: &Core,
    conn: &Conn,
    params: GithubWriteIssueParams,
) -> Result<WrittenIssue, RpcError> {
    let text = params.text.trim();
    if text.is_empty() && params.files.is_empty() {
        return Err(bad_request("Describe the problem first."));
    }
    // Begun before any await, so a stop that comes while the project is looked up finds it.
    let (_run, mut stopped) = core.issue_runs.begin(&params.project_id, &params.run);
    let project = github::project_of(core, &params.project_id).await?;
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
    let files = if params.files.is_empty() {
        None
    } else {
        let folder = core
            .config
            .data_dir
            .join(FILES_DIR)
            .join(random_id("").map_err(internal)?);
        Some(blocking(move || Files::write(folder, params.files)).await??)
    };
    if !matches!(stopped.try_recv(), Err(TryRecvError::Empty)) {
        return Err(conflict(STOPPED));
    }
    let ask = IssueAsk {
        text: match &files {
            Some(files) => format!("{text}\n\n{}", files.ask()).trim_start().to_owned(),
            None => text.to_owned(),
        },
        cwd: PathBuf::from(&project.path),
        files: files.as_ref().map(|files| files.folder.clone()),
        labels: labels.clone(),
        model: picks.model,
    };
    let stop = Box::pin(async move {
        let _ = stopped.await;
    });
    let (conn, run) = (conn.clone(), params.run.clone());
    let so_far = Box::new(move |title: &str, body: &str| {
        conn.send::<OnIssueSoFar>(&IssueSoFar {
            run: run.clone(),
            title: title.to_owned(),
            body: body.to_owned(),
        });
    });
    let written = core
        .config
        .issue_writer
        .write(ask, so_far, stop)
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

/// The issue with its category in front of the title, that category's label, only
/// the project's own other labels, in the project's spelling, one priority, and `rare` with its
/// reason. A project without one of these labels gets it all the same.
fn tidy(issue: IssueAnswer, labels: &[String]) -> Result<WrittenIssue, RpcError> {
    let title = titled(&issue.category, &issue.title)
        .ok_or_else(|| unavailable("Claude's answer had no title or no category."))?;
    let priority = format!("priority: {}", issue.priority.trim());
    let priority = PRIORITIES
        .into_iter()
        .find(|known| known.eq_ignore_ascii_case(&priority))
        .ok_or_else(|| unavailable("Claude's answer had no priority."))?;
    let why_rare = (priority == PRIORITIES[2]).then_some(issue.why_rare.as_str());
    let last = reasoned(vec![priority.to_owned()], Some(&issue.why_low), why_rare)
        .unwrap_or_else(|_| vec![PRIORITIES[1].to_owned()]);
    let own: Vec<String> = labels
        .iter()
        .filter(|label| says_category(label))
        .cloned()
        .collect();
    let mut kept = matching(&title, own);
    for wanted in &issue.labels {
        if let Some(label) = labels
            .iter()
            .find(|l| l.eq_ignore_ascii_case(wanted.trim()))
            && !is_set_by_feresa(label)
            && !kept.contains(label)
        {
            kept.push(label.clone());
        }
    }
    for given in last {
        let own = labels.iter().find(|l| l.eq_ignore_ascii_case(&given));
        kept.push(own.cloned().unwrap_or(given));
    }
    Ok(WrittenIssue {
        title,
        body: issue.body,
        labels: kept,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    fn issue(title: &str, labels: &[&str]) -> IssueAnswer {
        IssueAnswer {
            category: "BUG".into(),
            title: title.into(),
            body: "It crashes.".into(),
            labels: names(labels),
            priority: "low".into(),
            why_low: "Waits for #5.".into(),
            why_rare: String::new(),
        }
    }

    #[test]
    fn the_prompt_offers_the_projects_labels_or_none() {
        let prompt = system_prompt(&names(&["ui", "good first issue"]));
        assert!(prompt.starts_with(ASK), "{prompt}");
        assert!(
            prompt.ends_with("\nPick labels only from these, or none: ui, good first issue."),
            "{prompt}"
        );
        assert!(system_prompt(&[]).ends_with("\nLeave the labels empty."));
        let prompt = system_prompt(&names(&[
            "Priority: high",
            "Bug",
            "enhancement",
            "rare",
            "ui",
        ]));
        assert!(prompt.ends_with(" or none: ui."), "{prompt}");
    }

    #[test]
    fn the_answer_is_asked_for_with_its_category_first() {
        let schema = schema();
        let read: Value = serde_json::from_str(&schema).unwrap();
        assert_eq!(read["properties"]["category"]["enum"], json!(CATEGORIES));
        assert!(schema.find("\"category\"") < schema.find("\"title\""));
    }

    #[test]
    fn only_the_projects_labels_stay_in_its_spelling_once() {
        let tidied = tidy(
            issue("  Crash on start ", &["Bug", "made-up", "bug", " ui "]),
            &names(&["bug", "ui", "docs"]),
        )
        .unwrap();
        assert_eq!(tidied.title, "[BUG] Crash on start");
        assert_eq!(tidied.labels, ["bug", "ui", "priority: low"]);
    }

    #[test]
    fn an_issue_has_exactly_one_priority_whatever_its_labels_say() {
        let project = names(&["bug", "priority: high", "Priority: Low"]);
        let labels = ["priority: high", "bug", "priority: low"];
        let tidied = tidy(issue("Crash", &labels), &project).unwrap();
        assert_eq!(tidied.labels, ["bug", "Priority: Low"]);

        let others = names(&["Bug", "design", "enhancement", "ui"]);
        let tidied = tidy(issue("Crash", &["design", "enhancement", "ui"]), &others).unwrap();
        assert_eq!(tidied.labels, ["Bug", "ui", "priority: low"]);

        let mut unreasoned = issue("Crash", &labels);
        unreasoned.why_low = " ".into();
        let tidied = tidy(unreasoned, &project).unwrap();
        assert_eq!(tidied.labels, ["bug", "priority: medium"]);

        let mut rare = issue("Crash", &["Rare"]);
        let tidied = tidy(rare.clone(), &names(&["bug", "Rare"])).unwrap();
        assert_eq!(tidied.labels, ["bug", "priority: low"]);
        rare.why_rare = "Only on a full disk.".into();
        let tidied = tidy(rare.clone(), &names(&["bug", "Rare"])).unwrap();
        assert_eq!(tidied.labels, ["bug", "priority: low", "Rare"]);
        rare.priority = "high".into();
        let tidied = tidy(rare, &project).unwrap();
        assert_eq!(tidied.labels, ["bug", "priority: high"]);

        for priority in ["", "urgent"] {
            let mut without = issue("Crash", &labels);
            without.priority = priority.into();
            let err = tidy(without, &project).unwrap_err();
            assert_eq!(err.message, "Claude's answer had no priority.");
        }
    }

    #[test]
    fn a_copy_stays_in_its_folder_and_keeps_its_extension() {
        assert_eq!(copy_name(1, "Bild ä.png"), "1-Bild ä.png");
        assert_eq!(copy_name(2, r"..\..\C:/x.txt"), "2-.._.._C__x.txt");
        assert_eq!(copy_name(3, "ends. . "), "3-ends");
        assert_eq!(copy_name(4, ""), "4-");
        let long = copy_name(5, &format!("{}.png", "é".repeat(300)));
        assert!(long.ends_with("é.png") && long.chars().count() == 82);
    }

    #[test]
    fn an_issue_without_a_title_or_a_category_is_refused() {
        let mut odd = issue("Crash", &[]);
        odd.category = "CRASH".into();
        for answer in [issue("  ", &[]), odd] {
            let err = tidy(answer, &[]).unwrap_err();
            assert_eq!(err.message, "Claude's answer had no title or no category.");
        }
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
