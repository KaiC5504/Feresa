//! What the GitHub page and its forms show, as the core reads it from `gh`.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{ProjectId, SessionId, ThreadId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum GithubKind {
    Issue,
    Pull,
}

/// An issue or pull request a session started from or opened.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct GithubLink {
    pub kind: GithubKind,
    pub number: u32,
    pub title: String,
    /// Empty for an issue Feresa keeps itself (`local_issues`).
    pub url: String,
    /// As GitHub last answered; absent when the core has not asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<GithubState>,
    /// The branch a pull request comes from, when it was found by or made from the session's
    /// branch. Once the session's folder is on another branch, the link becomes that branch's
    /// pull request, or goes when it has none, as it does on the default branch or a detached
    /// HEAD. Absent for the pull request a session started from, which stays whatever the branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
}

/// `Completed` is an issue closed as done; `Closed` is any other closed issue or pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum GithubState {
    Open,
    Completed,
    Closed,
    Merged,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubLabel {
    pub name: String,
    /// Six hex digits, no `#`, as GitHub keeps it.
    pub color: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    Pending,
    Success,
    Failure,
    Neutral,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ChecksSummary {
    pub state: CheckState,
    pub passed: u32,
    pub failed: u32,
    pub pending: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDecision {
    Approved,
    ChangesRequested,
    ReviewRequired,
}

/// One row of a list, and what the session cards show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct GithubSummary {
    pub kind: GithubKind,
    pub number: u32,
    pub title: String,
    pub state: GithubState,
    /// A draft pull request; always false for an issue.
    #[serde(default)]
    pub draft: bool,
    pub author: String,
    /// The author's picture, 64 px, on GitHub's avatar host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    pub created_ms: i64,
    pub updated_ms: i64,
    pub comments: u32,
    pub labels: Vec<GithubLabel>,
    /// Empty for an issue Feresa keeps itself (`local_issues`).
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<ChecksSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewDecision>,
    /// The Feresa session started from it or holding it, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    /// Absent when nothing of it waits for the owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outside: Option<OutsideRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubPage {
    pub items: Vec<GithubSummary>,
    /// How many match, across every page.
    pub total: u32,
    /// Asks for the next page; absent on the last one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cursor: Option<String>,
}

/// Open ones only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubCounts {
    pub issues: u32,
    pub pulls: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum GhState {
    Ready,
    Missing,
    SignedOut,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct GithubStatus {
    pub state: GhState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
    /// What `gh` said, when it is not ready.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// GitHub's eight reactions, in its order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum GithubReactionKind {
    ThumbsUp,
    ThumbsDown,
    Laugh,
    Hooray,
    Confused,
    Heart,
    Rocket,
    Eyes,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct GithubReaction {
    pub kind: GithubReactionKind,
    /// Never 0: one nobody gave is left out.
    pub count: u32,
    /// The signed-in account is among them.
    pub mine: bool,
}

/// What stands beside a text somebody wrote, the description's or a comment's, and what the
/// signed-in account may do with it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubAround {
    #[serde(default)]
    pub reactions: Vec<GithubReaction>,
    #[serde(default)]
    pub edited: bool,
    #[serde(default)]
    pub can_react: bool,
    /// For the description it goes for the title too.
    #[serde(default)]
    pub can_edit: bool,
    /// Never for the description.
    #[serde(default)]
    pub can_delete: bool,
    /// Its own address on github.com.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
    /// Only on a text by somebody other than the owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub outside: Option<Outside>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum OutsideState {
    /// No agent is given it.
    Waiting,
    Allowed,
}

/// Whether agents may read a text by somebody other than the owner, and what is odd about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Outside {
    pub state: OutsideState,
    /// The owner allowed everything by this writer in the repository. Shady text waits all the same.
    #[serde(default)]
    pub by_person: bool,
    /// Another one once the text is edited.
    pub print: String,
    /// Why it looks shady, each in a few words; empty when nothing does.
    #[serde(default)]
    pub signs: Vec<String>,
    /// What the text says that GitHub's page does not show.
    #[serde(default)]
    pub hidden: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub opinion: Option<OutsideOpinion>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum OutsideVerdict {
    LooksFine,
    NotSure,
    DontAllow,
}

/// What Claude said when the owner asked it about a text. Advice only: it allows nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct OutsideOpinion {
    pub verdict: OutsideVerdict,
    pub why: String,
    /// What a command or link in the text would do; empty when it has none.
    #[serde(default)]
    pub does: String,
}

/// What agents are not given of an item in a list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct OutsideRow {
    /// The description waits, so no session starts from it.
    pub description: bool,
    /// How many comments wait.
    pub comments: u32,
    /// One of them looks shady.
    pub shady: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct GithubMilestone {
    pub number: u32,
    pub title: String,
    /// How much of it is closed, 0 to 100.
    pub done_percent: u32,
}

/// What an issue and a pull request both have beside their texts.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubDetails {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub milestone: Option<GithubMilestone>,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub subscribed: bool,
    /// The signed-in account may set labels, assignees and the milestone, lock it and pin it.
    #[serde(default)]
    pub can_manage: bool,
}

