//! GitHub through the installed `gh`: GraphQL to read, REST to write, so Feresa never holds a
//! token of its own.

mod by_priority;
mod changes;
mod gh;
pub(crate) mod images;
mod landing;
mod links;
mod parse;
mod queries;
mod remembered;
mod timeline;
mod writes;

use std::path::Path;
use std::time::Duration;

use feresa_protocol::FileChange;
use feresa_protocol::{
    FileDiff, GhState, GithubCounts, GithubIssue, GithubItemParams, GithubKind, GithubLink,
    GithubListParams, GithubMeta, GithubPage, GithubPull, GithubPullChecks, GithubRepo,
    GithubStatus, GithubSummary, PRIORITIES, ProjectId, RpcError, Session,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(crate) use self::changes::{change, relink, retitle, unchanged_since};
pub use self::gh::{FakeGh, GhCall, GhError, GhOutput, GhRunner, SystemGh};
pub use self::images::Images;
pub(crate) use self::landing::{PullNow, merge, pull_now, workflow_runs};
pub use self::links::link_session_pull;
pub(crate) use self::links::{
    PullLookups, link_listed_pulls, link_session_pull_or_log, session_pull_now,
};
pub(crate) use self::parse::Written;
pub(crate) use self::parse::closed_words;
use self::remembered::Key;
use self::timeline::with_newest;
pub(crate) use self::writes::{
    CREATE_PR_MAX, can_write, change_issue, no_original, pull_head, uncommitted,
};
pub use self::writes::{comment, create_issue, create_pr, pr_preview, set_state};
use crate::Core;
use crate::issue_rules::{LOW, RARE};
use crate::local_issues::{self, is_local};
use crate::outside::{self, RowTexts};
use crate::router::{conflict, github_unavailable, internal, not_found, unavailable};
use crate::store::sessions;

const GH_LIMIT: Duration = Duration::from_secs(30);
const MISSING: &str = "gh is not installed. Install it with winget install GitHub.cli.";
const SIGNED_OUT: &str = "gh is signed out. Run gh auth login.";
pub(crate) const NO_REMOTE: &str = "This project has no GitHub remote.";
const NOTHING_KEPT: &str = "Feresa has kept no copy of this yet.";
/// What `gh` exits with when it needs a login.
const AUTH_NEEDED: i32 = 4;
/// Asks REST for GitHub's rendered HTML beside the Markdown.
const FULL_JSON: &str = "Accept: application/vnd.github.full+json";

/// Runs `gh` through the core's runner within the time limit, whatever the runner.
async fn timed(
    core: &Core,
    args: Vec<String>,
    stdin: Option<Vec<u8>>,
) -> Result<GhOutput, GhError> {
    match tokio::time::timeout(GH_LIMIT, core.config.gh.run(args, stdin)).await {
        Ok(result) => result,
        Err(_) => Err(GhError::TimedOut),
    }
}

/// What `gh` printed, when it succeeded.
async fn run(core: &Core, args: Vec<String>, stdin: Option<Vec<u8>>) -> Result<Vec<u8>, RpcError> {
    let output = timed(core, args, stdin)
        .await
        .map_err(|err| github_unavailable(err.to_string()))?;
    if output.status == 0 {
        Ok(output.stdout)
    } else {
        Err(failed(&output))
    }
}

fn failed(output: &GhOutput) -> RpcError {
    let stderr = String::from_utf8_lossy(&output.stderr);
    if output.status == AUTH_NEEDED || stderr.contains("gh auth login") {
        return github_unavailable(SIGNED_OUT);
    }
    let body: Option<Value> = serde_json::from_slice(&output.stdout).ok();
    let errors = body
        .as_ref()
        .and_then(|body| body["errors"].as_array())
        .cloned()
        .unwrap_or_default();
    // gh may print hints before or after its error, indented under a `hint:` line.
    let line = stderr
        .lines()
        .map(str::trim_end)
        .find(|line| {
            !line.is_empty() && !line.starts_with("hint:") && !line.starts_with(char::is_whitespace)
        })
        .unwrap_or("gh failed.");
    let line = line.strip_prefix("gh: ").unwrap_or(line);
    let line = line.strip_prefix("GraphQL: ").unwrap_or(line);
    let mut message = format!("GitHub said: {line}");
    // REST keeps its reasons in the body gh prints, such as an existing pull request.
    for reason in errors.iter().filter_map(|error| error["message"].as_str()) {
        if !message.contains(reason) {
            message.push(' ');
            message.push_str(reason);
        }
    }
    let not_there =
        stderr.contains("(HTTP 404)") || errors.iter().any(|error| error["type"] == "NOT_FOUND");
    if not_there {
        not_found(message)
    } else if stderr.contains("(HTTP 422)") {
        conflict(message)
    } else {
        unavailable(message)
    }
}

fn unreadable(err: anyhow::Error) -> RpcError {
    internal(err.context("reading GitHub's answer"))
}

/// The GitHub repository the project's `origin` points at.
async fn repo_of(core: &Core, id: &ProjectId) -> Result<GithubRepo, RpcError> {
    let repo = core.project(id).await?.github;
    repo.ok_or_else(|| github_unavailable(NO_REMOTE))
}

/// Runs a GraphQL query and returns its `data`. Text variables go as raw fields (`-f`), so a
/// value starting with `@` is never read as a file name; the others are typed (`-F`).
pub(crate) async fn gql(core: &Core, query: &str, vars: Value) -> Result<Value, RpcError> {
    gql_saying(core, query, vars, None).await
}

/// The same with `body` as the variable of that name, on stdin: a text can be longer than Windows
/// lets a command line be.
async fn gql_saying(
    core: &Core,
    query: &str,
    vars: Value,
    body: Option<&str>,
) -> Result<Value, RpcError> {
    let mut args = vec![
        "api".to_owned(),
        "graphql".to_owned(),
        "-f".to_owned(),
        format!("query={query}"),
    ];
    if let Value::Object(vars) = vars {
        for (name, value) in vars {
            match value {
                Value::Null => {}
                Value::String(text) => args.extend(["-f".to_owned(), format!("{name}={text}")]),
                other => args.extend(["-F".to_owned(), format!("{name}={other}")]),
            }
        }
    }
    if body.is_some() {
        args.extend(["-F".to_owned(), "body=@-".to_owned()]);
    }
    let stdin = body.map(|body| body.as_bytes().to_vec());
    let stdout = run(core, args, stdin).await?;
    let mut answer: Value =
        serde_json::from_slice(&stdout).map_err(|err| unreadable(anyhow::Error::new(err)))?;
    Ok(answer["data"].take())
}

/// Calls GitHub's REST API with `body` as JSON on stdin; `Null` when GitHub answers nothing.
pub(crate) async fn rest(
    core: &Core,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<Value, RpcError> {
    let mut args: Vec<String> = ["api", "--method", method, "-H", FULL_JSON, path]
        .map(str::to_owned)
        .into();
    let stdin = body.map(|body| {
        args.extend(["--input".to_owned(), "-".to_owned()]);
        body.to_string().into_bytes()
    });
    let stdout = run(core, args, stdin).await?;
    if stdout.iter().all(u8::is_ascii_whitespace) {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&stdout).map_err(|err| unreadable(anyhow::Error::new(err)))
}

/// Whether pushes to the repository can start anything on GitHub.
pub(crate) fn has_workflows(folder: &Path) -> bool {
    std::fs::read_dir(folder.join(".github/workflows"))
        .is_ok_and(|mut files| files.next().is_some())
}

fn repo_vars(repo: &GithubRepo) -> Value {
    json!({ "owner": repo.owner, "name": repo.repo })
}

fn item_vars(repo: &GithubRepo, number: u32) -> Value {
    json!({ "owner": repo.owner, "name": repo.repo, "number": number })
}

fn missing_item(kind: GithubKind, number: u32) -> RpcError {
    not_found(match kind {
        GithubKind::Issue => format!("There is no issue #{number}."),
        GithubKind::Pull => format!("There is no pull request #{number}."),
    })
}

pub async fn status(core: &Core) -> Result<GithubStatus, RpcError> {
    let args = ["auth", "status", "--hostname", "github.com"]
        .map(str::to_owned)
        .into();
    match timed(core, args, None).await {
        Err(GhError::Missing) => Ok(GithubStatus {
            state: GhState::Missing,
            login: None,
            message: Some(MISSING.to_owned()),
        }),
        Err(err) => Err(github_unavailable(err.to_string())),
        Ok(output) if output.status == 0 => {
            // Which stream gh writes this to has changed between versions.
            let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&output.stderr));
            Ok(GithubStatus {
                state: GhState::Ready,
                login: parse::signed_in_login(&text),
                message: None,
            })
        }
        Ok(_) => Ok(GithubStatus {
            state: GhState::SignedOut,
            login: None,
            message: Some(SIGNED_OUT.to_owned()),
        }),
    }
}

