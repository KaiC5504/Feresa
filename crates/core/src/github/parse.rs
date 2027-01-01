//! GitHub's answers, read into what the window shows.

use std::collections::HashMap;

use anyhow::{Context, Result};
use feresa_protocol::{
    CheckState, ChecksSummary, FileChange, FileDiff, GithubAround, GithubCheck, GithubClosedAs,
    GithubComment, GithubCommit, GithubCounts, GithubDetails, GithubEvent, GithubEventKind,
    GithubIssue, GithubKind, GithubLabel, GithubLeftOut, GithubLink, GithubMeta, GithubMilestone,
    GithubPage, GithubPull, GithubPullChecks, GithubReaction, GithubRepo, GithubReview,
    GithubReviewComment, GithubState, GithubSummary, OutsideState, ReviewState, TimelineEntry,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::{Changed, KeptPage, Merge, PullNow};
use crate::backup::days_from_civil;
use crate::changes;
use crate::outside::{self, RowTexts, Text};
use crate::worktrees::PullHead;

/// What GitHub calls an account that no longer exists.
const GHOST: &str = "ghost";
const ODD: &str = "GitHub answered in a shape Feresa does not know";

/// One object of an answer, read a field at a time.
#[derive(Clone, Copy)]
struct Node<'a>(&'a Value);

impl<'a> Node<'a> {
    fn read<T: Deserialize<'a>>(self) -> Result<T> {
        T::deserialize(self.0).context(ODD)
    }

    fn get<T: Deserialize<'a>>(self, field: &str) -> Result<T> {
        let read = T::deserialize(&self.0[field]);
        read.with_context(|| format!("{ODD}, in `{field}`"))
    }

    /// A field that not every query asks for.
    fn asked<T: Deserialize<'a> + Default>(self, field: &str) -> Result<T> {
        let found = self.0.get(field);
        found.map_or_else(|| Ok(T::default()), |found| Node(found).read())
    }

    fn node(self, field: &str) -> Option<Node<'a>> {
        self.0.get(field).filter(|it| !it.is_null()).map(Node)
    }

    fn needed(self, field: &str) -> Result<Node<'a>> {
        self.node(field)
            .with_context(|| format!("{ODD}, in `{field}`"))
    }

    fn one<T>(self, field: &str, read: impl Fn(Node<'a>) -> Result<T>) -> Result<Option<T>> {
        self.node(field).map(read).transpose()
    }

    /// What `page` lists, with a null for each GitHub keeps from this account.
    fn listed(self, page: &str) -> Result<Vec<Node<'a>>> {
        let odd = || format!("{ODD}, in `{page}`");
        let page = self.0[page].as_object().with_context(odd)?;
        let Some(nodes) = page.get("nodes") else {
            return Ok(Vec::new());
        };
        let nodes = nodes.as_array().with_context(odd)?;
        Ok(nodes.iter().map(Node).collect())
    }

    fn nodes(self, page: &str) -> Result<Vec<Node<'a>>> {
        let mut nodes = self.listed(page)?;
        nodes.retain(|node| !node.0.is_null());
        Ok(nodes)
    }

    fn all<T>(self, page: &str, read: impl Fn(Node<'a>) -> Result<T>) -> Result<Vec<T>> {
        self.nodes(page)?.into_iter().map(read).collect()
    }

    /// The same of a page that not every query asks for.
    fn any<T>(self, page: &str, read: impl Fn(Node<'a>) -> Result<T>) -> Result<Vec<T>> {
        let asked = self.node(page).map(|_| self.all(page, read));
        asked.unwrap_or_else(|| Ok(Vec::new()))
    }

    fn count(self, page: &str) -> Result<u32> {
        Node(&self.0[page]).get("totalCount")
    }

    fn page_info(self, page: &str) -> Result<PageInfo> {
        Node(&self.0[page]).asked("pageInfo")
    }

    /// Whether `page` leaves some out.
    fn is_cut(self, page: &str) -> Result<bool> {
        Ok(self.page_info(page)?.has_next_page)
    }

    fn logins(self, page: &str) -> Result<Vec<String>> {
        self.all(page, |user| user.get("login"))
    }

    fn time(self, field: &str) -> Result<i64> {
        Ok(time_ms(self.get(field)?))
    }

    fn time_if_any(self, field: &str) -> Result<Option<i64>> {
        Ok(self.get::<Option<&str>>(field)?.map(time_ms))
    }
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

impl PageInfo {
    /// Where the next page starts, when there is one.
    fn next(self) -> Option<String> {
        self.end_cursor.filter(|_| self.has_next_page)
    }
}

/// What GitHub answered about the repository asked for.
fn repository(data: &Value) -> Result<Node<'_>> {
    data.as_object().context(ODD)?;
    // Missing when GitHub answered for no repository, which `gh` reports as a failure first.
    let repository = Node(data).node("repository");
    repository.context("GitHub answered without the repository")
}

/// The protocol's word for one of GitHub's, which are the same in capitals; `None` for one the
/// protocol does not have.
fn known<T: DeserializeOwned>(word: Option<&str>) -> Option<T> {
    serde_json::from_value(word?.to_lowercase().into()).ok()
}

#[derive(Deserialize)]
struct Login {
    login: String,
    /// REST names it in snake case.
    #[serde(default, rename = "avatarUrl", alias = "avatar_url")]
    avatar_url: Option<String>,
}

/// The login and picture of an author or actor; a deleted account has neither.
fn person(actor: Option<Login>) -> (String, Option<String>) {
    actor.map_or_else(
        || (GHOST.to_owned(), None),
        |actor| (actor.login, actor.avatar_url),
    )
}

/// What stands beside a text.
fn around(node: Node) -> Result<GithubAround> {
    let mut reactions = Vec::new();
    for group in node.0["reactionGroups"].as_array().into_iter().flatten() {
        let (group, count) = (Node(group), Node(group).count("reactors")?);
        if let Some(kind) = known(group.get("content")?)
            && count > 0
        {
            let mine = group.get("viewerHasReacted")?;
            reactions.push(GithubReaction { kind, count, mine });
        }
    }
    Ok(GithubAround {
        reactions,
        edited: node.node("lastEditedAt").is_some(),
        can_react: node.asked("viewerCanReact")?,
        can_edit: node.asked("viewerCanUpdate")?,
        can_delete: node.asked("viewerCanDelete")?,
        url: node.get("url")?,
        outside: by_others(node).map(outside::unjudged),
    })
}

/// GitHub lets a repository's owner rewrite what others said there; the window offers it only
/// for the account's own words.
fn around_a_comment(node: Node) -> Result<GithubAround> {
    let around = around(node)?;
    let can_edit = around.can_edit && node.asked("viewerDidAuthor")?;
    Ok(GithubAround { can_edit, ..around })
}

fn milestone(node: Node) -> Result<GithubMilestone> {
    let done: f64 = node.asked("progressPercentage")?;
    Ok(GithubMilestone {
        number: node.get("number")?,
        title: node.get("title")?,
        done_percent: done.clamp(0.0, 100.0) as u32,
    })
}

fn details(node: Node) -> Result<GithubDetails> {
    Ok(GithubDetails {
        milestone: node.one("milestone", milestone)?,
        locked: node.asked("locked")?,
        subscribed: node.0["viewerSubscription"] == "SUBSCRIBED",
        can_manage: node.asked("viewerCanLabel")?,
    })
}

/// Another issue or pull request, whose address REST and GraphQL name differently.
fn link(node: Node, url: &str, kind: GithubKind, state: Option<GithubState>) -> Result<GithubLink> {
    Ok(GithubLink {
        kind,
        number: node.get("number")?,
        title: node.get("title")?,
        url: node.get(url)?,
        state,
        head: None,
    })
}

fn issue_link(node: Node) -> Result<GithubLink> {
    let state = issue_state(node.asked("state")?, node.get("stateReason")?);
    link(node, "url", GithubKind::Issue, Some(state))
}

fn pull_link(node: Node, state: Option<GithubState>) -> Result<GithubLink> {
    link(node, "url", GithubKind::Pull, state)
}

fn issue_state(state: &str, reason: Option<&str>) -> GithubState {
    match (state, reason) {
        ("OPEN", _) => GithubState::Open,
        // Issues closed before GitHub kept a reason show as done there.
        (_, None | Some("COMPLETED")) => GithubState::Completed,
        _ => GithubState::Closed,
    }
}

fn pull_state(state: &str) -> GithubState {
    known(Some(state)).unwrap_or(GithubState::Closed)
}

fn closed_as(state: &str, reason: Option<&str>) -> Option<GithubClosedAs> {
    (state != "OPEN").then(|| known(reason).unwrap_or(GithubClosedAs::Completed))
}

/// An issue or a pull request in a list.
fn row(node: Node, kind: GithubKind) -> Result<GithubSummary> {
    let state = node.get("state")?;
    let (author, avatar_url) = person(node.get("author")?);
    let rollup = node.one("commits", |_| last_checks(node, "commits"))?;
    Ok(GithubSummary {
        kind,
        number: node.get("number")?,
        title: node.get("title")?,
        state: match kind {
            GithubKind::Issue => issue_state(state, node.get("stateReason")?),
            GithubKind::Pull => pull_state(state),
        },
        draft: node.asked("isDraft")?,
        author,
        avatar_url,
        created_ms: node.time("createdAt")?,
        updated_ms: node.time("updatedAt")?,
        comments: node.count("comments")?,
        labels: node.all("labels", Node::read)?,
        url: node.get("url")?,
        checks: in_short(rollup.flatten())?,
        review: known(node.get("reviewDecision")?),
        session_id: None,
        outside: None,
    })
}

/// What holds the checks of the only commit in `page`, the last.
fn last_checks<'a>(node: Node<'a>, page: &str) -> Result<Option<Node<'a>>> {
    let commits = node.nodes(page)?;
    let Some(last) = commits.first() else {
        return Ok(None);
    };
    let commit = last.needed("commit")?;
    Ok(commit.node("statusCheckRollup"))
}

