//! GitHub's answers, read into what the window shows.

use std::collections::HashMap;

use anyhow::Context;
use feresa_protocol::{
    CheckState, ChecksSummary, FileChange, FileDiff, GithubAround, GithubCheck, GithubClosedAs,
    GithubComment, GithubCommit, GithubCounts, GithubDetails, GithubEvent, GithubEventKind,
    GithubIssue, GithubKind, GithubLabel, GithubLink, GithubMeta, GithubMilestone, GithubPage,
    GithubPull, GithubPullChecks, GithubReaction, GithubReactionKind, GithubReview,
    GithubReviewComment, GithubState, GithubSummary, ReviewDecision, ReviewState, TimelineEntry,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::backup::days_from_civil;
use crate::changes;
use crate::worktrees::PullHead;

/// What GitHub calls an account that no longer exists.
const GHOST: &str = "ghost";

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

fn login(actor: Option<Login>) -> String {
    person(actor).0
}

/// What stands beside a text, and the text itself as written.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct AroundNode {
    body: Option<String>,
    url: Option<String>,
    last_edited_at: Option<String>,
    viewer_did_author: bool,
    viewer_can_update: bool,
    viewer_can_delete: bool,
    viewer_can_react: bool,
    reaction_groups: Option<Vec<ReactionGroup>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReactionGroup {
    content: String,
    viewer_has_reacted: bool,
    reactors: Count,
}

impl ReactionGroup {
    fn reaction(self) -> Option<GithubReaction> {
        use GithubReactionKind as Kind;
        let kind = match self.content.as_str() {
            "THUMBS_UP" => Kind::ThumbsUp,
            "THUMBS_DOWN" => Kind::ThumbsDown,
            "LAUGH" => Kind::Laugh,
            "HOORAY" => Kind::Hooray,
            "CONFUSED" => Kind::Confused,
            "HEART" => Kind::Heart,
            "ROCKET" => Kind::Rocket,
            "EYES" => Kind::Eyes,
            _ => return None,
        };
        (self.reactors.total_count > 0).then_some(GithubReaction {
            kind,
            count: self.reactors.total_count,
            mine: self.viewer_has_reacted,
        })
    }
}

impl AroundNode {
    /// GitHub lets a repository's owner rewrite what others said there; the window offers it only
    /// for the account's own words.
    fn of_a_comment(self) -> (Option<String>, GithubAround) {
        let own = self.viewer_did_author;
        let (body, around) = self.of_an_item();
        let can_edit = around.can_edit && own;
        (body, GithubAround { can_edit, ..around })
    }

    fn of_an_item(self) -> (Option<String>, GithubAround) {
        let groups = self.reaction_groups.unwrap_or_default().into_iter();
        let around = GithubAround {
            reactions: groups.filter_map(ReactionGroup::reaction).collect(),
            edited: self.last_edited_at.is_some(),
            can_react: self.viewer_can_react,
            can_edit: self.viewer_can_update,
            can_delete: self.viewer_can_delete,
            url: self.url,
        };
        (self.body, around)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MilestoneNode {
    number: u32,
    title: String,
    #[serde(default)]
    progress_percentage: f64,
}

impl From<MilestoneNode> for GithubMilestone {
    fn from(milestone: MilestoneNode) -> Self {
        GithubMilestone {
            number: milestone.number,
            title: milestone.title,
            done_percent: milestone.progress_percentage.clamp(0.0, 100.0) as u32,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct DetailsNode {
    milestone: Option<MilestoneNode>,
    locked: bool,
    viewer_subscription: Option<String>,
    viewer_can_label: bool,
}

impl From<DetailsNode> for GithubDetails {
    fn from(node: DetailsNode) -> Self {
        GithubDetails {
            milestone: node.milestone.map(Into::into),
            locked: node.locked,
            subscribed: node.viewer_subscription.as_deref() == Some("SUBSCRIBED"),
            can_manage: node.viewer_can_label,
        }
    }
}

/// Another issue, named with how it stands.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OtherIssue {
    number: u32,
    title: String,
    url: String,
    state: String,
    state_reason: Option<String>,
}

impl From<OtherIssue> for GithubLink {
    fn from(issue: OtherIssue) -> Self {
        GithubLink {
            kind: GithubKind::Issue,
            number: issue.number,
            title: issue.title,
            url: issue.url,
            state: Some(issue_state(&issue.state, issue.state_reason.as_deref())),
            head: None,
        }
    }
}

fn issue_state(state: &str, reason: Option<&str>) -> GithubState {
    match (state, reason) {
        ("OPEN", _) => GithubState::Open,
        // Issues closed before GitHub kept a reason show as done there.
        (_, None | Some("COMPLETED")) => GithubState::Completed,
        _ => GithubState::Closed,
    }
}

fn closed_as(state: &str, reason: Option<&str>) -> Option<GithubClosedAs> {
    match (state, reason) {
        ("OPEN", _) => None,
        (_, Some("NOT_PLANNED")) => Some(GithubClosedAs::NotPlanned),
        (_, Some("DUPLICATE")) => Some(GithubClosedAs::Duplicate),
        _ => Some(GithubClosedAs::Completed),
    }
}

/// A member of a union GitHub answers with a login, or a team with a name.
#[derive(Deserialize)]
struct Someone {
    login: Option<String>,
    name: Option<String>,
}

impl Someone {
    fn name(self) -> Option<String> {
        self.login.or(self.name)
    }
}

#[derive(Deserialize)]
struct Nodes<T> {
    #[serde(default = "Vec::new")]
    nodes: Vec<Option<T>>,
}

impl<T> Nodes<T> {
    fn all(self) -> impl Iterator<Item = T> {
        self.nodes.into_iter().flatten()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    #[serde(default)]
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Count {
    total_count: u32,
}

#[derive(Deserialize)]
struct LabelNode {
    name: String,
    color: String,
}

impl From<LabelNode> for GithubLabel {
    fn from(label: LabelNode) -> Self {
        GithubLabel {
            name: label.name,
            color: label.color,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IssueRow {
    number: u32,
    title: String,
    url: String,
    state: String,
    state_reason: Option<String>,
    created_at: String,
    updated_at: String,
    author: Option<Login>,
    comments: Count,
    labels: Nodes<LabelNode>,
}

impl IssueRow {
    fn summary(self) -> GithubSummary {
        let state = issue_state(&self.state, self.state_reason.as_deref());
        let (author, avatar_url) = person(self.author);
        GithubSummary {
            kind: GithubKind::Issue,
            number: self.number,
            title: self.title,
            state,
            draft: false,
            author,
            avatar_url,
            created_ms: time_ms(&self.created_at),
            updated_ms: time_ms(&self.updated_at),
            comments: self.comments.total_count,
            labels: self.labels.all().map(Into::into).collect(),
            url: self.url,
            checks: None,
            review: None,
            session_id: None,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullRow {
    number: u32,
    title: String,
    url: String,
    state: String,
    #[serde(default)]
    is_draft: bool,
    created_at: String,
    updated_at: String,
    author: Option<Login>,
    comments: Count,
    labels: Nodes<LabelNode>,
    review_decision: Option<String>,
    commits: Nodes<RollupCommit>,
}

#[derive(Deserialize)]
struct RollupCommit {
    commit: RollupHolder,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RollupHolder {
    status_check_rollup: Option<Rollup>,
}

#[derive(Deserialize)]
struct Rollup {
    contexts: RollupCounts,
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

fn pull_state(state: &str) -> GithubState {
    match state {
        "OPEN" => GithubState::Open,
        "MERGED" => GithubState::Merged,
        _ => GithubState::Closed,
    }
}

impl PullRow {
    fn summary(self) -> GithubSummary {
        let state = pull_state(&self.state);
        let review = match self.review_decision.as_deref() {
            Some("APPROVED") => Some(ReviewDecision::Approved),
            Some("CHANGES_REQUESTED") => Some(ReviewDecision::ChangesRequested),
            Some("REVIEW_REQUIRED") => Some(ReviewDecision::ReviewRequired),
            _ => None,
        };
        let rollup = self
            .commits
            .all()
            .next()
            .and_then(|commit| commit.commit.status_check_rollup);
        let (author, avatar_url) = person(self.author);
        GithubSummary {
            kind: GithubKind::Pull,
            number: self.number,
            title: self.title,
            state,
            draft: self.is_draft,
            author,
            avatar_url,
            created_ms: time_ms(&self.created_at),
            updated_ms: time_ms(&self.updated_at),
            comments: self.comments.total_count,
            labels: self.labels.all().map(Into::into).collect(),
            url: self.url,
            checks: rollup.and_then(|rollup| checks_summary(rollup.contexts)),
            review,
            session_id: None,
        }
    }
}

/// Skipped, neutral and stale checks count as neither passed nor failed, as on GitHub.
fn checks_summary(counts: RollupCounts) -> Option<ChecksSummary> {
    let (mut passed, mut failed, mut pending, mut other) = (0, 0, 0, 0);
    let all = counts
        .check_run_counts_by_state
        .iter()
        .chain(&counts.status_context_counts_by_state);
    for StateCount { state, count } in all {
        let bucket = match state.as_str() {
            "SUCCESS" => &mut passed,
            "FAILURE" | "ERROR" | "TIMED_OUT" | "CANCELLED" | "STARTUP_FAILURE"
            | "ACTION_REQUIRED" => &mut failed,
            "PENDING" | "QUEUED" | "IN_PROGRESS" | "WAITING" | "REQUESTED" | "EXPECTED" => {
                &mut pending
            }
            _ => &mut other,
        };
        *bucket += count;
    }
    if passed + failed + pending + other == 0 {
        return None;
    }
    let state = if failed > 0 {
        CheckState::Failure
    } else if pending > 0 {
        CheckState::Pending
    } else if passed > 0 {
        CheckState::Success
    } else {
        CheckState::Neutral
    };
    Some(ChecksSummary {
        state,
        passed,
        failed,
        pending,
    })
}

#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum Row {
    Issue(IssueRow),
    PullRequest(PullRow),
    #[serde(other)]
    Other,
}

impl Row {
    fn summary(self) -> Option<GithubSummary> {
        match self {
            Row::Issue(row) => Some(row.summary()),
            Row::PullRequest(row) => Some(row.summary()),
            Row::Other => None,
        }
    }
}

fn read<T: DeserializeOwned>(data: Value) -> anyhow::Result<T> {
    serde_json::from_value(data).context("GitHub answered in a shape Feresa does not know")
}

/// Missing when GitHub answered for no repository, which `gh` reports as a failure first.
fn repository<T>(repository: Option<T>) -> anyhow::Result<T> {
    repository.context("GitHub answered without the repository")
}

#[derive(Deserialize)]
struct ListData {
    search: Search,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Search {
    issue_count: u32,
    page_info: PageInfo,
    nodes: Vec<Option<Row>>,
}

pub(super) fn page(data: Value) -> anyhow::Result<GithubPage> {
    let ListData { search } = read(data)?;
    let cursor = search
        .page_info
        .has_next_page
        .then_some(search.page_info.end_cursor)
        .flatten();
    Ok(GithubPage {
        items: search
            .nodes
            .into_iter()
            .flatten()
            .filter_map(Row::summary)
            .collect(),
        total: search.issue_count,
        cursor,
    })
}

#[derive(Deserialize)]
struct CandidatesData {
    repository: Option<CandidatesRepo>,
}

#[derive(Deserialize)]
struct CandidatesRepo {
    issues: CandidateIssues,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CandidateIssues {
    page_info: PageInfo,
    nodes: Vec<Candidate>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Candidate {
    #[serde(flatten)]
    row: IssueRow,
    viewer_did_author: bool,
    by: Option<Author>,
}

#[derive(Deserialize)]
struct Author {
    #[serde(rename = "__typename")]
    kind: String,
    login: String,
}

impl Candidate {
    /// Written by the signed-in account, or by the repository's own workflows. Claude does what an
    /// issue says without the owner looking on, so a stranger's is never one.
    fn is_trusted(&self) -> bool {
        self.viewer_did_author
            || self
                .by
                .as_ref()
                .is_some_and(|by| by.kind == "Bot" && by.login == "github-actions")
    }
}

/// The issues Claude may take by itself, and where the next page starts.
pub(super) fn candidates(data: Value) -> anyhow::Result<(Vec<GithubSummary>, Option<String>)> {
    let CandidatesData { repository: repo } = read(data)?;
    let CandidateIssues { page_info, nodes } = repository(repo)?.issues;
    let trusted = nodes.into_iter().filter(Candidate::is_trusted);
    let next = page_info
        .has_next_page
        .then_some(page_info.end_cursor)
        .flatten();
    Ok((trusted.map(|one| one.row.summary()).collect(), next))
}

#[derive(Deserialize)]
struct SummaryData {
    repository: Option<SummaryRepo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SummaryRepo {
    issue_or_pull_request: Option<Row>,
}

/// `None` when the repository has no issue or pull request of that number.
pub(super) fn summary(data: Value) -> anyhow::Result<Option<GithubSummary>> {
    let SummaryData { repository: repo } = read(data)?;
    Ok(repository(repo)?
        .issue_or_pull_request
        .and_then(Row::summary))
}

#[derive(Deserialize)]
struct CountsData {
    repository: Option<CountsRepo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CountsRepo {
    issues: Count,
    pull_requests: Count,
}

pub(super) fn counts(data: Value) -> anyhow::Result<GithubCounts> {
    let CountsData { repository: repo } = read(data)?;
    let repo = repository(repo)?;
    Ok(GithubCounts {
        issues: repo.issues.total_count,
        pulls: repo.pull_requests.total_count,
    })
}

#[derive(Deserialize)]
struct MetaData {
    viewer: Login,
    repository: Option<MetaRepo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MetaRepo {
    default_branch_ref: Option<BranchName>,
    labels: Nodes<LabelNode>,
    assignable_users: Nodes<Login>,
    milestones: Option<Nodes<MilestoneNode>>,
}

#[derive(Deserialize)]
struct BranchName {
    name: String,
}

pub(super) fn meta(data: Value) -> anyhow::Result<GithubMeta> {
    let MetaData {
        viewer,
        repository: repo,
    } = read(data)?;
    let repo = repository(repo)?;
    Ok(GithubMeta {
        labels: repo.labels.all().map(Into::into).collect(),
        milestones: repo
            .milestones
            .map(|page| page.all().map(Into::into).collect())
            .unwrap_or_default(),
        assignees: repo.assignable_users.all().map(|user| user.login).collect(),
        // An empty repository has no default branch yet.
        default_branch: repo
            .default_branch_ref
            .map(|branch| branch.name)
            .unwrap_or_default(),
        viewer: viewer.login,
        viewer_avatar_url: viewer.avatar_url,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Timeline {
    page_info: PageInfo,
    nodes: Vec<Option<Entry>>,
}

#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum Entry {
    IssueComment(CommentNode),
    LabeledEvent(LabelEvent),
    UnlabeledEvent(LabelEvent),
    AssignedEvent(AssignEvent),
    UnassignedEvent(AssignEvent),
    ClosedEvent(ClosedEvent),
    ReopenedEvent(PlainEvent),
    CrossReferencedEvent(CrossReferencedEvent),
    ConnectedEvent(ConnectedEvent),
    MergedEvent(MergedEvent),
    ReviewRequestedEvent(ReviewRequestedEvent),
    RenamedTitleEvent(RenamedEvent),
    MilestonedEvent(MilestoneEvent),
    DemilestonedEvent(MilestoneEvent),
    LockedEvent(PlainEvent),
    UnlockedEvent(PlainEvent),
    PinnedEvent(PlainEvent),
    UnpinnedEvent(PlainEvent),
    SubIssueAddedEvent(SubIssueEvent),
    SubIssueRemovedEvent(SubIssueEvent),
    PullRequestReview(ReviewNode),
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommentNode {
    id: String,
    author: Option<Login>,
    author_association: Option<String>,
    created_at: String,
    #[serde(rename = "bodyHTML")]
    body_html: String,
    #[serde(flatten)]
    around: AroundNode,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LabelEvent {
    actor: Option<Login>,
    created_at: String,
    label: Option<LabelNode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssignEvent {
    actor: Option<Login>,
    created_at: String,
    assignee: Option<Someone>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlainEvent {
    actor: Option<Login>,
    created_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClosedEvent {
    actor: Option<Login>,
    created_at: String,
    state_reason: Option<String>,
    duplicate_of: Option<Referrer>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenamedEvent {
    actor: Option<Login>,
    created_at: String,
    current_title: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MilestoneEvent {
    actor: Option<Login>,
    created_at: String,
    milestone_title: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubIssueEvent {
    actor: Option<Login>,
    created_at: String,
    sub_issue: Option<Referrer>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CrossReferencedEvent {
    actor: Option<Login>,
    created_at: String,
    source: Option<Referrer>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConnectedEvent {
    actor: Option<Login>,
    created_at: String,
    source: Option<Referrer>,
    subject: Option<Referrer>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MergedEvent {
    actor: Option<Login>,
    created_at: String,
    commit: Option<ShortCommit>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShortCommit {
    abbreviated_oid: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewRequestedEvent {
    actor: Option<Login>,
    created_at: String,
    requested_reviewer: Option<Someone>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Referrer {
    number: Option<u32>,
    title: Option<String>,
    repository: Option<RepoName>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepoName {
    name_with_owner: String,
}

impl Referrer {
    /// `#n title`, with the repository in front when it is another one.
    fn subject(self, repo: &str) -> Option<String> {
        let number = self.number?;
        let title = self.title.unwrap_or_default();
        Some(match self.repository {
            Some(other) if !other.name_with_owner.eq_ignore_ascii_case(repo) => {
                format!("{}#{number} {title}", other.name_with_owner)
            }
            _ => format!("#{number} {title}"),
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewNode {
    id: String,
    author: Option<Login>,
    state: String,
    submitted_at: Option<String>,
    created_at: String,
    #[serde(rename = "bodyHTML")]
    body_html: String,
    #[serde(flatten)]
    around: AroundNode,
}

/// Where an entry sits: the repository it belongs to and its own number, which tell the item
/// a reference points to apart from the item itself.
struct Item<'a> {
    repo: &'a str,
    number: u32,
}

fn event(
    kind: GithubEventKind,
    actor: Option<Login>,
    at: &str,
    subject: Option<String>,
) -> TimelineEntry {
    let (actor, avatar_url) = actor.map(|actor| (actor.login, actor.avatar_url)).unzip();
    TimelineEntry::Event(GithubEvent {
        kind,
        actor,
        avatar_url: avatar_url.flatten(),
        at_ms: time_ms(at),
        subject,
        color: None,
    })
}

fn label_event(kind: GithubEventKind, node: LabelEvent) -> TimelineEntry {
    let (subject, color) = node.label.map(|label| (label.name, label.color)).unzip();
    let mut entry = event(kind, node.actor, &node.created_at, subject);
    if let TimelineEntry::Event(event) = &mut entry {
        event.color = color;
    }
    entry
}

impl Entry {
    fn into_entry(
        self,
        item: &Item,
        threads: &mut HashMap<String, Vec<GithubReviewComment>>,
    ) -> Option<TimelineEntry> {
        use GithubEventKind as Kind;
        Some(match self {
            Entry::IssueComment(node) => {
                let (author, avatar_url) = person(node.author);
                let (markdown, around) = node.around.of_a_comment();
                TimelineEntry::Comment(GithubComment {
                    id: node.id,
                    author,
                    avatar_url,
                    association: node.author_association,
                    created_ms: time_ms(&node.created_at),
                    body_html: node.body_html,
                    markdown,
                    around,
                })
            }
            Entry::LabeledEvent(node) => label_event(Kind::Labeled, node),
            Entry::UnlabeledEvent(node) => label_event(Kind::Unlabeled, node),
            Entry::AssignedEvent(node) => event(
                Kind::Assigned,
                node.actor,
                &node.created_at,
                node.assignee.and_then(Someone::name),
            ),
            Entry::UnassignedEvent(node) => event(
                Kind::Unassigned,
                node.actor,
                &node.created_at,
                node.assignee.and_then(Someone::name),
            ),
            Entry::ClosedEvent(node) => {
                let closed_as = closed_as("CLOSED", node.state_reason.as_deref());
                let of = node.duplicate_of.and_then(|it| it.subject(item.repo));
                let subject = closed_as.and_then(|it| closed_words(it, of));
                event(Kind::Closed, node.actor, &node.created_at, subject)
            }
            Entry::ReopenedEvent(node) => event(Kind::Reopened, node.actor, &node.created_at, None),
            Entry::CrossReferencedEvent(node) => event(
                Kind::Referenced,
                node.actor,
                &node.created_at,
                node.source.and_then(|source| source.subject(item.repo)),
            ),
            Entry::ConnectedEvent(node) => {
                // Either end may be this item; the subject is the other one.
                let other = match node.source {
                    Some(source) if source.number != Some(item.number) => Some(source),
                    _ => node.subject,
                };
                event(
                    Kind::Connected,
                    node.actor,
                    &node.created_at,
                    other.and_then(|other| other.subject(item.repo)),
                )
            }
            Entry::MergedEvent(node) => event(
                Kind::Merged,
                node.actor,
                &node.created_at,
                node.commit.map(|commit| commit.abbreviated_oid),
            ),
            Entry::ReviewRequestedEvent(node) => event(
                Kind::ReviewRequested,
                node.actor,
                &node.created_at,
                node.requested_reviewer.and_then(Someone::name),
            ),
            Entry::RenamedTitleEvent(node) => event(
                Kind::Renamed,
                node.actor,
                &node.created_at,
                Some(node.current_title),
            ),
            Entry::MilestonedEvent(node) => event(
                Kind::Milestoned,
                node.actor,
                &node.created_at,
                Some(node.milestone_title),
            ),
            Entry::DemilestonedEvent(node) => event(
                Kind::Demilestoned,
                node.actor,
                &node.created_at,
                Some(node.milestone_title),
            ),
            Entry::LockedEvent(node) => event(Kind::Locked, node.actor, &node.created_at, None),
            Entry::UnlockedEvent(node) => event(Kind::Unlocked, node.actor, &node.created_at, None),
            Entry::PinnedEvent(node) => event(Kind::Pinned, node.actor, &node.created_at, None),
            Entry::UnpinnedEvent(node) => event(Kind::Unpinned, node.actor, &node.created_at, None),
            Entry::SubIssueAddedEvent(node) => event(
                Kind::SubIssueAdded,
                node.actor,
                &node.created_at,
                node.sub_issue.and_then(|it| it.subject(item.repo)),
            ),
            Entry::SubIssueRemovedEvent(node) => event(
                Kind::SubIssueRemoved,
                node.actor,
                &node.created_at,
                node.sub_issue.and_then(|it| it.subject(item.repo)),
            ),
            Entry::PullRequestReview(node) => {
                let state = match node.state.as_str() {
                    "APPROVED" => ReviewState::Approved,
                    "CHANGES_REQUESTED" => ReviewState::ChangesRequested,
                    "DISMISSED" => ReviewState::Dismissed,
                    "COMMENTED" => ReviewState::Commented,
                    // A review still being written is the viewer's own and not sent yet.
                    _ => return None,
                };
                let (author, avatar_url) = person(node.author);
                let (markdown, around) = node.around.of_a_comment();
                let around = GithubAround {
                    // GitHub keeps a review once it was sent.
                    can_delete: false,
                    ..around
                };
                TimelineEntry::Review(GithubReview {
                    comments: threads.remove(&node.id).unwrap_or_default(),
                    id: node.id,
                    author,
                    avatar_url,
                    state,
                    submitted_ms: time_ms(node.submitted_at.as_deref().unwrap_or(&node.created_at)),
                    body_html: node.body_html,
                    markdown,
                    around,
                })
            }
            Entry::Other => return None,
        })
    }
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

fn timeline(
    nodes: Vec<Option<Entry>>,
    item: &Item,
    mut threads: HashMap<String, Vec<GithubReviewComment>>,
) -> Vec<TimelineEntry> {
    let mut entries: Vec<TimelineEntry> = nodes
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.into_entry(item, &mut threads))
        .collect();
    // Stable, so entries of the same second keep GitHub's order.
    entries.sort_by_key(entry_ms);
    entries
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IssueData {
    repository: Option<IssueRepo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IssueRepo {
    name_with_owner: String,
    issue: Option<IssueNode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IssueNode {
    #[serde(flatten)]
    row: IssueRow,
    #[serde(rename = "bodyHTML")]
    body_html: String,
    #[serde(flatten)]
    around: AroundNode,
    #[serde(flatten)]
    details: DetailsNode,
    #[serde(default)]
    is_pinned: bool,
    parent: Option<OtherIssue>,
    duplicate_of: Option<OtherIssue>,
    sub_issues: Option<Nodes<OtherIssue>>,
    assignees: Nodes<Login>,
    closed_by_pull_requests_references: Option<Nodes<LinkNode>>,
    timeline_items: Timeline,
}

#[derive(Deserialize)]
struct LinkNode {
    number: u32,
    title: String,
    url: String,
}

/// `None` when the repository has no issue of that number.
pub(super) fn issue(data: Value) -> anyhow::Result<Option<GithubIssue>> {
    let IssueData { repository: repo } = read(data)?;
    let repo = repository(repo)?;
    let Some(node) = repo.issue else {
        return Ok(None);
    };
    let item = Item {
        repo: &repo.name_with_owner,
        number: node.row.number,
    };
    let timeline = timeline(node.timeline_items.nodes, &item, HashMap::new());
    let (markdown, around) = node.around.of_an_item();
    let closed_as = closed_as(&node.row.state, node.row.state_reason.as_deref());
    let sub_issues = node.sub_issues.map(|page| page.all().map(Into::into));
    let summary = node.row.summary();
    Ok(Some(GithubIssue {
        body_html: node.body_html,
        markdown,
        around: GithubAround {
            url: Some(summary.url.clone()),
            ..around
        },
        details: node.details.into(),
        pinned: node.is_pinned,
        closed_as,
        duplicate_of: node.duplicate_of.map(Into::into),
        parent: node.parent.map(Into::into),
        sub_issues: sub_issues.map(Iterator::collect).unwrap_or_default(),
        summary,
        assignees: node.assignees.all().map(|user| user.login).collect(),
        timeline,
        more_on_github: node.timeline_items.page_info.has_next_page,
        linked: node
            .closed_by_pull_requests_references
            .map(|links| {
                links
                    .all()
                    .map(|link| GithubLink {
                        kind: GithubKind::Pull,
                        number: link.number,
                        title: link.title,
                        url: link.url,
                        state: None,
                        head: None,
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullData {
    repository: Option<PullRepo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullRepo {
    name_with_owner: String,
    pull_request: Option<PullNode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullNode {
    #[serde(flatten)]
    row: PullRow,
    #[serde(rename = "bodyHTML")]
    body_html: String,
    #[serde(flatten)]
    around: AroundNode,
    #[serde(flatten)]
    details: DetailsNode,
    assignees: Nodes<Login>,
    base_ref_name: String,
    head_ref_name: String,
    is_cross_repository: bool,
    head_repository_owner: Option<Login>,
    additions: u32,
    deletions: u32,
    changed_files: u32,
    all_commits: CommitPage,
    last_commit: Nodes<CheckCommit>,
    review_threads: ThreadPage,
    timeline_items: Timeline,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommitPage {
    page_info: PageInfo,
    nodes: Vec<Option<CommitHolder>>,
}

#[derive(Deserialize)]
struct CommitHolder {
    commit: CommitNode,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommitNode {
    oid: String,
    message_headline: String,
    committed_date: String,
    author: Option<GitActor>,
}

#[derive(Deserialize)]
struct GitActor {
    name: Option<String>,
    user: Option<Login>,
}

#[derive(Deserialize)]
struct CheckCommit {
    commit: CheckHolder,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckHolder {
    status_check_rollup: Option<CheckRollup>,
}

#[derive(Deserialize)]
struct CheckRollup {
    contexts: ContextPage,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ContextPage {
    #[serde(flatten)]
    counts: RollupCounts,
    page_info: PageInfo,
    nodes: Vec<Option<CheckContext>>,
}

#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum CheckContext {
    CheckRun(CheckRunNode),
    StatusContext(StatusNode),
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckRunNode {
    name: String,
    status: String,
    conclusion: Option<String>,
    started_at: Option<String>,
    completed_at: Option<String>,
    details_url: Option<String>,
    check_suite: Option<Suite>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Suite {
    workflow_run: Option<WorkflowRun>,
}

#[derive(Deserialize)]
struct WorkflowRun {
    workflow: BranchName,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StatusNode {
    context: String,
    state: String,
    created_at: Option<String>,
    target_url: Option<String>,
}

impl CheckContext {
    fn check(self) -> Option<GithubCheck> {
        Some(match self {
            CheckContext::CheckRun(run) => {
                let state = match (run.status.as_str(), run.conclusion.as_deref()) {
                    ("COMPLETED", Some("SUCCESS")) => CheckState::Success,
                    (
                        "COMPLETED",
                        Some(
                            "FAILURE" | "TIMED_OUT" | "CANCELLED" | "STARTUP_FAILURE"
                            | "ACTION_REQUIRED",
                        ),
                    ) => CheckState::Failure,
                    ("COMPLETED", _) => CheckState::Neutral,
                    _ => CheckState::Pending,
                };
                let workflow = run
                    .check_suite
                    .and_then(|suite| suite.workflow_run)
                    .map(|run| run.workflow.name);
                GithubCheck {
                    // GitHub shows a workflow's job under the workflow's name.
                    name: match workflow {
                        Some(workflow) => format!("{workflow} / {}", run.name),
                        None => run.name,
                    },
                    state,
                    started_ms: run.started_at.as_deref().map(time_ms),
                    completed_ms: run.completed_at.as_deref().map(time_ms),
                    url: run.details_url,
                }
            }
            CheckContext::StatusContext(status) => GithubCheck {
                name: status.context,
                state: match status.state.as_str() {
                    "SUCCESS" => CheckState::Success,
                    "FAILURE" | "ERROR" => CheckState::Failure,
                    "PENDING" | "EXPECTED" => CheckState::Pending,
                    _ => CheckState::Neutral,
                },
                started_ms: status.created_at.as_deref().map(time_ms),
                completed_ms: None,
                url: status.target_url,
            },
            CheckContext::Other => return None,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadPage {
    page_info: PageInfo,
    nodes: Vec<Option<Thread>>,
}

#[derive(Deserialize)]
struct Thread {
    comments: ThreadComments,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadComments {
    page_info: PageInfo,
    nodes: Vec<Option<ThreadComment>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadComment {
    id: String,
    author: Option<Login>,
    path: String,
    line: Option<u32>,
    diff_hunk: String,
    #[serde(rename = "bodyHTML")]
    body_html: String,
    created_at: String,
    #[serde(flatten)]
    around: AroundNode,
    pull_request_review: Option<ReviewId>,
}

#[derive(Deserialize)]
struct ReviewId {
    id: String,
}

impl From<ThreadComment> for GithubReviewComment {
    fn from(comment: ThreadComment) -> Self {
        let (markdown, around) = comment.around.of_a_comment();
        GithubReviewComment {
            markdown,
            around,
            id: comment.id,
            author: login(comment.author),
            path: comment.path,
            line: comment.line,
            diff_hunk: comment.diff_hunk,
            body_html: comment.body_html,
            created_ms: time_ms(&comment.created_at),
        }
    }
}

/// Each thread under the review its first comment belongs to, replies included: GitHub keeps a
/// reply in a review of its own and leaves that review out of the timeline. `true` when a
/// thread or a thread's comments were cut short.
fn threads(page: ThreadPage) -> (HashMap<String, Vec<GithubReviewComment>>, bool) {
    let mut by_review: HashMap<String, Vec<GithubReviewComment>> = HashMap::new();
    let mut cut = page.page_info.has_next_page;
    for thread in page.nodes.into_iter().flatten() {
        cut |= thread.comments.page_info.has_next_page;
        let mut comments = thread.comments.nodes.into_iter().flatten();
        let Some(first) = comments.next() else {
            continue;
        };
        let Some(review) = first.pull_request_review.as_ref().map(|r| r.id.clone()) else {
            continue;
        };
        let list = by_review.entry(review).or_default();
        list.push(first.into());
        list.extend(comments.map(Into::into));
    }
    (by_review, cut)
}

fn contexts(last_commit: Nodes<CheckCommit>) -> Option<ContextPage> {
    let commit = last_commit.all().next()?.commit;
    Some(commit.status_check_rollup?.contexts)
}

fn checks(nodes: Vec<Option<CheckContext>>) -> Vec<GithubCheck> {
    nodes
        .into_iter()
        .flatten()
        .filter_map(CheckContext::check)
        .collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChecksData {
    repository: Option<ChecksRepo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChecksRepo {
    pull_request: Option<ChecksNode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChecksNode {
    last_commit: Nodes<CheckCommit>,
}

/// `None` when the repository has no pull request of that number.
pub(super) fn pull_checks(data: Value) -> anyhow::Result<Option<GithubPullChecks>> {
    let ChecksData { repository: repo } = read(data)?;
    let Some(node) = repository(repo)?.pull_request else {
        return Ok(None);
    };
    Ok(Some(match contexts(node.last_commit) {
        Some(page) => GithubPullChecks {
            summary: checks_summary(page.counts),
            checks: checks(page.nodes),
        },
        None => GithubPullChecks {
            summary: None,
            checks: Vec::new(),
        },
    }))
}

/// `None` when the repository has no pull request of that number.
pub(super) fn pull(data: Value) -> anyhow::Result<Option<GithubPull>> {
    let PullData { repository: repo } = read(data)?;
    let repo = repository(repo)?;
    let Some(node) = repo.pull_request else {
        return Ok(None);
    };
    let item = Item {
        repo: &repo.name_with_owner,
        number: node.row.number,
    };
    let (threads, threads_cut) = threads(node.review_threads);
    let timeline = timeline(node.timeline_items.nodes, &item, threads);
    let contexts = contexts(node.last_commit);
    let checks_cut = contexts
        .as_ref()
        .is_some_and(|contexts| contexts.page_info.has_next_page);
    let checks = contexts.map(|page| checks(page.nodes)).unwrap_or_default();
    let more_on_github = node.timeline_items.page_info.has_next_page
        || node.all_commits.page_info.has_next_page
        || checks_cut
        || threads_cut;
    let (markdown, around) = node.around.of_an_item();
    let summary = node.row.summary();
    Ok(Some(GithubPull {
        body_html: node.body_html,
        markdown,
        around: GithubAround {
            url: Some(summary.url.clone()),
            ..around
        },
        details: node.details.into(),
        summary,
        assignees: node.assignees.all().map(|user| user.login).collect(),
        timeline,
        more_on_github,
        base: node.base_ref_name,
        head: node.head_ref_name,
        head_owner: node
            .is_cross_repository
            .then(|| node.head_repository_owner.map(|owner| owner.login))
            .flatten(),
        additions: node.additions,
        deletions: node.deletions,
        changed_files: node.changed_files,
        commits: node
            .all_commits
            .nodes
            .into_iter()
            .flatten()
            .map(|holder| {
                let commit = holder.commit;
                let author = commit
                    .author
                    .and_then(|author| author.user.map(|user| user.login).or(author.name));
                GithubCommit {
                    sha: commit.oid,
                    headline: commit.message_headline,
                    author: author.unwrap_or_else(|| GHOST.to_owned()),
                    committed_ms: time_ms(&commit.committed_date),
                }
            })
            .collect(),
        checks,
    }))
}

#[derive(Deserialize)]
struct RestFile {
    filename: String,
    status: String,
    additions: u32,
    deletions: u32,
    patch: Option<String>,
    previous_filename: Option<String>,
}

/// Reads what `gh api --paginate` printed for a pull request's files: one array per page.
pub(super) fn files(stdout: &[u8]) -> anyhow::Result<Vec<FileDiff>> {
    let mut files = Vec::new();
    for page in serde_json::Deserializer::from_slice(stdout).into_iter::<Vec<RestFile>>() {
        files.extend(page.context("GitHub's list of changed files could not be read")?);
    }
    Ok(files.into_iter().map(file_diff).collect())
}

/// GitHub leaves the patch out of a binary file, whose counts are zero, and of one too large
/// to send, which keeps its counts and is marked cut.
fn file_diff(file: RestFile) -> FileDiff {
    let change = match file.status.as_str() {
        "added" | "copied" => FileChange::Added,
        "removed" => FileChange::Deleted,
        "renamed" => FileChange::Renamed,
        _ => FileChange::Modified,
    };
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
    let mut date = date.splitn(3, '-').map(str::parse::<i64>);
    let (year, month, day) = (date.next()?.ok()?, date.next()?.ok()?, date.next()?.ok()?);
    let (clock, fraction) = clock.split_once('.').unwrap_or((clock, ""));
    let mut clock = clock.splitn(3, ':').map(str::parse::<i64>);
    let (hour, minute, second) = (
        clock.next()?.ok()?,
        clock.next()?.ok()?,
        clock.next()?.ok()?,
    );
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

#[derive(Deserialize)]
struct HeadData {
    repository: Option<HeadRepo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HeadRepo {
    pull_request: Option<HeadNode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HeadNode {
    base_ref_name: String,
    head_ref_name: String,
    is_cross_repository: bool,
}

/// `None` when the repository has no pull request of that number.
pub(super) fn head(data: Value) -> anyhow::Result<Option<PullHead>> {
    let HeadData { repository: repo } = read(data)?;
    Ok(repository(repo)?.pull_request.map(|node| PullHead {
        branch: node.head_ref_name,
        base: node.base_ref_name,
        cross_repo: node.is_cross_repository,
    }))
}

#[derive(Deserialize)]
struct PreviewData {
    repository: Option<PreviewRepo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewRepo {
    default_branch_ref: Option<BranchName>,
    pull_requests: Nodes<PreviewPull>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewPull {
    number: u32,
    title: String,
    url: String,
    is_cross_repository: bool,
}

pub(super) struct Preview {
    pub base: String,
    pub existing: Option<GithubLink>,
}

/// The default branch, and the open pull request from a branch of this name in this
/// repository; one from a fork's branch of the same name is not this branch's.
pub(super) fn preview(data: Value) -> anyhow::Result<Preview> {
    let PreviewData { repository: repo } = read(data)?;
    let repo = repository(repo)?;
    Ok(Preview {
        base: repo
            .default_branch_ref
            .map(|branch| branch.name)
            .unwrap_or_default(),
        existing: repo
            .pull_requests
            .all()
            .find(|pull| !pull.is_cross_repository)
            .map(|pull| GithubLink {
                kind: GithubKind::Pull,
                number: pull.number,
                title: pull.title,
                url: pull.url,
                state: Some(GithubState::Open),
                head: None,
            }),
    })
}

#[derive(Deserialize)]
struct BranchPullsData {
    repository: Option<BranchPullsRepo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BranchPullsRepo {
    default_branch_ref: Option<BranchName>,
    pull_requests: Nodes<BranchPull>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BranchPull {
    number: u32,
    title: String,
    url: String,
    state: String,
    is_cross_repository: bool,
}

pub(super) struct BranchPulls {
    pub default_branch: Option<String>,
    /// The newest open pull request from the branch in this repository, else the newest of any
    /// state. `None` on the default branch, which pull requests go into rather than come from.
    pub pull: Option<GithubLink>,
}

/// Reads GitHub's pull requests from `branch`, which it answers newest first.
pub(super) fn branch_pulls(data: Value, branch: &str) -> anyhow::Result<BranchPulls> {
    let BranchPullsData { repository: repo } = read(data)?;
    let repo = repository(repo)?;
    let default_branch = repo.default_branch_ref.map(|default| default.name);
    if default_branch.as_deref() == Some(branch) {
        return Ok(BranchPulls {
            default_branch,
            pull: None,
        });
    }
    let (open, other): (Vec<_>, Vec<_>) = repo
        .pull_requests
        .all()
        .filter(|pull| !pull.is_cross_repository)
        .partition(|pull| pull.state == "OPEN");
    let pull = open.into_iter().chain(other).next().map(|pull| GithubLink {
        kind: GithubKind::Pull,
        number: pull.number,
        title: pull.title,
        url: pull.url,
        state: Some(pull_state(&pull.state)),
        head: Some(branch.to_owned()),
    });
    Ok(BranchPulls {
        default_branch,
        pull,
    })
}

#[derive(Deserialize)]
struct RestItem {
    number: u32,
    title: String,
    html_url: String,
}

/// An issue or pull request as GitHub's REST API answers for one it made.
pub(super) fn rest_link(kind: GithubKind, value: Value) -> anyhow::Result<GithubLink> {
    let item: RestItem = read(value)?;
    Ok(GithubLink {
        kind,
        number: item.number,
        title: item.title,
        url: item.html_url,
        state: None,
        head: None,
    })
}

#[derive(Deserialize)]
struct RestComment {
    node_id: String,
    user: Option<Login>,
    author_association: Option<String>,
    created_at: String,
    #[serde(default)]
    body_html: String,
    body: Option<String>,
    html_url: Option<String>,
}

/// A comment the signed-in account just made.
pub(super) fn rest_comment(value: Value) -> anyhow::Result<GithubComment> {
    let comment: RestComment = read(value)?;
    let (author, avatar_url) = person(comment.user);
    Ok(GithubComment {
        // The node id, as the timeline's comments carry.
        id: comment.node_id,
        author,
        avatar_url,
        association: comment.author_association,
        created_ms: time_ms(&comment.created_at),
        body_html: comment.body_html,
        markdown: comment.body,
        around: GithubAround {
            can_react: true,
            can_edit: true,
            can_delete: true,
            url: comment.html_url,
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