pub async fn counts(core: &Core, project_id: &ProjectId) -> Result<GithubCounts, RpcError> {
    local_issues::look_for_remote(core, project_id).await?;
    let Some(repo) = core.project(project_id).await?.github else {
        return local_issues::counts(core, project_id).await;
    };
    let data = gql(core, queries::COUNTS, repo_vars(&repo)).await?;
    parse::counts(data).map_err(unreadable)
}

pub async fn meta(core: &Core, project_id: &ProjectId) -> Result<GithubMeta, RpcError> {
    let Some(repo) = core.project(project_id).await?.github else {
        return local_issues::meta(core, project_id).await;
    };
    let data = gql(core, queries::META, repo_vars(&repo)).await?;
    parse::meta(data).map_err(unreadable)
}

/// The search GitHub runs for a list: the repository, the kind and state, the owner's own
/// words and qualifiers, newest first unless they name a sort of their own.
fn search(repo: &GithubRepo, kind: GithubKind, closed: bool, query: &str) -> String {
    let kind = match kind {
        GithubKind::Issue => "issue",
        GithubKind::Pull => "pr",
    };
    let state = if closed { "closed" } else { "open" };
    let mut search = format!("repo:{}/{} is:{kind} is:{state}", repo.owner, repo.repo);
    let query = query.split_whitespace().collect::<Vec<_>>().join(" ");
    if !query.is_empty() {
        search.push(' ');
        search.push_str(&query);
    }
    if !query.split(' ').any(|word| word.starts_with("sort:")) {
        search.push_str(" sort:created-desc");
    }
    search
}