fn in_short(rollup: Option<Node>) -> Result<Option<ChecksSummary>> {
    let counts = rollup.map(|rollup| rollup.get("contexts")).transpose()?;
    Ok(counts.and_then(checks_summary))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RollupCounts {
    #[serde(default)]
    check_run_counts_by_state: Vec<StateCount>,
    #[serde(default)]
    status_context_counts_by_state: Vec<StateCount>,
}

#[derive(Deserialize)]
struct StateCount {
    state: String,
    count: u32,
}

/// Skipped, neutral and stale checks count as neither passed nor failed, as on GitHub.
fn check_state(word: &str) -> CheckState {
    match word {
        "SUCCESS" => CheckState::Success,
        "FAILURE" | "ERROR" | "TIMED_OUT" | "CANCELLED" | "STARTUP_FAILURE" | "ACTION_REQUIRED" => {
            CheckState::Failure
        }
        "PENDING" | "QUEUED" | "IN_PROGRESS" | "WAITING" | "REQUESTED" | "EXPECTED" => {
            CheckState::Pending
        }
        _ => CheckState::Neutral,
    }
}

fn checks_summary(counts: RollupCounts) -> Option<ChecksSummary> {
    let runs = counts.check_run_counts_by_state.iter();
    let all = runs.chain(&counts.status_context_counts_by_state);
    let count = |state| {
        let those = all.clone().filter(|it| check_state(&it.state) == state);
        those.map(|it| it.count).sum()
    };
    let (failed, pending) = (count(CheckState::Failure), count(CheckState::Pending));
    let passed = count(CheckState::Success);
    let state = if failed > 0 {
        CheckState::Failure
    } else if pending > 0 {
        CheckState::Pending
    } else if passed > 0 {
        CheckState::Success
    } else if count(CheckState::Neutral) > 0 {
        CheckState::Neutral
    } else {
        return None;
    };
    Some(ChecksSummary {
        state,
        passed,
        failed,
        pending,
    })
}

/// `None` for what is neither an issue nor a pull request.
fn item(node: Node) -> Result<Option<GithubSummary>> {
    let kind = match node.get("__typename")? {
        "Issue" => GithubKind::Issue,
        "PullRequest" => GithubKind::Pull,
        _ => return Ok(None),
    };
    row(node, kind).map(Some)
}

pub(super) fn page(data: Value) -> Result<KeptPage> {
    let data = Node(&data);
    let texts = data.all("search", row_texts)?;
    Ok(KeptPage {
        page: GithubPage {
            total: Node(&data.0["search"]).get("issueCount")?,
            items: data.all("search", item)?.into_iter().flatten().collect(),
            cursor: data.page_info("search")?.next(),
        },
        texts: texts.into_iter().flatten().collect(),
    })
}

/// `None` for a text of the signed-in account's. One of the repository's own workflows is `Allowed`,
/// a stranger's and one GitHub does not say it of is `Waiting`.
fn by_others(node: Node) -> Option<OutsideState> {
    let by = &node.0["author"];
    let by_workflow = by["__typename"] == "Bot" && by["login"] == "github-actions";
    match node.0["viewerDidAuthor"] == true {
        true => None,
        false if by_workflow => Some(OutsideState::Allowed),
        false => Some(OutsideState::Waiting),
    }
}

/// The same for a text of any repository. Another repository's workflows are strangers, and so is
/// whoever changed the text of somebody else.
fn by_others_in(node: Node, is_admin: bool) -> Option<OutsideState> {
    let (author, editor) = (&node.0["author"]["login"], &node.0["editor"]["login"]);
    let is_changed = editor.is_string() && editor != author;
    match by_others(node) {
        None if is_changed => Some(OutsideState::Waiting),
        Some(OutsideState::Allowed) if !is_admin => Some(OutsideState::Waiting),
        by => by,
    }
}

/// Whose the title of an item is, and their name: whoever gave it last.
fn title_by(node: Node, viewer: &str, is_admin: bool) -> Result<(Option<OutsideState>, String)> {
    let author = person(node.get("author")?).0;
    let renamed = match node.node("timelineItems") {
        Some(_) => node.nodes("timelineItems")?.pop(),
        None => None,
    };
    let Some(renamed) = renamed else {
        let by = match by_others(node) {
            Some(OutsideState::Allowed) if !is_admin => Some(OutsideState::Waiting),
            by => by,
        };
        return Ok((by, author));
    };
    let actor = &renamed.0["actor"];
    let by = match actor["login"].as_str() {
        Some(login) if !viewer.is_empty() && login.eq_ignore_ascii_case(viewer) => None,
        Some("github-actions") if is_admin && actor["__typename"] == "Bot" => {
            Some(OutsideState::Allowed)
        }
        _ => Some(OutsideState::Waiting),
    };
    Ok((by, person(renamed.get("actor")?).0))
}

/// The title of an item, with its description where that was asked for, or a comment on it.
#[derive(Debug, Clone)]
pub(crate) struct Written {
    pub is_comment: bool,
    pub kind: GithubKind,
    pub number: u32,
    /// `owner/repo`.
    pub repo: String,
    pub author: String,
    pub text: String,
    /// `None` for the signed-in account.
    pub by: Option<OutsideState>,
}

/// Each item with its comments, where those were asked for.
pub(super) fn written(data: Value, whole: bool, comments: bool) -> Result<Vec<Vec<Written>>> {
    let viewer = data["viewer"]["login"].as_str().unwrap_or_default();
    let nodes = data["nodes"].as_array().context(ODD)?;
    let read = nodes.iter().map(Node).map(|node| {
        let kind = match node.get("__typename")? {
            "Issue" => GithubKind::Issue,
            "PullRequest" => GithubKind::Pull,
            _ => anyhow::bail!("{ODD}, in `nodes`"),
        };
        let (title, body): (&str, String) = (node.get("title")?, node.asked("body")?);
        let repo = node.needed("repository")?;
        let is_admin = repo.asked("viewerCanAdminister")?;
        let (mut by, mut author) = title_by(node, viewer, is_admin)?;
        if whole {
            let its = by_others_in(node, is_admin);
            let is_worse = match by {
                None => its.is_some(),
                Some(OutsideState::Allowed) => its == Some(OutsideState::Waiting),
                Some(OutsideState::Waiting) => false,
            };
            if is_worse {
                let editor = node.0["editor"]["login"].as_str().map(str::to_owned);
                by = its;
                author = editor.unwrap_or(person(node.get("author")?).0);
            }
        }
        let item = Written {
            is_comment: false,
            kind,
            number: node.get("number")?,
            repo: repo.get("nameWithOwner")?,
            author,
            text: format!("{title}\n\n{body}"),
            by,
        };
        let mut said = Vec::new();
        if comments {
            said = all_of(node, "comments")?;
            if kind == GithubKind::Pull {
                for review in all_of(node, "reviews")? {
                    said.push(review);
                    said.extend(all_of(review, "comments")?);
                }
            }
        }
        let said = said.into_iter().map(|comment| {
            Ok(Written {
                is_comment: true,
                author: person(comment.get("author")?).0,
                text: comment.get("body")?,
                by: by_others_in(comment, is_admin),
                ..item.clone()
            })
        });
        let said: Vec<Written> = said.collect::<Result<_>>()?;
        Ok(std::iter::once(item.clone()).chain(said).collect())
    });
    read.collect()
}

/// What `page` lists, which has to be all there is.
fn all_of<'a>(node: Node<'a>, page: &str) -> Result<Vec<Node<'a>>> {
    let nodes = node.nodes(page)?;
    let is_all = node.count(page)? as usize == nodes.len();
    is_all
        .then_some(nodes)
        .context("There are too many to look at.")
}

