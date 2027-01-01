//! The GraphQL the core sends through `gh api graphql`. Each query names itself first
//! (`query List(`, `query Issue(`, ...), which is also what a `FakeGh` reply is matched on.

pub(super) const LIST: &str = concat!(
    include_str!("queries/list.graphql"),
    include_str!("queries/outside.graphql"),
    include_str!("queries/issue_row.graphql"),
    include_str!("queries/pull_row.graphql"),
);

pub(super) const CANDIDATES: &str = concat!(
    include_str!("queries/candidates.graphql"),
    include_str!("queries/issue_row.graphql"),
);

pub(super) const LIST_BY_PRIORITY: &str = concat!(
    include_str!("queries/list_by_priority.graphql"),
    include_str!("queries/outside.graphql"),
    include_str!("queries/issue_row.graphql"),
    include_str!("queries/pull_row.graphql"),
);

pub(super) const SUMMARY: &str = concat!(
    include_str!("queries/summary.graphql"),
    include_str!("queries/outside.graphql"),
    include_str!("queries/issue_row.graphql"),
    include_str!("queries/pull_row.graphql"),
);

pub(super) const COUNTS: &str = include_str!("queries/counts.graphql");

pub(super) const META: &str = include_str!("queries/meta.graphql");

pub(super) const ISSUE: &str = concat!(
    include_str!("queries/issue.graphql"),
    include_str!("queries/issue_timeline.graphql"),
    include_str!("queries/issue_row.graphql"),
    include_str!("queries/events.graphql"),
);

/// The rest of a timeline `ISSUE` gave only the start of.
pub(super) const MORE_ISSUE_TIMELINE: &str = concat!(
    include_str!("queries/more_issue_timeline.graphql"),
    include_str!("queries/issue_timeline.graphql"),
    include_str!("queries/events.graphql"),
);

pub(super) const PULL: &str = concat!(
    include_str!("queries/pull.graphql"),
    include_str!("queries/pull_timeline.graphql"),
    include_str!("queries/pull_row.graphql"),
    include_str!("queries/events.graphql"),
);

pub(super) const MORE_PULL_TIMELINE: &str = concat!(
    include_str!("queries/more_pull_timeline.graphql"),
    include_str!("queries/pull_timeline.graphql"),
    include_str!("queries/events.graphql"),
);

/// Asked beside `PULL`: GitHub answers the two halves together sooner than the whole.
pub(super) const PULL_COMMITS: &str = concat!(
    include_str!("queries/pull_commits.graphql"),
    include_str!("queries/last_checks.graphql"),
);

pub(super) const PULL_CHECKS: &str = concat!(
    include_str!("queries/pull_checks.graphql"),
    include_str!("queries/last_checks.graphql"),
);

pub(super) const LANDING: &str = concat!(
    include_str!("queries/landing.graphql"),
    include_str!("queries/last_checks.graphql"),
);

pub(super) const PULL_SIZE: &str = include_str!("queries/pull_size.graphql");

pub(super) const HEAD: &str = include_str!("queries/head.graphql");

/// Where a pull request's branch is, and its commits with those that were pushed over.
pub(super) const HEAD_BRANCH: &str = include_str!("queries/head_branch.graphql");

/// Who wrote the items with these ids, of any repository, and with `comments` those beside them.
pub(super) fn written(ids: &[String], whole: bool, comments: bool) -> String {
    let ids: Vec<String> = ids.iter().map(|id| format!("\"{id}\"")).collect();
    let body = match whole {
        true => "body editor { login }",
        false => "",
    };
    let fields = format!(
        "number title {body} author {{ login __typename }} viewerDidAuthor repository {{ nameWithOwner viewerCanAdminister }} timelineItems(itemTypes: RENAMED_TITLE_EVENT, last: 1) {{ nodes {{ ... on RenamedTitleEvent {{ actor {{ login __typename }} }} }} }}"
    );
    let said =
        "totalCount nodes { author { login __typename } editor { login } viewerDidAuthor body";
    let (comments, reviews) = match comments {
        true => (
            format!("comments(first: 100) {{ {said} }} }}"),
            format!("reviews(first: 50) {{ {said} comments(first: 20) {{ {said} }} }} }} }}"),
        ),
        false => Default::default(),
    };
    format!(
        "query Written {{ viewer {{ login }} nodes(ids: [{}]) {{ __typename ... on Issue {{ {fields} {comments} }} ... on PullRequest {{ {fields} {comments} {reviews} }} }} }}",
        ids.join(", ")
    )
}

pub(super) const MERGED: &str = include_str!("queries/merged.graphql");

/// The pull requests that have a commit.
pub(super) const ASSOCIATED: &str = include_str!("queries/associated.graphql");

pub(super) const PREVIEW: &str = include_str!("queries/preview.graphql");

pub(super) const BRANCH_PULLS: &str = include_str!("queries/branch_pulls.graphql");

/// The node ids of an item and of an issue beside it, which mutations take in place of numbers.
pub(super) const NODE_IDS: &str = include_str!("queries/node_ids.graphql");

/// What a comment says now, and which kind it is.
pub(super) const SAID: &str = include_str!("queries/said.graphql");

/// A mutation whose answer nobody reads, named by its field.
pub(super) fn mutation(vars: &str, field: &str, input: &str) -> String {
    format!("mutation({vars}) {{ {field}(input: {{ {input} }}) {{ clientMutationId }} }}")
}