/// The kept copy when `cached` asks for it, or `None` to ask GitHub.
async fn kept<T: DeserializeOwned + Send + 'static>(
    core: &Core,
    cached: Option<bool>,
    key: Option<Key<'_>>,
) -> Result<Option<T>, RpcError> {
    if cached != Some(true) {
        return Ok(None);
    }
    let Some(key) = key else {
        return Err(not_found(NOTHING_KEPT));
    };
    match remembered::read(core, key).await {
        Some(value) => Ok(Some(value)),
        None => Err(not_found(NOTHING_KEPT)),
    }
}

/// A list's page as it is kept, with what others wrote in its items: whether an agent may read that
/// is worked out each time, as the owner can allow it meanwhile.
#[derive(Serialize, Deserialize)]
struct KeptPage {
    #[serde(flatten)]
    page: GithubPage,
    #[serde(default)]
    texts: Vec<RowTexts>,
}

pub async fn list(core: &Core, params: &GithubListParams) -> Result<GithubPage, RpcError> {
    let Some(repo) = core.project(&params.project_id).await?.github else {
        return local_issues::list(core, params).await;
    };
    let by_priority = params.priority_first == Some(true);
    let first_page = params.cursor.is_none() && params.query.trim().is_empty() && !by_priority;
    let key = || {
        first_page.then_some(Key::List {
            project: &params.project_id,
            kind: params.kind,
            closed: params.closed,
        })
    };
    let KeptPage { mut page, texts } = match kept(core, params.cached, key()).await? {
        Some(page) => page,
        None if by_priority => by_priority::page(core, &repo, params).await?,
        None => {
            let vars = json!({
                "q": search(&repo, params.kind, params.closed, &params.query),
                "after": params.cursor,
            });
            let data = gql(core, queries::LIST, vars).await?;
            let page = parse::page(data).map_err(unreadable)?;
            if let Some(key) = key() {
                remembered::write(core, key, &page).await;
            }
            page
        }
    };
    // Sessions are the core's own, so a kept copy is marked as freshly as a new one.
    mark_sessions(core, &params.project_id, &mut page.items).await?;
    outside::mark_rows(core, &repo, &mut page.items, &texts).await?;
    Ok(page)
}

/// Pages of 100 open issues read for Claude to take from.
const CANDIDATE_PAGES: usize = 10;

/// The open issues Claude may take by itself, in the order it would: by priority, then bugs
/// first, then the oldest.
pub(crate) async fn candidates(
    core: &Core,
    project_id: &ProjectId,
) -> Result<Vec<GithubSummary>, RpcError> {
    let repo = repo_of(core, project_id).await?;
    let found = read_candidates(core, &repo, false).await?;
    let mut issues: Vec<_> = found.into_iter().map(|it| it.summary).collect();
    mark_sessions(core, project_id, &mut issues).await?;
    Ok(issues)
}