/// What others wrote of an item in a list.
fn row_texts(node: Node) -> Result<Option<RowTexts>> {
    let kind = match node.get("__typename")? {
        "Issue" => GithubKind::Issue,
        "PullRequest" => GithubKind::Pull,
        _ => return Ok(None),
    };
    let text = |node: Node, id: &str, title: &str| -> Result<Option<Text>> {
        let Some(by) = by_others(node) else {
            return Ok(None);
        };
        Ok(Some(Text {
            id: id.to_owned(),
            author: person(node.get("author")?).0,
            title: title.to_owned(),
            markdown: node.asked("body")?,
            by_workflow: by == OutsideState::Allowed,
        }))
    };
    let mut texts: Vec<Text> = text(node, outside::BODY, node.get("title")?)?
        .into_iter()
        .collect();
    if node.node("newest").is_some() {
        for comment in node.nodes("newest")? {
            texts.extend(text(comment, comment.get("id")?, "")?);
        }
    }
    let number = node.get("number")?;
    Ok(Some(RowTexts {
        kind,
        number,
        texts,
    }))
}

/// An issue Claude may take by itself.
pub(super) struct Candidate {
    pub summary: GithubSummary,
    /// Empty when it was not asked for.
    pub body: String,
    /// What others wrote of it.
    pub texts: Option<RowTexts>,
}

