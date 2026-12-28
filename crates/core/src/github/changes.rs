//! What the owner changes on the page of an issue or a pull request, one thing at a time.

use feresa_protocol::{
    Empty, GithubChange, GithubChangeParams, GithubKind, GithubLink, GithubReactionKind,
    GithubRepo, OnDraftChanged, OnSessionChanged, ProjectId, RpcError,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use tokio::sync::{Mutex, MutexGuard};

use super::{gql, gql_saying, keeps_own, missing_item, queries, repo_of, rest, unreadable};
use crate::Core;
use crate::events::Outbox;
use crate::issue_rules::{matching, ticked};
use crate::local_issues::{self, is_local};
use crate::router::{bad_request, conflict, internal, not_found};
use crate::store::{drafts, sessions};

const CHANGED_MEANWHILE: &str = "The text was changed meanwhile, so yours was not saved.";

/// Labels are read, worked out and written back whole, so two changes at once would lose one.
pub(super) async fn one_at_a_time() -> MutexGuard<'static, ()> {
    static CHANGING: Mutex<()> = Mutex::const_new(());
    CHANGING.lock().await
}

/// GitHub's own editor sends Windows line ends, which a text field gives back as plain ones.
pub(crate) fn same_text(a: &str, b: &str) -> bool {
    a.replace("\r\n", "\n") == b.replace("\r\n", "\n")
}

pub(crate) fn unchanged_since(was: &str, now: &str) -> Result<(), RpcError> {
    if same_text(was, now) {
        Ok(())
    } else {
        Err(conflict(CHANGED_MEANWHILE))
    }
}

pub(crate) async fn change(core: &Core, params: GithubChangeParams) -> Result<Empty, RpcError> {
    if params.kind == GithubKind::Issue && keeps_own(core, &params.project_id).await? {
        return local_issues::change_item(core, params).await;
    }
    let (project, repo) = repo_of(core, &params.project_id).await?;
    let item = Item {
        core,
        repo,
        kind: params.kind,
        number: params.number,
    };
    match params.change {
        GithubChange::Title { was, title } => item.set_title(&project.id, &was, &title).await?,
        GithubChange::Label { name, on } => item.set_label(&project.id, &name, on).await?,
        GithubChange::Body { was, body } => {
            let now = item.read().await?;
            unchanged_since(&was, now["body"].as_str().unwrap_or_default())?;
            item.patch(json!({ "body": body })).await?;
        }
        GithubChange::EditComment { id, was, body } => {
            edit_comment(core, &id, &was, &body).await?;
        }
        GithubChange::DeleteComment { id } => delete_comment(core, &id).await?,
        GithubChange::Assignee { login, on } => {
            let method = if on { "POST" } else { "DELETE" };
            let path = format!("{}/assignees", item.path());
            rest(core, method, &path, Some(json!({ "assignees": [login] }))).await?;
        }
        GithubChange::Milestone { number } => item.patch(json!({ "milestone": number })).await?,
        GithubChange::Reaction { id, kind, on } => {
            let id = match id {
                Some(id) => id,
                None => item.id().await?,
            };
            let field = if on { "addReaction" } else { "removeReaction" };
            let query = queries::mutation(
                "$id: ID!, $content: ReactionContent!",
                field,
                "subjectId: $id, content: $content",
            );
            let vars = json!({ "id": id, "content": content(kind) });
            gql(core, &query, vars).await?;
        }
        GithubChange::Pinned { on } => {
            let field = if on { "pinIssue" } else { "unpinIssue" };
            item.mutate(field, "issueId: $id").await?;
        }
        GithubChange::Locked { on } => {
            let field = if on { "lockLockable" } else { "unlockLockable" };
            item.mutate(field, "lockableId: $id").await?;
        }
        GithubChange::Subscribed { on } => {
            let state = if on { "SUBSCRIBED" } else { "UNSUBSCRIBED" };
            let input = format!("subscribableId: $id, state: {state}");
            item.mutate("updateSubscription", &input).await?;
        }
        GithubChange::SubIssue { number, on } => {
            let field = if on { "addSubIssue" } else { "removeSubIssue" };
            item.mutate_with(number, field, "issueId: $id, subIssueId: $other")
                .await?;
        }
    }
    Ok(Empty {})
}