/// The same with what each says, but for those that wait until the owner lets agents read them.
pub(crate) async fn candidates_to_read(
    core: &Core,
    project_id: &ProjectId,
) -> Result<Vec<(GithubSummary, String)>, RpcError> {
    let repo = repo_of(core, project_id).await?;
    let found = read_candidates(core, &repo, true).await?;
    let (mut issues, mut bodies, mut texts) = (Vec::new(), Vec::new(), Vec::new());
    for one in found {
        issues.push(one.summary);
        bodies.push(one.body);
        texts.extend(one.texts);
    }
    mark_sessions(core, project_id, &mut issues).await?;
    outside::mark_rows(core, &repo, &mut issues, &texts).await?;
    let both = issues.into_iter().zip(bodies);
    Ok(both.filter(|(it, _)| it.outside.is_none()).collect())
}

async fn read_candidates(
    core: &Core,
    repo: &GithubRepo,
    texts: bool,
) -> Result<Vec<parse::Candidate>, RpcError> {
    let mut issues = Vec::new();
    let mut after = None;
    for _ in 0..CANDIDATE_PAGES {
        let mut vars = repo_vars(repo);
        vars["after"] = json!(after);
        vars["texts"] = json!(texts);
        let data = gql(core, queries::CANDIDATES, vars).await?;
        let (more, next) = parse::candidates(data).map_err(unreadable)?;
        issues.extend(more);
        after = next;
        if after.is_none() {
            break;
        }
    }
    issues.sort_by_key(|it| (rank(&it.summary), it.summary.number));
    Ok(issues)
}

/// Rare, or of low priority: worked on only when the owner asks for those.
pub(crate) fn is_low(issue: &GithubSummary) -> bool {
    has_label(issue, LOW) || has_label(issue, RARE)
}

fn rank(issue: &GithubSummary) -> (usize, bool) {
    (priority(issue), !has_label(issue, "bug"))
}

/// Its place by priority, the soonest first and those without one last.
pub(crate) fn priority(issue: &GithubSummary) -> usize {
    let mut order = PRIORITIES.iter();
    let place = order.position(|priority| has_label(issue, priority));
    place.unwrap_or(PRIORITIES.len())
}

fn has_label(issue: &GithubSummary, name: &str) -> bool {
    let mut labels = issue.labels.iter();
    labels.any(|label| label.name.eq_ignore_ascii_case(name))
}

/// The titles of the project's newest open issues, as last read, without asking GitHub.
pub(crate) async fn known_titles(core: &Core, project_id: &ProjectId) -> Vec<(u32, String)> {
    let key = Key::List {
        project: project_id,
        kind: GithubKind::Issue,
        closed: false,
    };
    let page: Option<GithubPage> = remembered::read(core, key).await;
    let items = page.map(|page| page.items).unwrap_or_default();
    items.into_iter().map(|i| (i.number, i.title)).collect()
}

pub async fn issue(core: &Core, params: &GithubItemParams) -> Result<GithubIssue, RpcError> {
    let Some(repo) = core.project(&params.project_id).await?.github else {
        return local_issues::issue(core, params).await;
    };
    let ask = async {
        let vars = item_vars(&repo, params.number);
        let data = gql(core, queries::ISSUE, vars.clone()).await?;
        let more = queries::MORE_ISSUE_TIMELINE;
        let data = with_newest(core, more, vars, "issue", data).await;
        parse::issue(data).map_err(unreadable)
    };
    let mut issue: GithubIssue = item(core, params, GithubKind::Issue, ask).await?;
    let only = std::slice::from_mut(&mut issue.summary);
    mark_sessions(core, &params.project_id, only).await?;
    let texts = outside::Item {
        summary: &mut issue.summary,
        markdown: issue.markdown.as_deref(),
        around: &mut issue.around,
        timeline: &mut issue.timeline,
    };
    outside::mark_item(core, &repo, texts).await?;
    Ok(issue)
}

pub async fn pull(core: &Core, params: &GithubItemParams) -> Result<GithubPull, RpcError> {
    let repo = repo_of(core, &params.project_id).await?;
    let vars = item_vars(&repo, params.number);
    let ask = async {
        let whole = async {
            let data = gql(core, queries::PULL, vars.clone()).await?;
            let more = queries::MORE_PULL_TIMELINE;
            Ok(with_newest(core, more, vars.clone(), "pullRequest", data).await)
        };
        let commits = gql(core, queries::PULL_COMMITS, vars.clone());
        let (data, commits) = tokio::try_join!(whole, commits)?;
        parse::pull(with_commits(data, commits)).map_err(unreadable)
    };
    let mut pull: GithubPull = item(core, params, GithubKind::Pull, ask).await?;
    let only = std::slice::from_mut(&mut pull.summary);
    mark_sessions(core, &params.project_id, only).await?;
    let texts = outside::Item {
        summary: &mut pull.summary,
        markdown: pull.markdown.as_deref(),
        around: &mut pull.around,
        timeline: &mut pull.timeline,
    };
    outside::mark_item(core, &repo, texts).await?;
    Ok(pull)
}