/// The issues Claude may take by itself, and where the next page starts.
pub(super) fn candidates(data: Value) -> Result<(Vec<Candidate>, Option<String>)> {
    let repo = repository(&data)?;
    let mut issues = Vec::new();
    for issue in repo.listed("issues")? {
        // Claude does what one says without the owner looking on, so a stranger's is never one.
        if by_others(issue) == Some(OutsideState::Waiting) {
            continue;
        }
        let body = issue.0["body"].as_str();
        issues.push(Candidate {
            summary: row(issue, GithubKind::Issue)?,
            body: body.unwrap_or_default().to_owned(),
            texts: match body {
                Some(_) => row_texts(issue)?,
                None => None,
            },
        });
    }
    Ok((issues, repo.page_info("issues")?.next()))
}

/// `None` when the repository has no issue or pull request of that number.
pub(super) fn summary(data: Value) -> Result<Option<(GithubSummary, Vec<RowTexts>)>> {
    let repo = repository(&data)?;
    let found = repo.one("issueOrPullRequest", item)?.flatten();
    let texts = repo.one("issueOrPullRequest", row_texts)?.flatten();
    Ok(found.map(|summary| (summary, texts.into_iter().collect())))
}

pub(super) fn counts(data: Value) -> Result<GithubCounts> {
    let repo = repository(&data)?;
    Ok(GithubCounts {
        issues: repo.count("issues")?,
        pulls: repo.count("pullRequests")?,
    })
}

/// `None` for an empty repository.
fn default_branch(repo: Node) -> Result<Option<String>> {
    repo.one("defaultBranchRef", |branch| branch.get("name"))
}

pub(super) fn meta(data: Value) -> Result<GithubMeta> {
    let viewer: Login = Node(&data).get("viewer")?;
    let repo = repository(&data)?;
    Ok(GithubMeta {
        labels: repo.all("labels", Node::read)?,
        milestones: repo.any("milestones", milestone)?,
        assignees: repo.logins("assignableUsers")?,
        default_branch: default_branch(repo)?.unwrap_or_default(),
        viewer: viewer.login,
        viewer_avatar_url: viewer.avatar_url,
    })
}

/// `#n title`, with the repository in front when it is another one than `repo`.
fn subject(other: Option<Node>, repo: &str) -> Result<Option<String>> {
    let Some(other) = other else {
        return Ok(None);
    };
    let Some(number) = other.get::<Option<u32>>("number")? else {
        return Ok(None);
    };
    let title: Option<&str> = other.get("title")?;
    let there = other.one("repository", |it| it.get::<&str>("nameWithOwner"))?;
    let there = there.filter(|there| !there.eq_ignore_ascii_case(repo));
    Ok(Some(format!(
        "{}#{number} {}",
        there.unwrap_or_default(),
        title.unwrap_or_default()
    )))
}

/// What happened to issue or pull request `number` of `repo`, who did it and when.
fn event(node: Node, kind: GithubEventKind, repo: &str, number: u32) -> Result<TimelineEntry> {
    use GithubEventKind as Kind;
    let named = |field| subject(node.node(field), repo);
    // A user has a login, a team a name.
    let someone = |field: &str| {
        let someone = &node.0[field];
        let name = someone["login"].as_str().or(someone["name"].as_str());
        name.map(str::to_owned)
    };
    let label = node.node("label").map(Node::read::<GithubLabel>);
    let (label, color) = label.transpose()?.map(|it| (it.name, it.color)).unzip();
    let actor: Option<Login> = node.get("actor")?;
    let (actor, avatar_url) = actor.map(|it| (it.login, it.avatar_url)).unzip();
    Ok(TimelineEntry::Event(GithubEvent {
        kind,
        actor,
        avatar_url: avatar_url.flatten(),
        at_ms: node.time("createdAt")?,
        subject: match kind {
            Kind::Labeled | Kind::Unlabeled => label,
            Kind::Assigned | Kind::Unassigned => someone("assignee"),
            Kind::ReviewRequested => someone("requestedReviewer"),
            Kind::Closed => {
                let of = named("duplicateOf")?;
                closed_as("CLOSED", node.get("stateReason")?).and_then(|it| closed_words(it, of))
            }
            Kind::Referenced => named("source")?,
            // Either end may be this item; the subject is the other one.
            Kind::Connected => {
                let source = node.node("source");
                let source = source.filter(|source| source.0["number"] != number);
                subject(source.or(node.node("subject")), repo)?
            }
            Kind::SubIssueAdded | Kind::SubIssueRemoved => named("subIssue")?,
            Kind::Renamed => node.get("currentTitle")?,
            Kind::Milestoned | Kind::Demilestoned => node.get("milestoneTitle")?,
            Kind::Merged => node.one("commit", |commit| commit.get("abbreviatedOid"))?,
            Kind::Reopened | Kind::Locked | Kind::Unlocked | Kind::Pinned | Kind::Unpinned => None,
        },
        color,
    }))
}

/// The comments of review threads, by the review each belongs to.
type Threads<'a> = HashMap<&'a str, Vec<GithubReviewComment>>;

/// `None` for a review still being written, which is the viewer's own and not sent yet.
fn review(node: Node, threads: &mut Threads) -> Result<Option<TimelineEntry>> {
    let Some(state) = known::<ReviewState>(node.get("state")?) else {
        return Ok(None);
    };
    let (author, avatar_url) = person(node.get("author")?);
    let submitted: Option<&str> = node.get("submittedAt")?;
    Ok(Some(TimelineEntry::Review(GithubReview {
        id: node.get("id")?,
        author,
        avatar_url,
        state,
        submitted_ms: time_ms(submitted.map_or_else(|| node.get("createdAt"), Ok)?),
        body_html: node.get("bodyHTML")?,
        markdown: node.get("body")?,
        around: GithubAround {
            // GitHub keeps a review once it was sent.
            can_delete: false,
            ..around_a_comment(node)?
        },
        comments: threads.remove(node.get::<&str>("id")?).unwrap_or_default(),
    })))
}

fn comment(node: Node) -> Result<TimelineEntry> {
    let (author, avatar_url) = person(node.get("author")?);
    Ok(TimelineEntry::Comment(GithubComment {
        id: node.get("id")?,
        author,
        avatar_url,
        association: node.get("authorAssociation")?,
        created_ms: node.time("createdAt")?,
        body_html: node.get("bodyHTML")?,
        markdown: node.get("body")?,
        around: around_a_comment(node)?,
    }))
}

