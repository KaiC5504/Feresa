//! Issues Feresa keeps itself, for projects without a GitHub remote. They answer in GitHub's own
//! types, so the window shows both alike, and never go through `gh` until the owner posts one.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use feresa_protocol::{
    DraftState, GithubComment, GithubCommentParams, GithubCounts, GithubEvent, GithubEventKind,
    GithubIssue, GithubItemParams, GithubKind, GithubLabel, GithubLink, GithubListParams,
    GithubMeta, GithubPage, GithubSetStateParams, GithubState, GithubSummary, GithubSummaryParams,
    KeptIssue, LocalIssueChanged, LocalIssueFollowParams, LocalIssuePostParams, LocalIssueText,
    LocalIssueUpdateParams, LocalIssuesReadParams, OnDraftChanged, OnLocalIssueChanged,
    OnProjectChanged, OnSessionChanged, Project, ProjectId, RpcError, Session, ThreadId,
    TimelineEntry,
};
use rusqlite::Connection;

use crate::events::Outbox;
use crate::issue_rules::matching;
use crate::router::{bad_request, conflict, github_unavailable, internal, not_found};
use crate::store::local_issues::{self as store, LocalIssue};
use crate::store::{drafts, new_id, now_ms, projects, sessions, threads};
use crate::{Core, git, github, worktrees};

/// Who made or changed one: they have no account to name.
pub(crate) const OWNER: &str = "You";
pub(crate) const CLAUDE: &str = "Claude";

/// What every project can label with: one for each category, the priorities and `rare`. GitHub's own are
/// in its colours.
const LABELS: [(&str, &str); 13] = [
    ("bug", "d73a4a"),
    ("performance", "f9a03f"),
    ("feature", "2da44e"),
    ("improvement", "a2eeef"),
    ("design", "e99ad0"),
    ("security", "8250df"),
    ("tests", "bfd4f2"),
    ("documentation", "0075ca"),
    ("question", "d876e3"),
    ("priority: high", "b60205"),
    ("priority: medium", "d93f0b"),
    ("priority: low", "fbca04"),
    ("rare", "8b949e"),
];
const OTHER_LABEL: &str = "ededed";

/// Issues GitHub is making now, so a second press cannot make a second one.
static POSTING: Mutex<BTreeSet<(String, u32)>> = Mutex::new(BTreeSet::new());

pub(crate) fn is_local(link: &GithubLink) -> bool {
    link.kind == GithubKind::Issue && link.url.is_empty()
}

/// Said in a session's first message, where GitHub's issues have their address. The window says
/// the same (`github/links.ts`).
pub(crate) const HOW_TO_READ: &str = "It is kept only in Feresa: read it with read_local_issues.";

fn label(name: &str) -> GithubLabel {
    let known = LABELS
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(name));
    GithubLabel {
        name: name.to_owned(),
        color: known.map_or(OTHER_LABEL, |(_, color)| color).to_owned(),
    }
}

fn summary_of(issue: &LocalIssue) -> GithubSummary {
    GithubSummary {
        kind: GithubKind::Issue,
        number: issue.number,
        title: issue.title.clone(),
        state: if issue.open {
            GithubState::Open
        } else {
            GithubState::Completed
        },
        draft: false,
        author: issue.author.clone(),
        avatar_url: None,
        created_ms: issue.created_ms,
        updated_ms: issue.updated_ms,
        comments: issue.comments(),
        labels: issue.labels.iter().map(|name| label(name)).collect(),
        url: String::new(),
        checks: None,
        review: None,
        session_id: None,
    }
}

fn link_of(issue: &LocalIssue) -> GithubLink {
    GithubLink {
        kind: GithubKind::Issue,
        number: issue.number,
        title: issue.title.clone(),
        url: String::new(),
        state: None,
        head: None,
    }
}

fn missing(number: u32) -> RpcError {
    not_found(format!("There is no issue #{number} on this PC."))
}