/// An item as GitHub last answered, with what waits in it for the owner, without asking again.
pub(crate) async fn known_summary(
    core: &Core,
    repo: &GithubRepo,
    project_id: &ProjectId,
    kind: GithubKind,
    number: u32,
) -> Option<GithubSummary> {
    let params = GithubItemParams {
        project_id: project_id.clone(),
        number,
        cached: Some(true),
    };
    let whole = outside::Whole::read(core, &params, kind).await;
    if let Ok(whole) = whole {
        return Some(whole.summary().clone());
    }
    let key = Key::List {
        project: project_id,
        kind,
        closed: false,
    };
    let KeptPage { page, texts } = remembered::read(core, key).await?;
    let found = page.items.into_iter().find(|item| item.number == number);
    let mut found = [found?];
    outside::mark_rows(core, repo, &mut found, &texts)
        .await
        .ok()?;
    let [found] = found;
    Some(found)
}

/// The kept copy of an issue or a pull request when `params` ask for it, else what `ask` gets from
/// GitHub, which is kept.
async fn item<T: Serialize + DeserializeOwned + Send + 'static>(
    core: &Core,
    params: &GithubItemParams,
    kind: GithubKind,
    ask: impl Future<Output = Result<Option<T>, RpcError>>,
) -> Result<T, RpcError> {
    let number = params.number;
    let key = || Key::Item {
        project: &params.project_id,
        kind,
        number,
    };
    if let Some(item) = kept(core, params.cached, Some(key())).await? {
        return Ok(item);
    }
    let item = ask.await?.ok_or_else(|| missing_item(kind, number))?;
    remembered::write(core, key(), &item).await;
    Ok(item)
}

pub async fn pull_checks(
    core: &Core,
    params: &GithubItemParams,
) -> Result<GithubPullChecks, RpcError> {
    let repo = repo_of(core, &params.project_id).await?;
    let data = gql(core, queries::PULL_CHECKS, item_vars(&repo, params.number)).await?;
    parse::pull_checks(data)
        .map_err(unreadable)?
        .ok_or_else(|| missing_item(GithubKind::Pull, params.number))
}

/// Puts the commits and checks `PULL_COMMITS` answered into the pull request `PULL` answered.
fn with_commits(mut data: Value, mut commits: Value) -> Value {
    let from = commits.pointer_mut("/repository/pullRequest");
    let into = data
        .pointer_mut("/repository/pullRequest")
        .and_then(Value::as_object_mut);
    if let (Some(into), Some(from)) = (into, from) {
        for part in ["allCommits", "lastCommit"] {
            into.insert(part.to_owned(), from[part].take());
        }
    }
    data
}

const FILES_PER_PAGE: usize = 100;
/// GitHub lists at most 3000 files of a pull request.
const MAX_FILE_PAGES: usize = 30;
/// And this many between two commits.
const MOST_COMPARED: usize = 300;

pub async fn pull_files(core: &Core, params: &GithubItemParams) -> Result<Vec<FileDiff>, RpcError> {
    let (project_id, number) = (&params.project_id, params.number);
    let key = || Key::Files {
        project: project_id,
        number,
    };
    let repo = repo_of(core, project_id).await?;
    if let Some(files) = kept(core, params.cached, Some(key())).await? {
        return Ok(files);
    }
    let page = |n: usize| file_page(core, &repo, number, n);
    // Pages after the first are asked as soon as their count is known, all at once.
    let rest = async {
        let count = changed_files(core, project_id, &repo, number).await;
        let count = count.unwrap_or_default() as usize;
        let known = count.div_ceil(FILES_PER_PAGE).min(MAX_FILE_PAGES);
        futures_util::future::try_join_all((2..=known).map(page)).await
    };
    let (first, rest) = tokio::try_join!(page(1), rest)?;
    let mut pages = vec![first];
    pages.extend(rest);
    let is_full = |page: &Vec<FileDiff>| page.len() == FILES_PER_PAGE;
    // The count was unknown or old: go on while pages come back full.
    while pages.last().is_some_and(is_full) && pages.len() < MAX_FILE_PAGES {
        pages.push(page(pages.len() + 1).await?);
    }
    let files: Vec<FileDiff> = pages.into_iter().flatten().collect();
    remembered::write(core, key(), &files).await;
    Ok(files)
}

