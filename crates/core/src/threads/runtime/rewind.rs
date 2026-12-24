//! The part of a chat's task that keeps what the files were at each message, and takes the chat
//! back to one.

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::Ordering;

use feresa_protocol::{
    AgentKind, Decision, Empty, Item, ItemBody, ItemId, RewindCheck, RewindFile, RewindFiles,
    Rewound, RpcError, StepStatus, ThreadEvent, ThreadMeta, ThreadStatus,
};

use super::ThreadTask;
use crate::git;
use crate::handlers::sessions as session_handlers;
use crate::rewind::points::{Change, Point, Points, TAKE_LIMIT};
use crate::rewind::store::{self as kept, Kept, Undo};
use crate::rewind::transcript::{self, Cut, Prompt};
use crate::rewind::{self, ForkPoint, owners};
use crate::router::{blocking, conflict, internal, not_found, unavailable};
use crate::store::{sessions, threads};

const AT_WORK: &str =
    "Claude is still working in this chat. Wait until it is done, or stop it first.";
const NO_COPY: &str = "Feresa has no copy of the files from then. It keeps one with each message, from this version on and on the device the session runs on.";
const NOT_FOUND: &str = "Claude's own copy of this conversation no longer has this message, so the chat cannot go back to it.";

/// Which files go back, and to what.
struct Plan {
    changes: Vec<Change>,
    own: HashSet<String>,
    now: Point,
    to: Point,
}

#[derive(Clone, Copy)]
enum When {
    Before,
    After,
}

fn is_queued(item: &Item) -> bool {
    matches!(item.body, ItemBody::UserMessage { queued: true, .. })
}

/// Whether the chat's files changed after `since`, as far as its copies tell.
fn changed_after(since: i64, kept: impl Iterator<Item = Kept>) -> bool {
    let mut kept: Vec<Kept> = kept.filter(|it| it.at_ms > 0).collect();
    kept.sort_by_key(|it| it.at_ms);
    kept.iter().enumerate().any(|(at, it)| {
        // Without a copy at its end, its work can go on until the next message.
        let next = kept.get(at + 1);
        let (end, after) = match &it.after {
            Some(after) => (it.at_ms, Some(after)),
            None => (
                next.map_or(i64::MAX, |next| next.at_ms),
                next.and_then(|next| next.before.as_ref()),
            ),
        };
        let same =
            matches!((&it.before, after), (Some(before), Some(after)) if before.tree == after.tree);
        end >= since && !same
    })
}

impl ThreadTask {
    /// The agent has started on the message: until the files are copied, its tools wait.
    pub(super) fn keep_before(&mut self, id: &ItemId) {
        self.keep_files(id.clone(), When::Before);
    }

    /// The agent is at rest: what changes from here until the next message is not its work.
    pub(super) fn keep_after(&mut self) {
        let last = self.state.items.iter().rfind(|item| owners(item).is_some());
        if let Some(id) = last.map(|item| item.id.clone()) {
            self.keep_files(id, When::After);
        }
    }

    fn points(&self) -> Points {
        let folder = rewind::folder(&self.core.config.data_dir, &self.session_id);
        Points::new(folder, &self.workdir)
    }

    fn keep_files(&mut self, item: ItemId, when: When) {
        if self.no_points.load(Ordering::Relaxed) || !git::is_repo(Path::new(&self.workdir)) {
            return;
        }
        let (core, thread, points) = (self.core.clone(), self.id.clone(), self.points());
        let (off, in_turn) = (self.no_points.clone(), self.one_point.clone());
        self.taking.spawn(async move {
            let copy = async {
                let _in_turn = in_turn.lock().await;
                match off.load(Ordering::Relaxed) {
                    true => Ok(None),
                    false => points.take().await.map(Some),
                }
            };
            // The wait for the last copy counts too: Claude Code gives a hook 30 s.
            let point = match tokio::time::timeout(TAKE_LIMIT, copy).await {
                Ok(Ok(Some(point))) => point,
                Ok(Ok(None)) => return,
                Ok(Err(err)) => {
                    tracing::warn!(thread = %thread.0, "copying the files at a message failed: {err:#}");
                    return;
                }
                Err(_) => {
                    tracing::warn!(thread = %thread.0, "copying the files at a message takes too long; no more copies until the chat loads again");
                    off.store(true, Ordering::Relaxed);
                    return;
                }
            };
            let chat = thread.clone();
            let saved = core.store.call(move |db| match when {
                When::Before => kept::set_before(db, &chat, &item, &point),
                When::After => kept::set_after(db, &chat, &item, &point),
            });
            if let Err(err) = saved.await {
                tracing::error!(thread = %thread.0, "saving the files' copy failed: {err:#}");
            }
        });
    }