/// Closes an issue as a repeat of `of`.
pub(super) async fn close_as_duplicate(
    core: &Core,
    repo: GithubRepo,
    number: u32,
    of: u32,
) -> Result<(), RpcError> {
    let item = Item {
        core,
        repo,
        kind: GithubKind::Issue,
        number,
    };
    let input = "issueId: $id, stateReason: DUPLICATE, duplicateIssueId: $other";
    item.mutate_with(of, "closeIssue", input).await
}

struct Item<'a> {
    core: &'a Core,
    repo: GithubRepo,
    kind: GithubKind,
    number: u32,
}

impl Item<'_> {
    /// GitHub's REST keeps a pull request's title, texts and labels under its issues too.
    fn path(&self) -> String {
        let GithubRepo { owner, repo } = &self.repo;
        format!("repos/{owner}/{repo}/issues/{}", self.number)
    }

    async fn read(&self) -> Result<Value, RpcError> {
        rest(self.core, "GET", &self.path(), None).await
    }

    async fn patch(&self, change: Value) -> Result<(), RpcError> {
        rest(self.core, "PATCH", &self.path(), Some(change)).await?;
        Ok(())
    }

    async fn set_title(&self, project: &ProjectId, was: &str, title: &str) -> Result<(), RpcError> {
        let title = title.trim();
        if title.is_empty() {
            return Err(bad_request("A title cannot be empty."));
        }
        let _turn = one_at_a_time().await;
        let (now, labels) = title_and_labels(&self.read().await?)?;
        unchanged_since(was, &now)?;
        let mut change = json!({ "title": title });
        if self.kind == GithubKind::Issue {
            change["labels"] = json!(matching(title, labels));
        }
        self.patch(change).await?;
        self.retitled(project, title).await
    }

    async fn set_label(&self, project: &ProjectId, name: &str, on: bool) -> Result<(), RpcError> {
        let _turn = one_at_a_time().await;
        let (before, labels) = title_and_labels(&self.read().await?)?;
        let titled = self.kind == GithubKind::Issue;
        let (title, labels) = ticked(&before, labels, name, on, titled);
        if title == before {
            return self.patch(json!({ "labels": labels })).await;
        }
        self.patch(json!({ "title": title, "labels": labels }))
            .await?;
        self.retitled(project, &title).await
    }

    async fn retitled(&self, project: &ProjectId, title: &str) -> Result<(), RpcError> {
        retitled(self.core, project, self.kind, self.number, title).await
    }

    /// Its node id and that of issue `other`.
    async fn ids(&self, other: u32) -> Result<(String, String), RpcError> {
        let vars = json!({
            "owner": self.repo.owner,
            "name": self.repo.repo,
            "number": self.number,
            "other": other,
        });
        let data = gql(self.core, queries::NODE_IDS, vars).await?;
        let id = |name: &str| data["repository"][name]["id"].as_str().map(str::to_owned);
        let own = id("item").ok_or_else(|| missing_item(self.kind, self.number))?;
        Ok((own, id("other").unwrap_or_default()))
    }

    async fn id(&self) -> Result<String, RpcError> {
        Ok(self.ids(self.number).await?.0)
    }

    async fn mutate(&self, field: &str, input: &str) -> Result<(), RpcError> {
        let query = queries::mutation("$id: ID!", field, input);
        gql(self.core, &query, json!({ "id": self.id().await? })).await?;
        Ok(())
    }

    async fn mutate_with(&self, other: u32, field: &str, input: &str) -> Result<(), RpcError> {
        if other == self.number {
            return Err(bad_request("Pick another issue than this one."));
        }
        let (id, other_id) = self.ids(other).await?;
        if other_id.is_empty() {
            return Err(missing_item(GithubKind::Issue, other));
        }
        let query = queries::mutation("$id: ID!, $other: ID!", field, input);
        gql(self.core, &query, json!({ "id": id, "other": other_id })).await?;
        Ok(())
    }
}

/// Tells the sessions and draft cards that hold an item on GitHub its new title.
pub(super) async fn retitled(
    core: &Core,
    project: &ProjectId,
    kind: GithubKind,
    number: u32,
    title: &str,
) -> Result<(), RpcError> {
    let (project, title) = (project.clone(), title.to_owned());
    core.commit(move |db, out| {
        let is_it =
            |link: &GithubLink| link.kind == kind && link.number == number && !is_local(link);
        retitle(db, out, &project, is_it, &title)
    })
    .await
    .map_err(internal)
}

pub(super) fn title_and_labels(item: &Value) -> Result<(String, Vec<String>), RpcError> {
    let (Some(title), Some(labels)) = (item["title"].as_str(), item["labels"].as_array()) else {
        return Err(unreadable(anyhow::anyhow!(
            "an issue with no title or labels"
        )));
    };
    let labels = labels.iter().filter_map(|label| label["name"].as_str());
    Ok((title.to_owned(), labels.map(str::to_owned).collect()))
}