/// The number of the pull request that GitHub CLI finds by its branch.
pub(crate) async fn pull_of_branch(core: &Core, repo: &GithubRepo, branch: &str) -> Option<u32> {
    let named = format!("{}/{}", repo.owner, repo.repo);
    let args = ["pr", "view", branch, "-R", &named, "--json", "number"];
    let said = run(core, args.map(str::to_owned).to_vec(), None)
        .await
        .ok()?;
    let said: Value = serde_json::from_slice(&said).ok()?;
    u32::try_from(said["number"].as_u64()?).ok()
}

/// As many as GitHub looks up at once.
pub(crate) const IDS_AT_ONCE: usize = 100;

/// The ids of the issues and pull requests that these arguments have GitHub CLI answer with.
pub(crate) async fn listed_ids(
    core: &Core,
    folder: Option<&Path>,
    args: Vec<String>,
) -> Result<Vec<String>, RpcError> {
    let is_unnamed = args.last().is_some_and(|last| last == "--");
    let output = match folder {
        Some(folder) => core.config.gh.run_in(folder, args).await,
        None => core.config.gh.run(args, None).await,
    };
    let output = output.map_err(|err| github_unavailable(err.to_string()))?;
    if output.status != 0 {
        // A command that names no pull request says so too, and prints nothing else.
        let is_none = is_unnamed
            && output
                .stderr
                .starts_with(b"no pull requests found for branch");
        return match is_none {
            true => Ok(Vec::new()),
            false => Err(failed(&output)),
        };
    }
    let said: Value =
        serde_json::from_slice(&output.stdout).map_err(|err| unreadable(err.into()))?;
    let items = match &said {
        Value::Array(items) => items.as_slice(),
        one => std::slice::from_ref(one),
    };
    let is_id = |id: &&str| {
        let plain = |c: char| c.is_ascii_alphanumeric() || "-_=+/".contains(c);
        !id.is_empty() && id.chars().all(plain)
    };
    let ids = items.iter().map(|it| it["id"].as_str().filter(is_id));
    let ids: Option<Vec<String>> = ids.map(|id| id.map(str::to_owned)).collect();
    ids.ok_or_else(|| unavailable("GitHub gave an item without its id."))
}

/// Who wrote each item. One that GitHub does not tell of fails them all.
pub(crate) async fn written(
    core: &Core,
    ids: &[String],
    whole: bool,
    comments: bool,
) -> Result<Vec<Written>, RpcError> {
    let data = gql(core, &queries::written(ids, whole, comments), json!({})).await?;
    let found = parse::written(data, whole, comments).map_err(unreadable)?;
    match found.len() == ids.len() {
        true => Ok(found.concat()),
        false => Err(unavailable("GitHub left out some of the items.")),
    }
}

/// A push to a branch, or another way it got to a commit.
pub(crate) struct Push {
    pub at: String,
    pub before: String,
    pub after: String,
    /// Empty when GitHub does not say.
    pub by: String,
}

/// The pushes to a branch, as GitHub saw them: a commit itself can name anybody.
pub(crate) async fn pushes(
    core: &Core,
    repo: &GithubRepo,
    branch: &str,
) -> Result<Vec<Push>, RpcError> {
    let path = format!("repos/{}/{}/activity", repo.owner, repo.repo);
    let named = format!("ref=refs/heads/{branch}");
    let args = ["api", "--paginate", "-X", "GET", &path, "-f", &named];
    let args = args.into_iter().chain(["-F", "per_page=100"]);
    let said = run(core, args.map(str::to_owned).collect(), None).await?;
    // Some versions of GitHub CLI print each page as a list of its own.
    let pages = serde_json::Deserializer::from_slice(&said).into_iter::<Vec<Value>>();
    let pages: Result<Vec<_>, _> = pages.collect();
    let said = pages.map_err(|err| unreadable(err.into()))?.concat();
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let pushes = said.iter().map(|push| Push {
        at: text(&push["timestamp"]),
        before: text(&push["before"]),
        after: text(&push["after"]),
        by: text(&push["actor"]["login"]),
    });
    Ok(pushes.collect())
}

/// How a pull request was merged.
pub(crate) struct Merge {
    /// What it is on the branch it was for, the newest where it is several commits there.
    pub commit: String,
    /// The pull request's newest commit then.
    pub head: String,
    /// The pull request's own commits, the newest 100.
    pub commits: Vec<String>,
}