/// Reads the project's `origin` again when it had none on GitHub, and tells the window when it has
/// one now.
pub(crate) async fn look_for_remote(core: &Core, id: &ProjectId) -> Result<(), RpcError> {
    let wanted = id.clone();
    let project = core.store.call(move |db| projects::get(db, &wanted)).await;
    let Some(project) = project.map_err(internal)? else {
        return Ok(());
    };
    let folder = Path::new(&project.path);
    if project.github.is_some() || !git::is_repo(folder) {
        return Ok(());
    }
    let Some(repo) = git::github_origin(folder).await else {
        return Ok(());
    };
    core.commit(move |db, out| {
        if let Some(project) = projects::set_github(db, &project.id, &repo)? {
            out.broadcast::<OnProjectChanged>(&project);
        }
        Ok(())
    })
    .await
    .map_err(internal)
}

pub(crate) async fn all(core: &Core, id: &ProjectId) -> Result<Vec<LocalIssue>, RpcError> {
    let id = id.clone();
    let issues = core.store.call(move |db| store::list(db, &id)).await;
    issues.map_err(internal)
}

async fn one(core: &Core, id: &ProjectId, number: u32) -> Result<LocalIssue, RpcError> {
    let id = id.clone();
    let issue = core.store.call(move |db| kept(db, &id, number)).await;
    issue.map_err(internal)?
}

fn kept(
    db: &Connection,
    id: &ProjectId,
    number: u32,
) -> anyhow::Result<Result<LocalIssue, RpcError>> {
    let Some(issue) = store::get(db, id, number)? else {
        return Ok(Err(missing(number)));
    };
    Ok(match &issue.posted {
        Some(there) => Err(not_found(format!(
            "#{number} is on GitHub now, as #{}: {}",
            there.number, there.url
        ))),
        None => Ok(issue),
    })
}

pub(crate) async fn counts(core: &Core, id: &ProjectId) -> Result<GithubCounts, RpcError> {
    let open = all(core, id).await?.iter().filter(|it| it.open).count();
    Ok(GithubCounts {
        issues: u32::try_from(open).unwrap_or(u32::MAX),
        pulls: 0,
    })
}

pub(crate) async fn meta(core: &Core, id: &ProjectId) -> Result<GithubMeta, RpcError> {
    let used = all(core, id).await?.into_iter().flat_map(|it| it.labels);
    let mut others = BTreeMap::new();
    for name in used {
        if !LABELS
            .iter()
            .any(|(known, _)| known.eq_ignore_ascii_case(&name))
        {
            others.entry(name.to_lowercase()).or_insert(name);
        }
    }
    let known = LABELS.iter().map(|(name, _)| label(name));
    Ok(GithubMeta {
        labels: known
            .chain(others.values().map(|name| label(name)))
            .collect(),
        assignees: Vec::new(),
        default_branch: String::new(),
        viewer: OWNER.into(),
        viewer_avatar_url: None,
    })
}

/// A search as the window writes it: `label:"a b"`, words, and qualifiers it adds for itself.
#[derive(Default)]
struct Search {
    labels: Vec<String>,
    words: Vec<String>,
}

impl Search {
    fn read(query: &str) -> Self {
        let mut search = Search::default();
        let mut parts = Vec::new();
        let mut quoted = false;
        for c in query.chars() {
            if c == '"' {
                quoted = !quoted;
            } else if c.is_whitespace() && !quoted {
                parts.push(String::new());
                continue;
            } else {
                if parts.is_empty() {
                    parts.push(String::new());
                }
                if let Some(part) = parts.last_mut() {
                    part.extend(c.to_lowercase());
                }
            }
        }
        for part in parts.into_iter().filter(|part| !part.is_empty()) {
            if let Some(label) = part.strip_prefix("label:") {
                search.labels.push(label.to_owned());
            } else if !part.starts_with("updated:") && !part.starts_with("sort:") {
                // What changed since a time is asked to save GitHub's pages; here all come anyway.
                search.words.push(part);
            }
        }
        search
    }