fn content(kind: GithubReactionKind) -> &'static str {
    match kind {
        GithubReactionKind::ThumbsUp => "THUMBS_UP",
        GithubReactionKind::ThumbsDown => "THUMBS_DOWN",
        GithubReactionKind::Laugh => "LAUGH",
        GithubReactionKind::Hooray => "HOORAY",
        GithubReactionKind::Confused => "CONFUSED",
        GithubReactionKind::Heart => "HEART",
        GithubReactionKind::Rocket => "ROCKET",
        GithubReactionKind::Eyes => "EYES",
    }
}

/// What kind of comment it is, by GitHub's name for it, and what it says now.
async fn said(core: &Core, id: &str) -> Result<(String, String), RpcError> {
    let data = gql(core, queries::SAID, json!({ "id": id })).await?;
    let node = &data["node"];
    let text = |name: &str| node[name].as_str().map(str::to_owned);
    match (text("__typename"), text("body")) {
        (Some(kind), Some(body)) => Ok((kind, body)),
        _ => Err(not_found("That comment is gone.")),
    }
}

async fn edit_comment(core: &Core, id: &str, was: &str, body: &str) -> Result<(), RpcError> {
    if body.trim().is_empty() {
        return Err(bad_request("A comment cannot be empty."));
    }
    let (kind, now) = said(core, id).await?;
    unchanged_since(was, &now)?;
    let (field, name) = match kind.as_str() {
        "IssueComment" => ("updateIssueComment", "id"),
        "PullRequestReview" => ("updatePullRequestReview", "pullRequestReviewId"),
        _ => (
            "updatePullRequestReviewComment",
            "pullRequestReviewCommentId",
        ),
    };
    let input = format!("{name}: $id, body: $body");
    let query = queries::mutation("$id: ID!, $body: String!", field, &input);
    gql_saying(core, &query, json!({ "id": id }), Some(body)).await?;
    Ok(())
}

async fn delete_comment(core: &Core, id: &str) -> Result<(), RpcError> {
    let (kind, _) = said(core, id).await?;
    let field = match kind.as_str() {
        "IssueComment" => "deleteIssueComment",
        "PullRequestReviewComment" => "deletePullRequestReviewComment",
        _ => return Err(bad_request("GitHub keeps a review once it was sent.")),
    };
    let query = queries::mutation("$id: ID!", field, "id: $id");
    gql(core, &query, json!({ "id": id })).await?;
    Ok(())
}

/// Gives every link to an item its new title: sessions and draft cards name it by that.
pub(crate) fn retitle(
    db: &Connection,
    out: &mut Outbox,
    project: &ProjectId,
    is_it: impl Fn(&GithubLink) -> bool,
    title: &str,
) -> anyhow::Result<()> {
    relink(db, out, project, is_it, |link| GithubLink {
        title: title.to_owned(),
        ..link.clone()
    })
}

/// Puts another link in the place of each that `is_it` picks, in sessions and draft cards.
pub(crate) fn relink(
    db: &Connection,
    out: &mut Outbox,
    project: &ProjectId,
    is_it: impl Fn(&GithubLink) -> bool,
    new: impl Fn(&GithubLink) -> GithubLink,
) -> anyhow::Result<()> {
    let led = |link: &GithubLink| if is_it(link) { new(link) } else { link.clone() };
    for session in sessions::list(db, Some(project))? {
        let held: Vec<GithubLink> = session
            .issue
            .iter()
            .chain(&session.more_issues)
            .cloned()
            .collect();
        let links: Vec<GithubLink> = held.iter().map(led).collect();
        let pull = session.pull.as_ref().map(led);
        let mut changed = None;
        if links != held {
            changed = sessions::set_issues(db, &session.id, &links)?;
        }
        if pull != session.pull {
            changed = sessions::set_links(db, &session.id, links.first(), pull.as_ref())?;
        }
        if let Some(session) = changed {
            out.broadcast::<OnSessionChanged>(&session);
        }
    }
    for draft in drafts::posted_in(db, project)? {
        if let Some(link) = draft.posted.clone().filter(|link| is_it(link)) {
            let draft = drafts::posted_as(db, draft, new(&link))?;
            out.broadcast::<OnDraftChanged>(&draft);
        }
    }
    Ok(())
}