/// `None` for a pull request that is not merged.
pub(crate) async fn merged(
    core: &Core,
    repo: &GithubRepo,
    number: u32,
) -> Result<Option<Merge>, RpcError> {
    let data = gql(core, queries::MERGED, item_vars(repo, number)).await?;
    parse::merged(data).map_err(unreadable)
}

/// The same of every merged pull request that has this commit.
pub(crate) async fn merged_with(
    core: &Core,
    repo: &GithubRepo,
    commit: &str,
) -> Result<Vec<Merge>, RpcError> {
    let vars = json!({ "owner": repo.owner, "name": repo.repo, "commit": commit });
    let data = gql(core, queries::ASSOCIATED, vars).await?;
    parse::merged_with(data).map_err(unreadable)
}

/// The repository this one is a fork of, and its default branch.
pub(crate) async fn parent(
    core: &Core,
    repo: &GithubRepo,
) -> Result<Option<(GithubRepo, String)>, RpcError> {
    let path = format!("repos/{}/{}", repo.owner, repo.repo);
    let said = run(core, vec!["api".to_owned(), path], None).await?;
    let said: Value = serde_json::from_slice(&said).map_err(|err| unreadable(err.into()))?;
    let parent = &said["parent"];
    let named = parent["full_name"]
        .as_str()
        .and_then(crate::guard::github_repo);
    let branch = parent["default_branch"].as_str().map(str::to_owned);
    Ok(named.zip(branch))
}

/// A file as a pull request leaves it.
pub(crate) struct Changed {
    pub path: String,
    /// The path it had before it was renamed.
    pub was: Option<String>,
    pub change: FileChange,
    /// Git's id of what is in it, or of what was in a deleted one.
    pub blob: Option<String>,
}

/// The commits a pull request was at from `since` on, in milliseconds.
pub(crate) async fn heads_since(
    core: &Core,
    repo: &GithubRepo,
    number: u32,
    since: i64,
) -> Result<Vec<String>, RpcError> {
    let data = gql(core, queries::HEAD_BRANCH, item_vars(repo, number)).await?;
    let it = parse::head_branch(data)
        .map_err(unreadable)?
        .ok_or_else(|| missing_item(GithubKind::Pull, number))?;
    let was_at = match &it.from {
        Some(from) => {
            let pushes = pushes(core, from, &it.branch).await?.into_iter();
            let pushes = pushes.filter(|push| parse::time_ms(&push.at) >= since);
            pushes.flat_map(|push| [push.before, push.after]).collect()
        }
        // The list of pushes went with the repository.
        None => it.commits,
    };
    let mut heads = vec![it.now];
    for head in was_at {
        if head.contains(|c| c != '0') && !heads.contains(&head) {
            heads.push(head);
        }
    }
    Ok(heads)
}

/// The files that the pull request of any repository changes at `commit`, its newest one, beside
/// the branch `onto` it is for.
pub(crate) async fn changed(
    core: &Core,
    repo: &GithubRepo,
    number: u32,
    onto: &str,
    commit: &str,
) -> Result<Vec<Changed>, RpcError> {
    let mut found = Vec::new();
    for page in 1..=MAX_FILE_PAGES {
        let said = file_page_of(core, repo, number, page).await?;
        let files = parse::changed(&said).map_err(unreadable)?;
        let is_last = files.len() < FILES_PER_PAGE;
        found.extend(files);
        if is_last {
            return Ok(found);
        }
    }
    // GitHub lists no more than these.
    changed_at(core, repo, onto, commit).await
}

/// What a commit of any repository, `owner/repo`, changes beside its default branch, as a diff.
pub(crate) async fn diff_at(core: &Core, repo: &str, commit: &str) -> Result<String, RpcError> {
    let path = format!("repos/{repo}/compare/HEAD...{commit}");
    let args = ["api", &path, "-H", "Accept: application/vnd.github.diff"];
    let said = run(core, args.map(str::to_owned).to_vec(), None).await?;
    Ok(String::from_utf8_lossy(&said).into_owned())
}