    fn finds(&self, issue: &LocalIssue) -> bool {
        let has = |label: &String| issue.labels.iter().any(|it| it.to_lowercase() == *label);
        if !self.labels.iter().all(has) {
            return false;
        }
        let comments = issue.timeline.iter().filter_map(|entry| match entry {
            TimelineEntry::Comment(comment) => comment.markdown.as_deref(),
            _ => None,
        });
        let texts = [issue.title.as_str(), issue.body.as_str()].into_iter();
        let texts: Vec<String> = texts.chain(comments).map(str::to_lowercase).collect();
        let mut words = self.words.iter();
        words.all(|word| texts.iter().any(|text| text.contains(word)))
    }
}

pub(crate) async fn list(core: &Core, params: &GithubListParams) -> Result<GithubPage, RpcError> {
    if params.kind == GithubKind::Pull {
        return Err(github_unavailable(github::NO_REMOTE));
    }
    let search = Search::read(&params.query);
    let issues = all(core, &params.project_id).await?;
    let found = issues
        .iter()
        .filter(|it| it.open != params.closed && search.finds(it));
    let mut items: Vec<_> = found.map(summary_of).collect();
    if params.priority_first == Some(true) {
        items.sort_by_key(github::priority);
    }
    github::mark_sessions(core, &params.project_id, &mut items).await?;
    Ok(GithubPage {
        total: u32::try_from(items.len()).unwrap_or(u32::MAX),
        items,
        cursor: None,
    })
}

pub(crate) async fn issue(core: &Core, params: &GithubItemParams) -> Result<GithubIssue, RpcError> {
    let issue = one(core, &params.project_id, params.number).await?;
    let mut summary = summary_of(&issue);
    let only = std::slice::from_mut(&mut summary);
    github::mark_sessions(core, &params.project_id, only).await?;
    Ok(GithubIssue {
        summary,
        body_html: String::new(),
        markdown: Some(issue.body),
        assignees: issue.assignees,
        timeline: issue.timeline,
        more_on_github: false,
        linked: Vec::new(),
    })
}

pub(crate) async fn summary(
    core: &Core,
    params: &GithubSummaryParams,
) -> Result<GithubSummary, RpcError> {
    if params.kind == GithubKind::Pull {
        return Err(github_unavailable(github::NO_REMOTE));
    }
    let mut summary = summary_of(&one(core, &params.project_id, params.number).await?);
    let only = std::slice::from_mut(&mut summary);
    github::mark_sessions(core, &params.project_id, only).await?;
    Ok(summary)
}

/// The issue as it is now, also after it was posted to GitHub, where its number is another one.
pub(crate) async fn follow(
    core: &Core,
    params: LocalIssueFollowParams,
) -> Result<GithubSummary, RpcError> {
    let LocalIssueFollowParams { project_id, issue } = params;
    let KeptIssue { number, title } = issue;
    let id = project_id.clone();
    let found = core.store.call(move |db| store::get(db, &id, number)).await;
    let found = found.map_err(internal)?.filter(|it| it.title == title);
    if let Some(there) = found.ok_or_else(|| missing(number))?.posted {
        return github::summary(core, &project_id, there.kind, there.number).await;
    }
    let params = GithubSummaryParams {
        project_id,
        kind: GithubKind::Issue,
        number,
    };
    summary(core, &params).await
}