/// Why an issue is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum GithubClosedAs {
    Completed,
    NotPlanned,
    Duplicate,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct GithubComment {
    pub id: String,
    pub author: String,
    /// The author's picture, 64 px, on GitHub's avatar host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    /// GitHub's word for the author's relation to the repository, such as `OWNER`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub association: Option<String>,
    pub created_ms: i64,
    /// GitHub's own rendering; the window sanitises it.
    pub body_html: String,
    /// The text as it was written. One Feresa keeps itself has only this and no `body_html`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
    #[serde(default)]
    pub around: GithubAround,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum GithubEventKind {
    Labeled,
    Unlabeled,
    Assigned,
    Unassigned,
    Closed,
    Reopened,
    Referenced,
    Connected,
    Merged,
    ReviewRequested,
    /// `subject` is the new title.
    Renamed,
    Milestoned,
    Demilestoned,
    Locked,
    Unlocked,
    Pinned,
    Unpinned,
    SubIssueAdded,
    SubIssueRemoved,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct GithubEvent {
    pub kind: GithubEventKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    /// The actor's picture, 64 px, on GitHub's avatar host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    pub at_ms: i64,
    /// The label's name, the person, or the referencing item as `#n title`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// A label's colour, as in `GithubLabel`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ReviewState {
    Approved,
    ChangesRequested,
    Commented,
    Dismissed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct GithubReviewComment {
    pub id: String,
    pub author: String,
    pub path: String,
    /// Absent when the line is no longer in the diff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    pub diff_hunk: String,
    pub body_html: String,
    /// The text as it was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
    #[serde(default)]
    pub around: GithubAround,
    pub created_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct GithubReview {
    pub id: String,
    pub author: String,
    /// The author's picture, 64 px, on GitHub's avatar host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    pub state: ReviewState,
    pub submitted_ms: i64,
    pub body_html: String,
    /// The text as it was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
    #[serde(default)]
    pub around: GithubAround,
    pub comments: Vec<GithubReviewComment>,
}

/// In time order; the body is not part of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TimelineEntry {
    Comment(GithubComment),
    Event(GithubEvent),
    Review(GithubReview),
}

/// Entries missing from a long timeline, all in one place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct GithubLeftOut {
    /// For a pull request the most there can be: GitHub counts replies it never lists.
    pub count: u32,
    /// How many entries of the timeline stand before them.
    pub after: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct GithubIssue {
    pub summary: GithubSummary,
    pub body_html: String,
    /// The text as it was written. One Feresa keeps itself has only this and no `body_html`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
    #[serde(default)]
    pub around: GithubAround,
    #[serde(default)]
    pub details: GithubDetails,
    #[serde(default)]
    pub pinned: bool,
    /// Absent while it is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_as: Option<GithubClosedAs>,
    /// The issue it repeats, when it was closed as a duplicate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplicate_of: Option<GithubLink>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<GithubLink>,
    /// Each with its `state`.
    #[serde(default)]
    pub sub_issues: Vec<GithubLink>,
    pub assignees: Vec<String>,
    pub timeline: Vec<TimelineEntry>,
    /// Not all of the timeline is here; the rest is on github.com.
    #[serde(default)]
    pub more_on_github: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_out: Option<GithubLeftOut>,
    /// Pull requests that close it.
    #[serde(default)]
    pub linked: Vec<GithubLink>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubCommit {
    pub sha: String,
    pub headline: String,
    pub author: String,
    pub committed_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct GithubCheck {
    pub name: String,
    pub state: CheckState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_ms: Option<i64>,
    /// Where its log is on GitHub.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct GithubPull {
    pub summary: GithubSummary,
    pub body_html: String,
    /// The text as it was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
    #[serde(default)]
    pub around: GithubAround,
    #[serde(default)]
    pub details: GithubDetails,
    pub assignees: Vec<String>,
    pub timeline: Vec<TimelineEntry>,
    #[serde(default)]
    pub more_on_github: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_out: Option<GithubLeftOut>,
    pub base: String,
    pub head: String,
    /// The fork's owner, when the head branch lives in a fork.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_owner: Option<String>,
    pub additions: u32,
    pub deletions: u32,
    pub changed_files: u32,
    pub commits: Vec<GithubCommit>,
    pub checks: Vec<GithubCheck>,
}

/// A pull request's checks on its last commit, as `GithubPull` and its summary hold them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubPullChecks {
    /// Absent when no checks ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub summary: Option<ChecksSummary>,
    pub checks: Vec<GithubCheck>,
}

/// What the forms pick from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubMeta {
    pub labels: Vec<GithubLabel>,
    pub assignees: Vec<String>,
    /// The open ones.
    #[serde(default)]
    pub milestones: Vec<GithubMilestone>,
    pub default_branch: String,
    /// The signed-in account.
    pub viewer: String,
    /// The signed-in account's picture, 64 px, on GitHub's avatar host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub viewer_avatar_url: Option<String>,
}

/// What creating a pull request from a session would do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct PrPreview {
    pub branch: String,
    pub base: String,
    /// Commits GitHub does not have yet, pushed first.
    pub to_push: Vec<GithubCommit>,
    /// Commits on the branch that the base does not have.
    pub ahead: u32,
    /// Files changed and not committed, which the pull request leaves out.
    pub uncommitted: u32,
    /// An open pull request for this branch already.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub existing: Option<GithubLink>,
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubProjectParams {
    pub project_id: ProjectId,
}

/// The labels that say how soon an issue should be done, the soonest first.
pub const PRIORITIES: [&str; 3] = ["priority: high", "priority: medium", "priority: low"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct GithubListParams {
    pub project_id: ProjectId,
    pub kind: GithubKind,
    pub closed: bool,
    /// Free text and GitHub's own qualifiers, such as `label:bug`; may be empty.
    pub query: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// The items labelled with the first of `PRIORITIES` come first, then the next, and those with
    /// none last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority_first: Option<bool>,
    /// Answers at once from the copy the core kept of the last fresh answer, asking GitHub
    /// nothing; `not_found` when it kept none. Kept only for the first page of a list with no
    /// search, newest first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubItemParams {
    pub project_id: ProjectId,
    pub number: u32,
    /// Answers at once from the copy the core kept of the last fresh answer, asking GitHub
    /// nothing; `not_found` when it kept none. Kept for issues and pull requests, not for a pull
    /// request's files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cached: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubSummaryParams {
    pub project_id: ProjectId,
    pub kind: GithubKind,
    pub number: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubCreateIssueParams {
    pub project_id: ProjectId,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub assignees: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubWriteIssueParams {
    pub project_id: ProjectId,
    /// The window's own name for this run, new for each, so `github.write_issue_stop` ends this
    /// run and no other.
    pub run: String,
    /// The owner's own words about the problem; may be empty when there are files.
    pub text: String,
    /// Pictures and files that show it, for Claude to read. They do not go into the issue.
    #[serde(default)]
    pub files: Vec<IssueFile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct IssueFile {
    pub name: String,
    pub data_base64: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubWriteIssueStopParams {
    pub project_id: ProjectId,
    /// The `run` its `github.write_issue` was sent with.
    pub run: String,
}

/// What Claude has written so far of the issue asked for with `run`: each time the whole of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct IssueSoFar {
    pub run: String,
    pub title: String,
    pub body: String,
}

/// The issue Claude wrote, for the New issue form; nothing is posted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct WrittenIssue {
    pub title: String,
    /// GitHub Markdown.
    pub body: String,
    /// Labels the project has, and even when it lacks them the category's, one of `PRIORITIES` and
    /// maybe `rare`.
    #[serde(default)]
    pub labels: Vec<String>,
}

/// From Feresa's MCP server, on Claude's `change_issue`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct GithubChangeIssueParams {
    /// The chat whose project's issue it is.
    pub thread_id: ThreadId,
    pub issue: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// One of `PRIORITIES`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    /// With the lowest priority: whether it gets the label `rare`. Left out, that stays as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rare: Option<bool>,
}

/// What a changed issue is called and labelled now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubChangedIssue {
    pub title: String,
    pub labels: Vec<String>,
}

/// Issues and pull requests share their comments on GitHub.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubCommentParams {
    pub project_id: ProjectId,
    pub number: u32,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct GithubSetStateParams {
    pub project_id: ProjectId,
    pub kind: GithubKind,
    pub number: u32,
    pub open: bool,
    /// Why an issue is being closed; completed when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_as: Option<GithubClosedAs>,
    /// The issue it repeats, which `duplicate` needs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplicate_of: Option<u32>,
}

/// One change of the owner's to an issue or a pull request. `was` is the text the owner started
/// from: when it is another one by now, nothing is changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(optional_fields)]
pub enum GithubChange {
    /// An issue's category label follows it.
    Title {
        was: String,
        title: String,
    },
    Body {
        was: String,
        body: String,
    },
    /// `id` is that of a comment, a review or a review's comment.
    EditComment {
        id: String,
        was: String,
        body: String,
    },
    DeleteComment {
        id: String,
    },
    /// A priority takes the place of the one before it, and so does a category, which an issue's
    /// title follows when it starts with one.
    Label {
        name: String,
        on: bool,
    },
    Assignee {
        login: String,
        on: bool,
    },
    /// None at all when `number` is absent.
    Milestone {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        number: Option<u32>,
    },
    /// On the description when `id` is absent.
    Reaction {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        kind: GithubReactionKind,
        on: bool,
    },
    Pinned {
        on: bool,
    },
    Locked {
        on: bool,
    },
    Subscribed {
        on: bool,
    },
    /// `number` is the issue that goes under this one, or leaves it.
    SubIssue {
        number: u32,
        on: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubChangeParams {
    pub project_id: ProjectId,
    pub kind: GithubKind,
    pub number: u32,
    pub change: GithubChange,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubPrPreviewParams {
    pub session_id: SessionId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubCreatePrParams {
    pub session_id: SessionId,
    pub base: String,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub draft: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubImageParams {
    pub url: String,
    /// The file as GitHub has it, rather than the copy sized for the page.
    #[serde(default, skip_serializing_if = "crate::rpc::is_false")]
    pub full: bool,
}

/// An image a Markdown file shows, from any site.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct WebImageParams {
    pub url: String,
}

/// A text by somebody other than the owner, as the owner saw it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct OutsideTextParams {
    pub project_id: ProjectId,
    pub kind: GithubKind,
    pub number: u32,
    /// The comment's; `body` for the description.
    pub id: String,
    /// Refused when the text has another one by now.
    pub print: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum OutsideChoice {
    /// This text, until it is edited.
    Text,
    /// Everything by its writer in this repository that does not look shady.
    Person,
    /// Neither any more.
    Nothing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct OutsideAllowParams {
    pub text: OutsideTextParams,
    pub choice: OutsideChoice,
}

/// From Feresa's MCP server, on Claude's `read_issue`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubReadParams {
    /// The chat whose project it is of.
    pub thread_id: ThreadId,
    pub kind: GithubKind,
    pub number: u32,
    /// The line to go on from.
    #[serde(default)]
    pub from: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubText {
    pub text: String,
}