/// How an event says why an issue was closed; nothing for one that is simply done. `of` is the issue
/// it repeats.
pub(crate) fn closed_words(closed_as: GithubClosedAs, of: Option<String>) -> Option<String> {
    match (closed_as, of) {
        (GithubClosedAs::Completed, _) => None,
        (GithubClosedAs::NotPlanned, _) => Some("not planned".into()),
        (GithubClosedAs::Duplicate, None) => Some("a duplicate".into()),
        (GithubClosedAs::Duplicate, Some(of)) => Some(format!("a duplicate of {of}")),
    }
}

fn entry_ms(entry: &TimelineEntry) -> i64 {
    match entry {
        TimelineEntry::Comment(comment) => comment.created_ms,
        TimelineEntry::Event(event) => event.at_ms,
        TimelineEntry::Review(review) => review.submitted_ms,
    }
}

/// What happened to `item`, an issue or a pull request of `repo`.
fn timeline(repo: Node, item: Node, mut threads: Threads) -> Result<Vec<TimelineEntry>> {
    use GithubEventKind as Kind;
    let (repo, number) = (repo.get("nameWithOwner")?, item.get("number")?);
    let mut entries = Vec::new();
    for node in item.nodes("timelineItems")? {
        let kind = match node.get("__typename")? {
            "IssueComment" => {
                entries.push(comment(node)?);
                continue;
            }
            "PullRequestReview" => {
                entries.extend(review(node, &mut threads)?);
                continue;
            }
            "LabeledEvent" => Kind::Labeled,
            "UnlabeledEvent" => Kind::Unlabeled,
            "AssignedEvent" => Kind::Assigned,
            "UnassignedEvent" => Kind::Unassigned,
            "ClosedEvent" => Kind::Closed,
            "ReopenedEvent" => Kind::Reopened,
            "CrossReferencedEvent" => Kind::Referenced,
            "ConnectedEvent" => Kind::Connected,
            "MergedEvent" => Kind::Merged,
            "ReviewRequestedEvent" => Kind::ReviewRequested,
            "RenamedTitleEvent" => Kind::Renamed,
            "MilestonedEvent" => Kind::Milestoned,
            "DemilestonedEvent" => Kind::Demilestoned,
            "LockedEvent" => Kind::Locked,
            "UnlockedEvent" => Kind::Unlocked,
            "PinnedEvent" => Kind::Pinned,
            "UnpinnedEvent" => Kind::Unpinned,
            "SubIssueAddedEvent" => Kind::SubIssueAdded,
            "SubIssueRemovedEvent" => Kind::SubIssueRemoved,
            _ => continue,
        };
        entries.push(event(node, kind, repo, number)?);
    }
    // Stable, so entries of the same second keep GitHub's order.
    entries.sort_by_key(entry_ms);
    Ok(entries)
}

/// What is missing from `item`'s timeline, of which `entries` were read.
fn left_out(item: Node, entries: &[TimelineEntry]) -> Result<Option<GithubLeftOut>> {
    if !item.is_cut("timelineItems")? {
        return Ok(None);
    }
    let here = item.listed("timelineItems")?;
    let newest = item.needed("timelineItems")?.get::<usize>("oldest")?;
    let newest = here.get(newest..).unwrap_or_default().iter();
    // Some kinds of entry are not shown, so the place is found by when the newest begin.
    let begins = newest.filter_map(|node| node.time("createdAt").ok()).min();
    let after = begins.map_or(entries.len(), |begins| {
        entries.partition_point(|entry| entry_ms(entry) < begins)
    });
    let count = item.count("timelineItems")?;
    Ok(Some(GithubLeftOut {
        count: count.saturating_sub(here.len() as u32),
        after: after as u32,
    })
    .filter(|it| it.count > 0))
}

/// `None` when the repository has no issue of that number.
pub(super) fn issue(data: Value) -> Result<Option<GithubIssue>> {
    let repo = repository(&data)?;
    repo.one("issue", |node| {
        let timeline = timeline(repo, node, Threads::new())?;
        Ok(GithubIssue {
            summary: row(node, GithubKind::Issue)?,
            body_html: node.get("bodyHTML")?,
            markdown: node.get("body")?,
            around: around(node)?,
            details: details(node)?,
            pinned: node.asked("isPinned")?,
            closed_as: closed_as(node.get("state")?, node.get("stateReason")?),
            duplicate_of: node.one("duplicateOf", issue_link)?,
            parent: node.one("parent", issue_link)?,
            sub_issues: node.any("subIssues", issue_link)?,
            assignees: node.logins("assignees")?,
            left_out: left_out(node, &timeline)?,
            timeline,
            more_on_github: node.is_cut("timelineItems")?,
            linked: node.any("closedByPullRequestsReferences", |it| pull_link(it, None))?,
        })
    })
}

fn commit(node: Node) -> Result<GithubCommit> {
    let commit = node.needed("commit")?;
    let author = &commit.0["author"];
    let author = author["user"]["login"].as_str().or(author["name"].as_str());
    Ok(GithubCommit {
        sha: commit.get("oid")?,
        headline: commit.get("messageHeadline")?,
        author: author.unwrap_or(GHOST).to_owned(),
        committed_ms: commit.time("committedDate")?,
    })
}

fn check(node: Node) -> Result<Option<GithubCheck>> {
    Ok(Some(match node.get("__typename")? {
        "CheckRun" => {
            let name: &str = node.get("name")?;
            let workflow = &node.0["checkSuite"]["workflowRun"]["workflow"]["name"];
            let conclusion: Option<&str> = node.get("conclusion")?;
            GithubCheck {
                // GitHub shows a workflow's job under the workflow's name.
                name: match workflow.as_str() {
                    Some(workflow) => format!("{workflow} / {name}"),
                    None => name.to_owned(),
                },
                state: match node.get("status")? {
                    "COMPLETED" => check_state(conclusion.unwrap_or_default()),
                    _ => CheckState::Pending,
                },
                started_ms: node.time_if_any("startedAt")?,
                completed_ms: node.time_if_any("completedAt")?,
                url: node.get("detailsUrl")?,
            }
        }
        "StatusContext" => GithubCheck {
            name: node.get("context")?,
            state: check_state(node.get("state")?),
            started_ms: node.time_if_any("createdAt")?,
            completed_ms: None,
            url: node.get("targetUrl")?,
        },
        _ => return Ok(None),
    }))
}

fn review_comment(node: Node) -> Result<GithubReviewComment> {
    Ok(GithubReviewComment {
        id: node.get("id")?,
        author: person(node.get("author")?).0,
        path: node.get("path")?,
        line: node.get("line")?,
        diff_hunk: node.get("diffHunk")?,
        body_html: node.get("bodyHTML")?,
        markdown: node.get("body")?,
        around: around_a_comment(node)?,
        created_ms: node.time("createdAt")?,
    })
}