/// The files that a commit changes, beside the branch a pull request is for.
pub(crate) async fn changed_at(
    core: &Core,
    repo: &GithubRepo,
    onto: &str,
    commit: &str,
) -> Result<Vec<Changed>, RpcError> {
    let GithubRepo { owner, repo } = repo;
    let path = format!("repos/{owner}/{repo}/compare/{onto}...{commit}");
    let said = run(core, vec!["api".to_owned(), path], None).await?;
    let said: Value = serde_json::from_slice(&said).map_err(|err| unreadable(err.into()))?;
    let files = said["files"].to_string();
    let found = parse::changed(files.as_bytes()).map_err(unreadable)?;
    match found.len() {
        1..MOST_COMPARED => return Ok(found),
        // Its commits took out again what they brought.
        0 if said["ahead_by"].as_u64() > Some(0) => return Ok(found),
        // As once the branch has the commit.
        0 => return Err(github_unavailable("GitHub does not tell what it changed.")),
        _ => {}
    }
    let base = said["merge_base_commit"]["sha"].as_str();
    let base = base.ok_or_else(|| unavailable("GitHub gave no commit to compare with."))?;
    let named = GithubRepo {
        owner: owner.clone(),
        repo: repo.clone(),
    };
    let (before, after) = tokio::try_join!(tree(core, &named, base), tree(core, &named, commit))?;
    Ok(parse::between(&before, &after))
}

/// Every file there is at a commit, by its path.
async fn tree(core: &Core, repo: &GithubRepo, commit: &str) -> Result<parse::Tree, RpcError> {
    let path = format!(
        "repos/{}/{}/git/trees/{commit}?recursive=1",
        repo.owner, repo.repo
    );
    let said = run(core, vec!["api".to_owned(), path], None).await?;
    let found = parse::tree(&said).map_err(unreadable)?;
    found.ok_or_else(|| github_unavailable("The repository has too many files."))
}

async fn file_page(
    core: &Core,
    repo: &GithubRepo,
    number: u32,
    page: usize,
) -> Result<Vec<FileDiff>, RpcError> {
    let said = file_page_of(core, repo, number, page).await?;
    parse::files(&said).map_err(unreadable)
}

async fn file_page_of(
    core: &Core,
    repo: &GithubRepo,
    number: u32,
    page: usize,
) -> Result<Vec<u8>, RpcError> {
    let path = format!(
        "repos/{}/{}/pulls/{number}/files?per_page={FILES_PER_PAGE}&page={page}",
        repo.owner, repo.repo
    );
    run(core, vec!["api".to_owned(), path], None).await
}

/// How many files the pull request changes: from its kept copy when there is one, else asked.
/// `None` when GitHub cannot say.
async fn changed_files(
    core: &Core,
    project_id: &ProjectId,
    repo: &GithubRepo,
    number: u32,
) -> Option<u32> {
    let key = Key::Item {
        project: project_id,
        kind: GithubKind::Pull,
        number,
    };
    if let Some(pull) = remembered::read::<GithubPull>(core, key).await {
        return Some(pull.changed_files);
    }
    let data = gql(core, queries::PULL_SIZE, item_vars(repo, number))
        .await
        .ok()?;
    data.pointer("/repository/pullRequest/changedFiles")?
        .as_u64()
        .map(|count| count as u32)
}

pub async fn summary(
    core: &Core,
    project_id: &ProjectId,
    kind: GithubKind,
    number: u32,
) -> Result<GithubSummary, RpcError> {
    let Some(repo) = core.project(project_id).await?.github else {
        return local_issues::summary(core, project_id, kind, number).await;
    };
    let data = gql(core, queries::SUMMARY, item_vars(&repo, number)).await?;
    let (mut summary, texts) = parse::summary(data)
        .map_err(unreadable)?
        .filter(|(summary, _)| summary.kind == kind)
        .ok_or_else(|| missing_item(kind, number))?;
    let only = std::slice::from_mut(&mut summary);
    outside::mark_rows(core, &repo, only, &texts).await?;
    links::refresh_pull_links(core, project_id, &summary).await?;
    mark_sessions(core, project_id, std::slice::from_mut(&mut summary)).await?;
    Ok(summary)
}

/// Marks each item with the project's most recently updated session linked to it.
pub(crate) async fn mark_sessions(
    core: &Core,
    project_id: &ProjectId,
    items: &mut [GithubSummary],
) -> Result<(), RpcError> {
    let id = project_id.clone();
    let sessions = core.db(move |db| sessions::list(db, Some(&id))).await?;
    for item in items {
        item.session_id = sessions
            .iter()
            .find(|session| linked(session, item))
            .map(|session| session.id.clone());
    }
    Ok(())
}

fn linked(session: &Session, item: &GithubSummary) -> bool {
    let is_it = |link: &GithubLink| {
        let same = link.kind == item.kind && link.number == item.number;
        let kept_here = item.kind == GithubKind::Issue && item.url.is_empty();
        same && is_local(link) == kept_here && (!kept_here || link.title == item.title)
    };
    match item.kind {
        GithubKind::Issue => session.issue.iter().chain(&session.more_issues).any(is_it),
        GithubKind::Pull => session.pull.iter().any(is_it),
    }
}