/// Which issues the numbers stand for while the project has no GitHub remote. `None` when it has
/// one, as they are GitHub's then.
pub(crate) async fn named(
    core: &Core,
    id: &ProjectId,
    numbers: &[u64],
) -> Result<Option<Vec<KeptIssue>>, RpcError> {
    look_for_remote(core, id).await?;
    let (id, numbers) = (id.clone(), numbers.to_vec());
    let named = core.store.call(move |db| {
        if projects::get(db, &id)?.is_none_or(|project| project.github.is_some()) {
            return Ok(None);
        }
        let mut kept = Vec::new();
        for number in numbers.into_iter().filter_map(|n| u32::try_from(n).ok()) {
            if let Some(LocalIssue { number, title, .. }) = store::get(db, &id, number)? {
                kept.push(KeptIssue { number, title });
            }
        }
        Ok(Some(kept))
    });
    named.await.map_err(internal)
}

pub(crate) struct NewIssue {
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
    pub author: &'static str,
}

pub(crate) async fn create(
    core: &Core,
    project: &ProjectId,
    new: NewIssue,
) -> Result<GithubLink, RpcError> {
    if new.title.trim().is_empty() {
        return Err(bad_request("A title cannot be empty."));
    }
    let id = project.clone();
    core.commit(move |db, out| make(db, out, &id, new))
        .await
        .map_err(internal)?
        .ok_or_else(|| not_found("That project is not in Feresa."))
}

/// `None` when there is no such project.
pub(crate) fn make(
    db: &Connection,
    out: &mut Outbox,
    project: &ProjectId,
    new: NewIssue,
) -> anyhow::Result<Option<GithubLink>> {
    let now = now_ms();
    let issue = LocalIssue {
        number: 0,
        labels: matching(&new.title, new.labels),
        title: new.title.trim().to_owned(),
        body: new.body,
        assignees: new.assignees,
        author: new.author.to_owned(),
        open: true,
        created_ms: now,
        updated_ms: now,
        timeline: Vec::new(),
        posted: None,
    };
    let made = store::insert(db, project, issue)?;
    if let Some(made) = &made {
        out.broadcast::<OnLocalIssueChanged>(&changed(project, made.number));
    }
    Ok(made.as_ref().map(link_of))
}

fn changed(project: &ProjectId, number: u32) -> LocalIssueChanged {
    LocalIssueChanged {
        project_id: project.clone(),
        number,
    }
}

/// Changes an issue and tells the window. One being posted stays as GitHub is getting it.
async fn change<T: Send + 'static>(
    core: &Core,
    project: &ProjectId,
    number: u32,
    f: impl FnOnce(&mut LocalIssue) -> T + Send + 'static,
) -> Result<T, RpcError> {
    let id = project.clone();
    core.commit(move |db, out| {
        if posting().contains(&(id.0.clone(), number)) {
            return Ok(Err(being_posted()));
        }
        let Some(folder) = store::folder(db, &id)? else {
            return Ok(Err(missing(number)));
        };
        let mut issue = match kept(db, &id, number)? {
            Ok(issue) => issue,
            Err(refused) => return Ok(Err(refused)),
        };
        let answer = f(&mut issue);
        issue.updated_ms = now_ms();
        store::save(db, &folder, &issue)?;
        out.broadcast::<OnLocalIssueChanged>(&changed(&id, number));
        Ok(Ok(answer))
    })
    .await
    .map_err(internal)?
}

fn add_comment(issue: &mut LocalIssue, author: &str, body: &str) -> GithubComment {
    let comment = GithubComment {
        id: new_id(),
        author: author.to_owned(),
        avatar_url: None,
        association: None,
        created_ms: now_ms(),
        body_html: String::new(),
        markdown: Some(body.to_owned()),
    };
    issue.timeline.push(TimelineEntry::Comment(comment.clone()));
    comment
}

fn set_open(issue: &mut LocalIssue, by: &str, open: bool) {
    if issue.open == open {
        return;
    }
    issue.open = open;
    issue.timeline.push(TimelineEntry::Event(GithubEvent {
        kind: if open {
            GithubEventKind::Reopened
        } else {
            GithubEventKind::Closed
        },
        actor: Some(by.to_owned()),
        avatar_url: None,
        at_ms: now_ms(),
        subject: None,
        color: None,
    }));
}