/// Each thread under the review its first comment belongs to, replies included: GitHub keeps a
/// reply in a review of its own and leaves that review out of the timeline. `true` when a
/// thread or a thread's comments were cut short.
fn threads(pull: Node) -> Result<(Threads, bool)> {
    let mut by_review = Threads::new();
    let mut cut = pull.is_cut("reviewThreads")?;
    for thread in pull.nodes("reviewThreads")? {
        cut |= thread.is_cut("comments")?;
        let comments = thread.nodes("comments")?;
        let first = comments
            .first()
            .and_then(|first| first.node("pullRequestReview"));
        let Some(review) = first else {
            continue;
        };
        let list = by_review.entry(review.get("id")?).or_default();
        for comment in comments {
            list.push(review_comment(comment)?);
        }
    }
    Ok((by_review, cut))
}

fn checks(rollup: Option<Node>) -> Result<Vec<GithubCheck>> {
    let checks = rollup.map(|rollup| rollup.all("contexts", check));
    let checks = checks.transpose()?.unwrap_or_default();
    Ok(checks.into_iter().flatten().collect())
}

/// `None` when the repository has no pull request of that number.
pub(super) fn pull_checks(data: Value) -> Result<Option<GithubPullChecks>> {
    repository(&data)?.one("pullRequest", |node| {
        let rollup = last_checks(node, "lastCommit")?;
        Ok(GithubPullChecks {
            summary: in_short(rollup)?,
            checks: checks(rollup)?,
        })
    })
}

/// `None` when the repository has no pull request of that number.
pub(super) fn pull_now(data: Value) -> Result<Option<PullNow>> {
    repository(&data)?.one("pullRequest", |node| {
        let rollup = last_checks(node, "lastCommit")?;
        Ok(PullNow {
            state: pull_state(node.get("state")?),
            head: node.get("headRefOid")?,
            cross_repo: node.get("isCrossRepository")?,
            checks: GithubPullChecks {
                summary: in_short(rollup)?,
                checks: checks(rollup)?,
            },
        })
    })
}

/// `None` when the repository has no pull request of that number.
pub(super) fn pull(data: Value) -> Result<Option<GithubPull>> {
    let repo = repository(&data)?;
    repo.one("pullRequest", |node| {
        let rollup = last_checks(node, "lastCommit")?;
        let (threads, mut cut) = threads(node)?;
        cut |= node.is_cut("timelineItems")? || node.is_cut("allCommits")?;
        if let Some(rollup) = rollup {
            cut |= rollup.is_cut("contexts")?;
        }
        let timeline = timeline(repo, node, threads)?;
        let from_fork: bool = node.get("isCrossRepository")?;
        let owner: Option<Login> = node.get("headRepositoryOwner")?;
        Ok(GithubPull {
            summary: row(node, GithubKind::Pull)?,
            body_html: node.get("bodyHTML")?,
            markdown: node.get("body")?,
            around: around(node)?,
            details: details(node)?,
            assignees: node.logins("assignees")?,
            left_out: left_out(node, &timeline)?,
            timeline,
            more_on_github: cut,
            base: node.get("baseRefName")?,
            head: node.get("headRefName")?,
            head_owner: owner.filter(|_| from_fork).map(|owner| owner.login),
            additions: node.get("additions")?,
            deletions: node.get("deletions")?,
            changed_files: node.get("changedFiles")?,
            commits: node.all("allCommits", commit)?,
            checks: checks(rollup)?,
        })
    })
}

#[derive(Deserialize)]
struct RestFile {
    filename: String,
    status: String,
    additions: u32,
    deletions: u32,
    patch: Option<String>,
    previous_filename: Option<String>,
    sha: Option<String>,
}

/// Reads what `gh api --paginate` printed for a pull request's files: one array per page.
fn rest_files(stdout: &[u8]) -> Result<Vec<RestFile>> {
    let mut files = Vec::new();
    for page in serde_json::Deserializer::from_slice(stdout).into_iter::<Vec<RestFile>>() {
        files.extend(page.context("GitHub's list of changed files could not be read")?);
    }
    Ok(files)
}

pub(super) fn files(stdout: &[u8]) -> Result<Vec<FileDiff>> {
    Ok(rest_files(stdout)?.into_iter().map(file_diff).collect())
}

pub(super) fn changed(stdout: &[u8]) -> Result<Vec<Changed>> {
    let read = |file: RestFile| Changed {
        change: change_of(&file.status),
        path: file.filename,
        was: file.previous_filename,
        blob: file.sha,
    };
    Ok(rest_files(stdout)?.into_iter().map(read).collect())
}

/// What each path holds: how the file is kept, and Git's id of what is in it.
pub(super) type Tree = HashMap<String, (String, String)>;