    /// One copy is done; the tools that waited for the last one go on.
    pub(super) async fn copied(&mut self) {
        if self.taking.is_empty() {
            for ask in std::mem::take(&mut self.held_asks) {
                self.hook(ask).await;
            }
        }
    }

    pub(super) async fn note_given(&self, item: &ItemId, uuid: &str) {
        let (chat, item, uuid) = (self.id.clone(), item.clone(), uuid.to_owned());
        let saved = self
            .core
            .store
            .call(move |db| kept::given(db, &chat, &item, &uuid));
        if let Err(err) = saved.await {
            tracing::error!(thread = %self.id.0, "saving the id of a message failed: {err:#}");
        }
    }

    /// The owner goes on from where a rewind left the chat.
    pub(super) async fn keep_rewound(&mut self) {
        if self.state.meta.rewound.is_none() {
            return;
        }
        // In this order: a way back that is still kept is offered again when the chat loads.
        self.forget_undo().await;
        self.set_rewound(None).await;
    }

    async fn set_rewound(&mut self, rewound: Option<Rewound>) {
        let meta = ThreadMeta {
            rewound,
            ..self.state.meta.clone()
        };
        self.emit(ThreadEvent::Meta { meta }).await;
    }

    fn at_rest(&self) -> Result<(), RpcError> {
        let still = matches!(self.state.status, ThreadStatus::Idle | ThreadStatus::Failed);
        if still && self.quiet() {
            return Ok(());
        }
        Err(conflict(AT_WORK))
    }

    /// Where the owner's message is in the chat.
    fn message_at(&self, id: &ItemId) -> Result<usize, RpcError> {
        if self.kind != AgentKind::Claude {
            return Err(conflict("Only a chat with Claude can go back."));
        }
        let at = self.state.items.iter().rposition(|item| item.id == *id);
        at.filter(|at| owners(&self.state.items[*at]).is_some())
            .ok_or_else(|| not_found("That message is not in the chat any more."))
    }

    fn messages_from(&self, at: usize) -> Vec<&Item> {
        let from = self.state.items[at..].iter();
        from.filter(|item| owners(item).is_some()).collect()
    }

    async fn prompt(&self, at: usize) -> Result<Prompt, RpcError> {
        let item = &self.state.items[at];
        let text = owners(item).unwrap_or_default().to_owned();
        let chat = self.id.clone();
        let kept = self
            .core
            .store
            .call(move |db| kept::of(db, &chat))
            .await
            .map_err(internal)?;
        let given = |item: &Item| kept.get(&item.id)?.uuid.clone();
        let unheard = |item: &Item| {
            let ItemBody::UserMessage { worked, .. } = &item.body else {
                return false;
            };
            worked.is_none() && given(item).is_some()
        };
        let after = self.state.items[at + 1..].iter();
        let after = after.filter(|item| owners(item).is_some());
        let same = |item: &&Item| owners(item) == Some(&text) && !unheard(item);
        Ok(Prompt {
            same_after: after.clone().filter(same).count(),
            later: after.filter_map(given).collect(),
            unheard: unheard(item),
            uuid: given(item),
            text,
        })
    }

    pub(super) async fn rewind_check(&mut self, id: &ItemId) -> Result<RewindCheck, RpcError> {
        let at = self.message_at(id)?;
        self.at_rest()?;
        let messages = self.messages_from(at).len() as u32;
        let files = match self.plan(at).await? {
            Ok(plan) => RewindFiles::Ready {
                changes: plan
                    .changes
                    .into_iter()
                    .map(|change| RewindFile {
                        own: plan.own.contains(&change.path),
                        removed: change.to.is_none(),
                        path: change.path,
                    })
                    .collect(),
            },
            Err(reason) => RewindFiles::Stay {
                reason: reason.into(),
            },
        };
        Ok(RewindCheck { messages, files })
    }