pub(crate) async fn comment(
    core: &Core,
    params: GithubCommentParams,
) -> Result<GithubComment, RpcError> {
    if params.body.trim().is_empty() {
        return Err(bad_request("A comment cannot be empty."));
    }
    let body = params.body;
    change(core, &params.project_id, params.number, move |issue| {
        add_comment(issue, OWNER, &body)
    })
    .await
}

pub(crate) async fn set_state(
    core: &Core,
    params: &GithubSetStateParams,
) -> Result<GithubSummary, RpcError> {
    if params.kind == GithubKind::Pull {
        return Err(github_unavailable(github::NO_REMOTE));
    }
    let open = params.open;
    change(core, &params.project_id, params.number, move |issue| {
        set_open(issue, OWNER, open)
    })
    .await?;
    let params = GithubSummaryParams {
        project_id: params.project_id.clone(),
        kind: params.kind,
        number: params.number,
    };
    summary(core, &params).await
}

/// The text GitHub gets: the comments are not the owner's account's to post one by one with their
/// own dates, so they follow the description.
fn text_for_github(issue: &LocalIssue) -> String {
    let mut text = issue.body.trim_end().to_owned();
    for entry in &issue.timeline {
        if let TimelineEntry::Comment(comment) = entry {
            let by = if comment.author == CLAUDE {
                " by Claude"
            } else {
                ""
            };
            let said = comment.markdown.as_deref().unwrap_or_default().trim();
            text.push_str(&format!("\n\n---\n\n**Comment{by}**\n\n{said}"));
        }
    }
    text.trim_start().to_owned()
}

/// Makes the issue on GitHub, and leads the sessions and drafts that had it there.
pub(crate) async fn post(
    core: &Core,
    params: &LocalIssuePostParams,
) -> Result<GithubLink, RpcError> {
    let number = params.number;
    let id = params.project_id.clone();
    let claim = (id.0.clone(), number);
    let mine = claim.clone();
    let (project, folder, issue) = core
        .store
        .call(move |db| {
            let Some(project) = projects::get(db, &id)? else {
                return Ok(Err(not_found("That project is not in Feresa.")));
            };
            if project.github.is_none() {
                return Ok(Err(github_unavailable(github::NO_REMOTE)));
            }
            let Some(folder) = store::folder(db, &id)? else {
                return Ok(Err(missing(number)));
            };
            let issue = match kept(db, &id, number)? {
                Ok(issue) => issue,
                Err(refused) => return Ok(Err(refused)),
            };
            if !issue.open {
                return Ok(Err(conflict(format!(
                    "#{number} is closed. Reopen it first."
                ))));
            }
            if !posting().insert(mine) {
                return Ok(Err(being_posted()));
            }
            Ok(Ok((project, folder, issue)))
        })
        .await
        .map_err(internal)??;
    let _claim = Claim(claim);
    let link = github::create_issue(
        core,
        &project,
        &issue.title,
        &text_for_github(&issue),
        &issue.labels,
        &issue.assignees,
    )
    .await?;
    let there = link.clone();
    core.commit(move |db, out| {
        let posted = LocalIssue {
            posted: Some(there.clone()),
            ..issue
        };
        // By the folder, as the project may have been removed while GitHub answered.
        store::save(db, &folder, &posted)?;
        lead_to_github(db, out, &project, &posted, &there)?;
        out.broadcast::<OnLocalIssueChanged>(&changed(&project.id, number));
        Ok(())
    })
    .await
    .map_err(internal)?;
    Ok(link)
}