/// `None` when GitHub left some of it out.
pub(super) fn tree(stdout: &[u8]) -> Result<Option<Tree>> {
    #[derive(Deserialize)]
    struct Entry {
        path: String,
        mode: String,
        r#type: String,
        sha: String,
    }
    #[derive(Deserialize)]
    struct Listed {
        tree: Vec<Entry>,
        truncated: bool,
    }
    let said: Listed = serde_json::from_slice(stdout).context(ODD)?;
    let files = said.tree.into_iter().filter(|it| it.r#type != "tree");
    let files = files.map(|it| (it.path, (it.mode, it.sha)));
    Ok((!said.truncated).then(|| files.collect()))
}

/// What changed from one tree to another. A renamed file is a deleted one and a new one.
pub(super) fn between(before: &Tree, after: &Tree) -> Vec<Changed> {
    let file = |path: &String, change, blob: &String| Changed {
        path: path.clone(),
        was: None,
        change,
        blob: Some(blob.clone()),
    };
    let there = after.iter().filter_map(|(path, its)| {
        let change = match before.get(path) {
            Some(had) if had == its => return None,
            Some(_) => FileChange::Modified,
            None => FileChange::Added,
        };
        Some(file(path, change, &its.1))
    });
    let gone = before.iter().filter(|(path, _)| !after.contains_key(*path));
    let gone = gone.map(|(path, (_, blob))| file(path, FileChange::Deleted, blob));
    let mut found: Vec<Changed> = there.chain(gone).collect();
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

fn change_of(status: &str) -> FileChange {
    match status {
        "added" | "copied" => FileChange::Added,
        "removed" => FileChange::Deleted,
        "renamed" => FileChange::Renamed,
        _ => FileChange::Modified,
    }
}

/// GitHub leaves the patch out of a binary file, whose counts are zero, and of one too large
/// to send, which keeps its counts and is marked cut.
fn file_diff(file: RestFile) -> FileDiff {
    let change = change_of(&file.status);
    let (hunks, truncated) = match &file.patch {
        Some(patch) => changes::patch_hunks(patch),
        None => (Vec::new(), file.additions + file.deletions > 0),
    };
    FileDiff {
        path: file.filename,
        old_path: file
            .previous_filename
            .filter(|_| change == FileChange::Renamed),
        change,
        added: file.additions,
        removed: file.deletions,
        hunks,
        truncated,
    }
}

/// The account `gh auth status` names, the active one when it lists several.
pub(super) fn signed_in_login(text: &str) -> Option<String> {
    let mut first = None;
    let mut last = None;
    for line in text.lines() {
        let line = line.trim();
        let named = [
            "Logged in to github.com account ",
            "Logged in to github.com as ",
        ]
        .iter()
        .find_map(|marker| line.split_once(marker).map(|(_, rest)| rest));
        if let Some(rest) = named {
            let login = rest.split_whitespace().next().map(str::to_owned);
            first = first.or_else(|| login.clone());
            last = login;
        } else if line.contains("Active account: true")
            && let Some(login) = last.take()
        {
            return Some(login);
        }
    }
    first
}

/// Milliseconds since 1970 of one of GitHub's times, such as `2026-11-27T11:48:11Z`; 0 when it
/// is not one.
pub(super) fn time_ms(text: &str) -> i64 {
    parse_time(text).unwrap_or_else(|| {
        tracing::warn!("GitHub sent a time Feresa cannot read: {text}");
        0
    })
}

fn parse_time(text: &str) -> Option<i64> {
    let (date, clock) = text.strip_suffix('Z')?.split_once('T')?;
    let (clock, fraction) = clock.split_once('.').unwrap_or((clock, ""));
    let three = |text: &str, between: char| -> Option<[i64; 3]> {
        let parts = text.splitn(3, between).map(|part| part.parse().ok());
        parts.collect::<Option<Vec<i64>>>()?.try_into().ok()
    };
    let [year, month, day] = three(date, '-')?;
    let [hour, minute, second] = three(clock, ':')?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let millis = format!("{fraction:0<3}").get(..3)?.parse::<i64>().ok()?;
    let seconds = days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second;
    Some(seconds * 1000 + millis)
}

/// `None` when the repository has no pull request of that number.
pub(super) fn head(data: Value) -> Result<Option<PullHead>> {
    repository(&data)?.one("pullRequest", |node| {
        Ok(PullHead {
            branch: node.get("headRefName")?,
            base: node.get("baseRefName")?,
            cross_repo: node.get("isCrossRepository")?,
            commit: node.asked("headRefOid")?,
            by_workflow: by_others(node) == Some(OutsideState::Allowed),
            by: match by_others(node) {
                Some(_) => Some(person(node.get("author")?).0),
                None => None,
            },
        })
    })
}

/// Where the code of a pull request comes from.
pub(super) struct HeadBranch {
    /// `None` once that repository is gone.
    pub from: Option<GithubRepo>,
    pub branch: String,
    /// The newest commit.
    pub now: String,
    /// The commits it has, and those that were its newest until something else was pushed over them.
    pub commits: Vec<String>,
}

pub(super) fn head_branch(data: Value) -> Result<Option<HeadBranch>> {
    repository(&data)?.one("pullRequest", |node| {
        let from = node.0["headRepository"]["nameWithOwner"].as_str();
        let list = |of: &str| node.0[of]["nodes"].as_array().into_iter().flatten();
        let own = list("commits").map(|it| &it["commit"]);
        let over = list("timelineItems").flat_map(|it| [&it["beforeCommit"], &it["afterCommit"]]);
        let commits = own.chain(over).filter_map(|it| it["oid"].as_str());
        Ok(HeadBranch {
            from: from.and_then(crate::guard::github_repo),
            branch: node.get("headRefName")?,
            now: node.get("headRefOid")?,
            commits: commits.map(str::to_owned).collect(),
        })
    })
}

/// `None` for a pull request that is not merged, or whose merge GitHub has no commit of.
fn merge(node: Node<'_>) -> Result<Option<Merge>> {
    let commit = node.0["mergeCommit"]["oid"].as_str();
    let Some(commit) = commit.filter(|_| node.0["merged"] == true) else {
        return Ok(None);
    };
    let commits = node.nodes("commits")?.into_iter();
    let commits = commits.filter_map(|it| it.0["commit"]["oid"].as_str().map(str::to_owned));
    Ok(Some(Merge {
        commit: commit.to_owned(),
        head: node.get("headRefOid")?,
        commits: commits.collect(),
    }))
}

pub(super) fn merged(data: Value) -> Result<Option<Merge>> {
    Ok(repository(&data)?.one("pullRequest", merge)?.flatten())
}

/// None for a commit that GitHub does not have.
pub(super) fn merged_with(data: Value) -> Result<Vec<Merge>> {
    let found = repository(&data)?.one("object", |commit| {
        commit.all("associatedPullRequests", merge)
    })?;
    Ok(found.unwrap_or_default().into_iter().flatten().collect())
}

/// The pull requests from this repository's own branch; one from a fork's branch of the same name
/// is not this branch's.
fn own_pulls(repo: Node<'_>) -> Result<Vec<Node<'_>>> {
    let mut pulls = repo.nodes("pullRequests")?;
    pulls.retain(|pull| pull.0["isCrossRepository"] != true);
    Ok(pulls)
}

pub(super) struct Preview {
    pub base: String,
    pub existing: Option<GithubLink>,
}

/// The default branch, and the open pull request from the branch asked about.
pub(super) fn preview(data: Value) -> Result<Preview> {
    let repo = repository(&data)?;
    let existing = own_pulls(repo)?.into_iter().next();
    let existing = existing.map(|pull| pull_link(pull, Some(GithubState::Open)));
    Ok(Preview {
        base: default_branch(repo)?.unwrap_or_default(),
        existing: existing.transpose()?,
    })
}

pub(super) struct BranchPulls {
    pub default_branch: Option<String>,
    /// The newest open pull request from the branch in this repository, else the newest of any
    /// state. `None` on the default branch, which pull requests go into rather than come from.
    pub pull: Option<GithubLink>,
}

/// Reads GitHub's pull requests from `branch`, which it answers newest first.
pub(super) fn branch_pulls(data: Value, branch: &str) -> Result<BranchPulls> {
    let repo = repository(&data)?;
    let default_branch = default_branch(repo)?;
    let mut pulls = own_pulls(repo)?;
    if default_branch.as_deref() == Some(branch) {
        pulls.clear();
    }
    let open = pulls.iter().find(|pull| pull.0["state"] == "OPEN");
    let mut pull = None;
    if let Some(&found) = open.or(pulls.first()) {
        let state = pull_state(found.asked("state")?);
        let head = Some(branch.to_owned());
        let link = pull_link(found, Some(state))?;
        pull = Some(GithubLink { head, ..link });
    }
    Ok(BranchPulls {
        default_branch,
        pull,
    })
}

/// An issue or pull request as GitHub's REST API answers for one it made.
pub(super) fn rest_link(kind: GithubKind, value: Value) -> Result<GithubLink> {
    link(Node(&value), "html_url", kind, None)
}

/// A comment the signed-in account just made.
pub(super) fn rest_comment(value: Value) -> Result<GithubComment> {
    let comment = Node(&value);
    let (author, avatar_url) = person(comment.get("user")?);
    Ok(GithubComment {
        // The node id, as the timeline's comments carry.
        id: comment.get("node_id")?,
        author,
        avatar_url,
        association: comment.get("author_association")?,
        created_ms: comment.time("created_at")?,
        body_html: comment.asked("body_html")?,
        markdown: comment.get("body")?,
        around: GithubAround {
            can_react: true,
            can_edit: true,
            can_delete: true,
            url: comment.get("html_url")?,
            ..GithubAround::default()
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_times_read_as_milliseconds() {
        assert_eq!(time_ms("1970-01-01T00:00:00Z"), 0);
        assert_eq!(time_ms("2026-12-20T02:47:20Z"), 1_797_734_840_000);
        assert_eq!(time_ms("2026-12-20T02:47:20.5Z"), 1_797_734_840_500);
        assert_eq!(time_ms("2024-02-29T23:59:59Z"), 1_709_251_199_000);
        assert_eq!(time_ms("yesterday"), 0);
        assert_eq!(time_ms("2026-13-01T00:00:00Z"), 0);
    }

    #[test]
    fn checks_count_like_github() {
        let counts = |runs: &[(&str, u32)], statuses: &[(&str, u32)]| RollupCounts {
            check_run_counts_by_state: runs
                .iter()
                .map(|(state, count)| StateCount {
                    state: (*state).into(),
                    count: *count,
                })
                .collect(),
            status_context_counts_by_state: statuses
                .iter()
                .map(|(state, count)| StateCount {
                    state: (*state).into(),
                    count: *count,
                })
                .collect(),
        };
        let summary = |state, passed, failed, pending| {
            Some(ChecksSummary {
                state,
                passed,
                failed,
                pending,
            })
        };
        assert_eq!(checks_summary(counts(&[("SUCCESS", 0)], &[])), None);
        assert_eq!(
            checks_summary(counts(
                &[("SUCCESS", 3), ("IN_PROGRESS", 1)],
                &[("PENDING", 1)]
            )),
            summary(CheckState::Pending, 3, 0, 2)
        );
        assert_eq!(
            checks_summary(counts(
                &[("SUCCESS", 3), ("TIMED_OUT", 1)],
                &[("PENDING", 1)]
            )),
            summary(CheckState::Failure, 3, 1, 1)
        );
        assert_eq!(
            checks_summary(counts(&[("SKIPPED", 4)], &[])),
            summary(CheckState::Neutral, 0, 0, 0)
        );
        assert_eq!(
            checks_summary(counts(&[], &[("SUCCESS", 2), ("ERROR", 1)])),
            summary(CheckState::Failure, 2, 1, 0)
        );
    }

    #[test]
    fn the_active_account_is_the_login() {
        let two = "github.com\n  \u{2713} Logged in to github.com account first (keyring)\n  - Active account: false\n  \u{2713} Logged in to github.com account second (keyring)\n  - Active account: true\n";
        assert_eq!(signed_in_login(two).as_deref(), Some("second"));
        let old = "github.com\n  \u{2713} Logged in to github.com as octocat (oauth_token)\n";
        assert_eq!(signed_in_login(old).as_deref(), Some("octocat"));
        assert_eq!(
            signed_in_login("You are not logged into any GitHub hosts."),
            None
        );
    }

    #[test]
    fn a_branch_is_matched_to_its_newest_open_pull_request_else_its_newest() {
        // Newest first, as asked; each is (number, state, from a fork).
        let answer = |pulls: &[(u32, &str, bool)]| {
            let nodes: Vec<Value> = pulls
                .iter()
                .map(|&(number, state, fork)| {
                    serde_json::json!({
                        "number": number,
                        "title": format!("#{number}"),
                        "url": format!("https://github.com/acme/app/pull/{number}"),
                        "state": state,
                        "isCrossRepository": fork,
                    })
                })
                .collect();
            serde_json::json!({ "repository": {
                "defaultBranchRef": { "name": "main" },
                "pullRequests": { "nodes": nodes },
            } })
        };
        let picked = |branch: &str, pulls: &[(u32, &str, bool)]| {
            let found = branch_pulls(answer(pulls), branch).unwrap();
            assert_eq!(found.default_branch.as_deref(), Some("main"));
            found.pull.map(|link| {
                assert_eq!(link.head.as_deref(), Some(branch));
                (link.number, link.state.unwrap())
            })
        };
        use GithubState::*;
        assert_eq!(picked("fix", &[]), None);
        assert_eq!(
            picked("fix", &[(9, "MERGED", false), (8, "OPEN", false)]),
            Some((8, Open))
        );
        assert_eq!(
            picked("fix", &[(9, "CLOSED", false), (8, "MERGED", false)]),
            Some((9, Closed))
        );
        // A fork's branch of the same name is another branch.
        assert_eq!(
            picked("fix", &[(9, "OPEN", true), (8, "MERGED", false)]),
            Some((8, Merged))
        );
        assert_eq!(picked("fix", &[(9, "OPEN", true)]), None);
        // Pull requests go into the default branch; one from it is no session's.
        assert_eq!(picked("main", &[(9, "OPEN", false)]), None);
    }
}