    /// What going back to before the message at `at` does to the files, or why they stay.
    async fn plan(&mut self, at: usize) -> Result<Result<Plan, &'static str>, RpcError> {
        while self.taking.join_next().await.is_some() {}
        let messages: Vec<ItemId> = self
            .messages_from(at)
            .iter()
            .map(|item| item.id.clone())
            .collect();
        let since = self.state.items[at].at_ms;
        let (chat, session_id) = (self.id.clone(), self.session_id.clone());
        let read = self.core.store.call(move |db| {
            let session = sessions::get(db, &session_id)?;
            let mut others = Vec::new();
            for thread in threads::list(db, &session_id)? {
                if thread.id != chat {
                    let kept = kept::of(db, &thread.id)?;
                    others.push((thread, kept));
                }
            }
            Ok((session, kept::of(db, &chat)?, others))
        });
        let (session, kept, others) = read.await.map_err(internal)?;
        let session = session.ok_or_else(|| not_found("That session does not exist."))?;
        if session.worktree.is_none() {
            return Ok(Err(
                "This session works in the project's own folder, where others may have changed files too, so its files stay as they are.",
            ));
        }
        if session_handlers::shares_worktree(&self.core, &session).await? {
            return Ok(Err(
                "Another session works in the same folder, so its files stay as they are.",
            ));
        }
        for (thread, points) in &others {
            let resting = matches!(thread.status, ThreadStatus::Idle | ThreadStatus::Failed);
            if !resting || thread.background_agents > 0 {
                return Ok(Err(
                    "Another chat of this session is at work on the files, so they stay as they are.",
                ));
            }
            if changed_after(since, points.values().cloned()) {
                return Ok(Err(
                    "Another chat of this session has changed files since this message, so they stay as they are.",
                ));
            }
        }
        let points: Vec<_> = messages.iter().map(|id| kept.get(id)).collect();
        let befores: Option<Vec<&Point>> = points
            .iter()
            .map(|kept| kept.and_then(|kept| kept.before.as_ref()))
            .collect();
        let Some(befores) = befores else {
            return Ok(Err(NO_COPY));
        };
        let files = self.points();
        let planned = async {
            let now = files.take().await?;
            let mut own = HashSet::new();
            for (at, kept) in points.iter().enumerate() {
                let next = befores.get(at + 1).copied().unwrap_or(&now);
                let after = kept.and_then(|kept| kept.after.as_ref());
                // Without the copy at its end, what the last turn did cannot be told from the rest.
                let from = after.or((at + 1 == points.len()).then_some(befores[at]));
                if let Some(from) = from {
                    own.extend(files.paths_changed(&from.tree, &next.tree).await?);
                }
            }
            let to = befores[0].clone();
            let changes = files.changes(&now.tree, &to.tree).await?;
            let changes = files.known(changes, &to.tree).await?;
            anyhow::Ok(Plan {
                changes,
                own,
                now,
                to,
            })
        };
        Ok(planned.await.map_err(|err| {
            tracing::warn!(thread = %self.id.0, "comparing the files with a message's failed: {err:#}");
            "Git could not say what changed since this message, so the files stay as they are."
        }))
    }

    /// The plan, unless it takes changes of the owner's that they were not told of.
    async fn told_plan(&mut self, at: usize, losing: &[String]) -> Result<Plan, RpcError> {
        let plan = self.plan(at).await?.map_err(conflict)?;
        let told = |path: &String| losing.contains(path);
        let untold = |change: &&Change| plan.own.contains(&change.path) && !told(&change.path);
        match plan.changes.iter().find(untold) {
            Some(change) => Err(conflict(format!(
                "{} has changed since you were asked. Look at the files again.",
                change.path
            ))),
            None => Ok(plan),
        }
    }

    async fn cut_before(&self, at: usize) -> Result<Option<String>, RpcError> {
        let Some(id) = self.agent_session_id.clone() else {
            return Ok(None);
        };
        let prompt = self.prompt(at).await?;
        let home = self.core.config.claude_home.status().await;
        let projects = home.map_err(internal)?.projects_dir;
        let cut = blocking(move || transcript::cut(&projects, &id, Some(&prompt), None)).await?;
        match cut.map_err(internal)? {
            Cut::Made(id) => Ok(Some(id)),
            Cut::Empty => Ok(None),
            Cut::NotFound => Err(conflict(NOT_FOUND)),
        }
    }

    pub(super) async fn rewind(
        &mut self,
        id: &ItemId,
        with_files: bool,
        losing: &[String],
    ) -> Result<Empty, RpcError> {
        let at = self.message_at(id)?;
        self.at_rest()?;
        if with_files {
            self.told_plan(at, losing).await?;
        }
        // Its last lines are in the conversation once it is gone, and it has no file open.
        self.settle().await;
        self.at_rest()?;
        self.kill_agent().await;
        self.agent_state_ended().await;
        let agent_session_id = self.cut_before(at).await?;
        // Again, as the files may have changed while the agent ended.
        let plan = match with_files {
            true => Some(self.told_plan(at, losing).await?),
            false => None,
        };

        let first = self.way_back().await?;
        let since = match (&plan, first.as_ref().and_then(|first| first.tree.as_ref())) {
            (Some(plan), Some(tree)) => {
                let since = self.points().paths_changed(tree, &plan.now.tree).await;
                since.map_err(internal)?
            }
            _ => HashSet::new(),
        };
        let (changes, tree) = plan.map_or((Vec::new(), None), |plan| {
            (plan.changes, Some(plan.to.tree))
        });
        // What waits for Retry stays, as it was never part of the conversation.
        let going = self.state.items[at..].iter();
        let going: Vec<Item> = going.filter(|item| !is_queued(item)).cloned().collect();
        let gone: Vec<ItemId> = going.iter().rev().map(|item| item.id.clone()).collect();
        let failed = self.state.status == ThreadStatus::Failed;
        let undo = Undo {
            items: going,
            agent_session_id: self.agent_session_id.clone(),
            failed: failed.then_some(self.resumable),
            changes: changes.clone(),
            tree,
        };
        let undo = match first.clone() {
            Some(first) => undo.after(first, &since),
            None => undo,
        };
        let rewound = undo.rewound();
        self.keep_way_back(undo).await?;
        if let Err(err) = self.points().put(&changes).await {
            tracing::warn!(thread = %self.id.0, "putting the files back failed: {err:#}");
            match first {
                Some(first) => self.keep_way_back(first).await?,
                None => self.forget_undo().await,
            }
            return Err(unavailable(format!(
                "The files could not go back, so the chat stays as it is: {err:#}"
            )));
        }
        self.remember_session(agent_session_id).await;
        for item_id in gone {
            self.emit(ThreadEvent::Removed { item_id }).await;
        }
        let waiting = failed && !self.queued().is_empty();
        self.start_over(waiting.then_some(false)).await;
        self.set_rewound(Some(rewound)).await;
        self.save().await;
        Ok(Empty {})
    }

    async fn way_back(&self) -> Result<Option<Undo>, RpcError> {
        if self.state.meta.rewound.is_none() {
            return Ok(None);
        }
        let id = self.id.clone();
        let undo = self.core.store.call(move |db| kept::undo(db, &id));
        undo.await.map_err(internal)
    }

    async fn keep_way_back(&self, undo: Undo) -> Result<(), RpcError> {
        let id = self.id.clone();
        let saved = self
            .core
            .store
            .call(move |db| kept::set_undo(db, &id, &undo));
        saved.await.map_err(internal)
    }

    async fn forget_undo(&self) {
        let id = self.id.clone();
        let forgotten = self.core.store.call(move |db| kept::forget_undo(db, &id));
        if let Err(err) = forgotten.await {
            tracing::error!(thread = %self.id.0, "forgetting the way back from a rewind failed: {err:#}");
        }
    }

    /// At rest, or `failed` with a turn that can be carried on or not.
    async fn start_over(&mut self, failed: Option<bool>) {
        self.resumes = 0;
        self.context = None;
        self.passed_over = None;
        self.resumable = failed.unwrap_or(false);
        let (id, resumable) = (self.id.clone(), self.resumable);
        let saved = self
            .core
            .store
            .call(move |db| threads::set_resumable(db, &id, resumable));
        if let Err(err) = saved.await {
            tracing::error!(thread = %self.id.0, "saving how the chat stands failed: {err:#}");
        }
        let status = match failed {
            Some(_) => ThreadStatus::Failed,
            None => ThreadStatus::Idle,
        };
        self.set_status(status).await;
    }

    pub(super) async fn rewind_undo(&mut self) -> Result<Empty, RpcError> {
        self.at_rest()?;
        let Some(undo) = self.way_back().await? else {
            return Err(conflict("There is nothing to undo any more."));
        };
        self.settle().await;
        self.at_rest()?;
        self.kill_agent().await;
        self.agent_state_ended().await;
        let mut left = Vec::new();
        if let Some(tree) = &undo.tree {
            let files = self.points();
            let back = async {
                let now = files.take().await?;
                let since = files.paths_changed(tree, &now.tree).await?;
                let back: Vec<Change> = undo.changes.iter().cloned().map(Change::back).collect();
                let unseen = files.unseen(&back).await?;
                let (stay, go): (Vec<Change>, Vec<Change>) = back.into_iter().partition(|change| {
                    since.contains(&change.path) || unseen.contains(&change.path)
                });
                files.put(&go).await?;
                anyhow::Ok(stay)
            };
            left = back.await.map_err(|err| {
                tracing::warn!(thread = %self.id.0, "undoing a rewind of the files failed: {err:#}");
                unavailable(format!("The files could not be put back: {err:#}"))
            })?;
        }
        for item in undo.items {
            self.emit(ThreadEvent::Upsert { item }).await;
        }
        self.remember_session(undo.agent_session_id).await;
        self.start_over(undo.failed).await;
        self.set_rewound(None).await;
        if !left.is_empty() {
            let names: Vec<_> = left.into_iter().map(|change| change.path).collect();
            let text = format!(
                "Changed since the chat went back, so left as they are: {}.",
                names.join(", ")
            );
            self.notice(feresa_protocol::NoticeKind::Info, text).await;
        }
        self.save().await;
        self.forget_undo().await;
        Ok(Empty {})
    }

    /// The chat up to the end of what the agent did for the message that `id` answers.
    pub(super) async fn fork_point(&mut self, id: &ItemId) -> Result<ForkPoint, RpcError> {
        if self.kind != AgentKind::Claude {
            return Err(conflict("Only a chat with Claude can be forked."));
        }
        let items = &self.state.items;
        let at = items.iter().rposition(|item| item.id == *id);
        let at = at.ok_or_else(|| not_found("That reply is not in the chat any more."))?;
        let next = items[at + 1..]
            .iter()
            .position(|item| owners(item).is_some());
        let next = next.map(|after| at + 1 + after);
        if next.is_none() {
            self.at_rest()?;
        }
        while self.taking.join_next().await.is_some() {}
        self.copied().await;
        let chat = self.id.clone();
        let kept = self.core.store.call(move |db| kept::of(db, &chat));
        let mut kept = kept.await.map_err(internal)?;
        let end = next.unwrap_or(self.state.items.len());
        let asked = self.state.items[..end]
            .iter()
            .rfind(|item| owners(item).is_some());
        let after = asked.and_then(|item| kept.remove(&item.id)?.after);
        let prompt = match next {
            Some(at) => Some(self.prompt(at).await?),
            None => None,
        };
        let before_next = next.and_then(|at| kept.remove(&self.state.items[at].id)?.before);
        let items = self.state.items[..end].iter();
        let items =
            items.filter(|item| !matches!(item.body, ItemBody::UserMessage { queued: true, .. }));
        let meta = ThreadMeta {
            remote_control: None,
            compacting: None,
            background_agents: 0,
            background_tasks: Vec::new(),
            rewound: None,
            ..self.state.meta.clone()
        };
        Ok(ForkPoint {
            items: items.cloned().map(over).collect(),
            meta,
            agent_session_id: self.agent_session_id.clone(),
            next: prompt,
            files: after.or(before_next),
        })
    }
}

/// The item in a chat whose agent never had it under way.
fn over(mut item: Item) -> Item {
    match &mut item.body {
        ItemBody::ToolStep(step) => stop(&mut step.status),
        ItemBody::Subagent { status, .. } => stop(status),
        ItemBody::Approval(approval) => expire(&mut approval.state),
        ItemBody::Question(question) => expire(&mut question.state),
        ItemBody::PlanProposal { state, .. } => expire(state),
        ItemBody::UserMessage {
            worked: Some(worked),
            ..
        } => worked.since_ms = None,
        _ => {}
    }
    item
}

fn stop(status: &mut StepStatus) {
    if matches!(status, StepStatus::Running | StepStatus::Pending) {
        *status = StepStatus::Stopped;
    }
}

fn expire(state: &mut Decision) {
    if *state == Decision::Pending {
        *state = Decision::Expired;
    }
}