fn lead_to_github(
    db: &Connection,
    out: &mut Outbox,
    project: &Project,
    posted: &LocalIssue,
    there: &GithubLink,
) -> anyhow::Result<()> {
    // The title too, as a session moved here can hold another device's issue of that number.
    let is_it = |link: &GithubLink| {
        is_local(link) && link.number == posted.number && link.title == posted.title
    };
    for session in sessions::list(db, Some(&project.id))? {
        let held = session.issue.iter().chain(&session.more_issues);
        if !held.clone().any(is_it) {
            continue;
        }
        let links: Vec<GithubLink> = held
            .map(|link| if is_it(link) { there } else { link }.clone())
            .collect();
        if let Some(session) = sessions::set_issues(db, &session.id, &links)? {
            out.broadcast::<OnSessionChanged>(&session);
        }
    }
    for draft in drafts::posted_in(db, &project.id)? {
        if draft.posted.as_ref().is_some_and(is_it) {
            let draft = drafts::posted_as(db, draft, there.clone())?;
            debug_assert_eq!(draft.state, DraftState::Posted);
            out.broadcast::<OnDraftChanged>(&draft);
        }
    }
    Ok(())
}

struct Claim((String, u32));

impl Drop for Claim {
    fn drop(&mut self) {
        posting().remove(&self.0);
    }
}

fn posting() -> MutexGuard<'static, BTreeSet<(String, u32)>> {
    POSTING.lock().unwrap_or_else(PoisonError::into_inner)
}

fn being_posted() -> RpcError {
    conflict("That issue is being posted to GitHub.")
}

/// The chat's session, when it runs here, and its project.
pub(crate) async fn home(core: &Core, chat: ThreadId) -> Result<(Session, Project), RpcError> {
    let thread = core.store.call(move |db| threads::get(db, &chat)).await;
    let thread = thread
        .map_err(internal)?
        .ok_or_else(|| not_found("That chat does not exist."))?;
    let session = core.session_here(&thread.session_id).await?;
    look_for_remote(core, &session.project_id).await?;
    let id = session.project_id.clone();
    let project = core.store.call(move |db| projects::get(db, &id)).await;
    let project = project
        .map_err(internal)?
        .ok_or_else(|| not_found("That project is not in Feresa."))?;
    Ok((session, project))
}

fn holds(session: &Session, number: u32) -> Option<&GithubLink> {
    let mut held = session.issue.iter().chain(&session.more_issues);
    held.find(|link| is_local(link) && link.number == number)
}

/// Every device counts its own issues, so a session moved here can hold a number that is another
/// issue's here.
fn is_ours(session: &Session, issue: &LocalIssue) -> Result<(), RpcError> {
    match holds(session, issue.number) {
        Some(link) if link.title != issue.title => Err(conflict(format!(
            "#{} on this PC is another issue. The one of this session, \"{}\", is kept on the device the session came from.",
            issue.number, link.title
        ))),
        _ => Ok(()),
    }
}

/// The list or one issue, in words for Claude.
pub(crate) async fn read(
    core: &Core,
    params: LocalIssuesReadParams,
) -> Result<LocalIssueText, RpcError> {
    let (session, project) = home(core, params.thread_id).await?;
    let mut lines = Vec::new();
    if let Some(repo) = &project.github {
        lines.push(format!(
            "This project is on GitHub ({}/{}): its issues there are read with gh. These are only on this PC.",
            repo.owner, repo.repo
        ));
    }
    if let Some(number) = params.issue {
        let issue = one(core, &project.id, number).await?;
        is_ours(&session, &issue)?;
        lines.push(in_full(&issue));
    } else {
        let issues = all(core, &project.id).await?;
        let state = if params.closed { "closed" } else { "open" };
        let mut shown = issues
            .iter()
            .filter(|it| it.open != params.closed)
            .peekable();
        if shown.peek().is_none() {
            lines.push(format!("No {state} issues are kept on this PC."));
        }
        lines.extend(shown.map(heading));
    }
    Ok(LocalIssueText {
        text: lines.join("\n"),
    })
}

fn heading(issue: &LocalIssue) -> String {
    let mut line = format!("#{} {}", issue.number, issue.title);
    if !issue.labels.is_empty() {
        line.push_str(&format!(" [{}]", issue.labels.join(", ")));
    }
    match issue.comments() {
        0 => {}
        1 => line.push_str(" (1 comment)"),
        n => line.push_str(&format!(" ({n} comments)")),
    }
    line
}

fn in_full(issue: &LocalIssue) -> String {
    let state = if issue.open { "Open" } else { "Closed" };
    let mut text = format!(
        "{}\n{state}, by {}\n\n{}",
        heading(issue),
        issue.author,
        issue.body.trim()
    );
    for entry in &issue.timeline {
        match entry {
            TimelineEntry::Comment(comment) => text.push_str(&format!(
                "\n\nComment by {}:\n{}",
                comment.author,
                comment.markdown.as_deref().unwrap_or_default().trim()
            )),
            TimelineEntry::Event(event) => {
                let did = match event.kind {
                    GithubEventKind::Closed => "Closed",
                    GithubEventKind::Reopened => "Reopened",
                    _ => continue,
                };
                let by = event.actor.as_deref().unwrap_or_default();
                text.push_str(&format!("\n\n{did} by {by}."));
            }
            TimelineEntry::Review(_) => {}
        }
    }
    text
}

/// Claude's comment on an issue, and closing or reopening it.
pub(crate) async fn update(
    core: &Core,
    params: LocalIssueUpdateParams,
) -> Result<LocalIssueText, RpcError> {
    let number = params.issue;
    let said = params.comment.filter(|comment| !comment.trim().is_empty());
    if said.is_none() && params.open.is_none() {
        return Err(bad_request(
            "Give a comment, or say whether to close or reopen it.",
        ));
    }
    let (session, project) = home(core, params.thread_id).await?;
    is_ours(&session, &one(core, &project.id, number).await?)?;
    if params.open == Some(false)
        && holds(&session, number).is_some()
        && let Some(left) = unfinished(&session).await
    {
        return Err(conflict(format!("Nothing was changed. {left}")));
    }
    let did = change(core, &project.id, number, move |issue| {
        let mut did = Vec::new();
        if let Some(said) = said {
            add_comment(issue, CLAUDE, &said);
            did.push(format!("Commented on #{number}."));
        }
        if let Some(open) = params.open {
            set_open(issue, CLAUDE, open);
            let state = if open { "open" } else { "closed" };
            did.push(format!("#{number} is {state}."));
        }
        did.join(" ")
    })
    .await?;
    Ok(LocalIssueText { text: did })
}

/// What of the session's work is not in the branch it began from, which its issue waits for. Work
/// in the project's own folder is on the owner's branch, beside changes that may be the owner's.
async fn unfinished(session: &Session) -> Option<String> {
    let folder = Path::new(session.folder());
    let own_folder = Path::new(&session.workdir);
    let base = match (&session.works_in, &session.worktree) {
        (None, Some(worktree)) => worktree.base.clone(),
        (None, None) => return None,
        (Some(_), _) => match git::branch(own_folder).await {
            Some(branch) => branch,
            None => return Some(format!("{UNSURE} which branch the work goes into.")),
        },
    };
    if git::head(folder).await == git::Head::Unknown {
        return Some(format!(
            "{UNSURE} where the work stands. End a rebase first."
        ));
    }
    match github::uncommitted(folder).await {
        Ok(0) => {}
        Ok(_) => {
            return Some(format!(
                "The work in {} is not all committed. Close the issue once it is merged into {base}.",
                folder.display()
            ));
        }
        Err(err) => return Some(format!("{UNSURE} what is committed: {}", err.message)),
    }
    match worktrees::holds_head(folder, &base).await {
        Ok(true) => None,
        Ok(false) => Some(format!(
            "The work is not merged into {base} yet. Close the issue once it is. If it was merged on a remote, run git fetch first. If it was merged some other way, ask the owner to close it."
        )),
        Err(err) => Some(format!("{UNSURE} what is merged: {err:#}")),
    }
}

const UNSURE: &str = "Feresa cannot tell";
