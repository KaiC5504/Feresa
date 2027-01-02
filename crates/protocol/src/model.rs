use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::rpc::is_false;
use crate::{Compacted, GithubLink, ItemId, ProjectId, SessionId, SessionPlace, ThreadId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    Claude,
    Codex,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Project {
    pub id: ProjectId,
    pub name: String,
    pub path: String,
    pub is_git: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub github: Option<GithubRepo>,
    /// Its place in the sidebar: lower comes first. A new project comes before every other.
    #[serde(default)]
    pub position: i64,
    /// Whether the sidebar folds its sessions away under its folder row.
    #[serde(default)]
    pub collapsed: bool,
    /// Holds the chats without a project, each in a folder of its own inside this one's. There is
    /// one at most.
    #[serde(default, skip_serializing_if = "is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub chats: bool,
    /// Its own app icon as a small picture, in a `data:` address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub icon: Option<String>,
    pub created_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct GithubRepo {
    pub owner: String,
    pub repo: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Session {
    pub id: SessionId,
    pub project_id: ProjectId,
    pub title: String,
    pub workdir: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub worktree: Option<Worktree>,
    /// The worktree its chats made and work in now, for a session in the project's own folder.
    /// `workdir` stays that folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub works_in: Option<String>,
    /// The branch checked out in `works_in`, or else in `workdir`; the short commit id when HEAD
    /// is detached, and absent outside a repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub branch: Option<String>,
    pub pinned: bool,
    pub archived: bool,
    pub status: SessionStatus,
    /// Present while no chat of it is in a turn and something is still waited for: by a chat, which
    /// counts as running, or by Feresa for its pull request's checks, which does not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub waiting: Option<Waiting>,
    /// Whether any of its chats is unread; like `status`, it follows from its threads.
    #[serde(default)]
    pub unread: bool,
    /// Its place among all sessions, which orders each group (active, done, idle) of its project's
    /// list: lower comes first. A new session, and one that joins another group, comes before
    /// every other.
    #[serde(default)]
    pub position: i64,
    /// Its place in the Pinned list while pinned, which keeps an order of its own: lower comes
    /// first, and a session just pinned comes before every other there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pinned_position: Option<i64>,
    /// Its Claude said it is done and Feresa found nothing a delete would lose; until a chat of
    /// it works again.
    #[serde(default, skip_serializing_if = "is_false")]
    pub safe_to_remove: bool,
    /// The issue it was started from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub issue: Option<GithubLink>,
    /// The issues it was started from after the first, which is `issue`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more_issues: Vec<GithubLink>,
    /// The pull request it was started from, or the one made from its branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pull: Option<GithubLink>,
    #[serde(default, skip_serializing_if = "SessionPlace::is_here")]
    pub place: SessionPlace,
    /// How many times it changed hands between devices. Of two devices with a copy, the one with
    /// the higher number knows better where it runs.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[ts(as = "Option<u64>", optional)]
    pub epoch: u64,
    /// The name of the project this chat without one became.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub became: Option<String>,
    pub created_ms: i64,
    pub updated_ms: i64,
}

impl Session {
    /// The folder whose branch, changes and pull request are the session's.
    pub fn folder(&self) -> &str {
        self.works_in.as_deref().unwrap_or(&self.workdir)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Worktree {
    pub branch: String,
    pub base: String,
    pub made_by_feresa: bool,
}

/// What deleting a session would lose.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DeleteCheck {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub worktree: Option<WorktreeCheck>,
    /// Another session works in the worktree, so deleting this one leaves it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub shared: bool,
    /// Names this answer, so a delete can agree to exactly the losses it told of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub id: Option<String>,
    /// Why git cannot tell what would be lost; only `force` deletes the session then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unreadable: Option<String>,
    /// What the session made besides its own worktree, and goes with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<MadeCheck>>", optional)]
    pub made: Vec<MadeCheck>,
    /// The pull requests Feresa still waits to merge, and would not merge any more.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<u32>>", optional)]
    pub merging: Vec<u32>,
    /// What the project runs after a merge has not ended.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub after_merge: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum MadeKind {
    /// The session's temp folder.
    Temp,
    /// A worktree one of its commands added, or a repository in its temp folder.
    Worktree,
    /// The folder of a chat without a project.
    Chat,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct MadeCheck {
    pub path: String,
    pub kind: MadeKind,
    /// Files changed and not committed.
    pub uncommitted: u32,
    /// Commits only this folder has.
    pub unbranched: u32,
    /// Why it is left where it is, whatever the owner agrees to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub stays: Option<String>,
}

/// A folder that is not known to be the session's, which the owner can have deleted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FolderCheck {
    pub path: String,
    /// What it is, as far as Feresa knows; empty for one that is gone.
    pub whose: String,
    pub gone: bool,
    /// Files changed and not committed.
    pub uncommitted: u32,
    /// Commits only this folder has.
    pub unbranched: u32,
    /// What a project's folder holds that git ignores: files, and folders with a slash at the end.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub ignored: Vec<String>,
    /// Why it cannot be deleted, whatever the owner agrees to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub stays: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FolderChecks {
    /// Names this answer, so a delete can agree to exactly the losses it told of.
    pub id: String,
    pub folders: Vec<FolderCheck>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct MadeSize {
    pub path: String,
    /// Missing when counting it took too long.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct WorktreeCheck {
    pub path: String,
    /// The session's branch; empty when there is none any more that could be deleted.
    pub branch: String,
    /// Files changed and not committed.
    pub uncommitted: u32,
    /// Commits only the worktree has: on no branch of the project's repository and no remote.
    #[serde(default)]
    pub unbranched: u32,
    /// Commits on the branch that no remote has.
    pub unpushed: u32,
    /// Whether the branch is merged into the worktree's base.
    pub merged: bool,
    /// The branch was the owner's before the session, so deleting the session never deletes it.
    #[serde(default)]
    pub branch_kept: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Idle,
    Running,
    NeedsYou,
    Failed,
}

/// What is waited for while the main agent rests. One of the two is there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Waiting {
    /// Words that go after "Waits for": a command's name, "2 agents", "the checks of #12".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub what: Option<String>,
    /// When the agent wakes by itself, with nothing else to wait for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub until_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Thread {
    pub id: ThreadId,
    pub session_id: SessionId,
    pub agent: AgentKind,
    pub title: String,
    pub status: ThreadStatus,
    pub unread: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_session_id: Option<String>,
    /// What the chat waits for in the background, after its turn too: agents, commands and
    /// monitors that end by themselves, and times it wakes at. While there is any, the chat counts
    /// as working. Other devices know it by this name.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub background_agents: u32,
    /// How many of those are not agents.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub background_commands: u32,
    /// Those in words, once its turn is over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub waiting: Option<Waiting>,
    /// Missing from a Feresa that does not keep it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub read: Option<ReadMark>,
    pub created_ms: i64,
    pub updated_ms: i64,
}

/// How far the owner has read what the agent said in a chat.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ReadMark {
    /// Everything said up to then is read.
    pub to_ms: i64,
    /// Read too, though something before them is not.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<ItemId>>", optional)]
    pub after: Vec<ItemId>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ThreadStatus {
    #[default]
    Idle,
    Starting,
    Running,
    NeedsApproval,
    NeedsAnswer,
    Resuming,
    Failed,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadMeta {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mode: Option<String>,
    pub models: Vec<Choice>,
    /// The efforts the chosen model takes.
    pub efforts: Vec<Choice>,
    /// The efforts each model takes, so a model and its effort can be picked in one go.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_efforts: Vec<ModelEfforts>,
    pub modes: Vec<Choice>,
    pub slash_commands: Vec<SlashCommand>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub context: Option<ContextUse>,
    /// The auto-compact window, as Claude Code's `/context` shows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub compact_at: Option<u64>,
    pub rate_limits: Vec<RateLimit>,
    pub mcp_servers: Vec<McpServer>,
    /// What the agent reports paying for the session; absent until it has said.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub account: Option<AccountKind>,
    /// Present while Remote Control is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub remote_control: Option<RemoteControl>,
    /// Present while the agent compacts the conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub compacting: Option<Compacting>,
    /// Agents the agent started in the background that are still working, after its turn too.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub background_agents: u32,
    /// What the agent runs in the background, as it last reported, and the tasks that ended in
    /// the last few seconds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub background_tasks: Vec<BackgroundTask>,
    /// The times at which the agent has Claude Code wake it, as of the end of its last turn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<WakeUp>>", optional)]
    pub wake_ups: Vec<WakeUp>,
    /// The chat was taken back to an earlier message, which can be undone until the next is sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub rewound: Option<Rewound>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct WakeUp {
    pub id: String,
    /// What the agent told itself to do then, shortened.
    pub prompt: String,
    pub at_ms: i64,
    /// It comes again after that.
    #[serde(default, skip_serializing_if = "is_false")]
    pub repeats: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Rewound {
    pub messages: u32,
    pub files: u32,
}

impl Thread {
    /// The agents among what it waits for. Unlike a command, they go on with what the chat had
    /// in hand.
    pub fn agents_at_work(&self) -> u32 {
        self.background_agents
            .saturating_sub(self.background_commands)
    }
}

impl ThreadMeta {
    /// The commands, monitors and other tasks in the background that the chat waits for: what a
    /// subagent started is that one's to wait for.
    pub fn commands_waited_for(&self) -> impl DoubleEndedIterator<Item = &BackgroundTask> {
        self.background_tasks.iter().filter(|task| {
            task.ended.is_none()
                && !task.for_good
                && !task.by_subagent
                && !matches!(task.kind, TaskKind::Agent | TaskKind::Workflow)
        })
    }

    /// How much runs in the background that wakes the agent when it ends.
    pub fn waits_for(&self) -> u32 {
        let rest = self.commands_waited_for().count() + self.wake_ups.len();
        self.background_agents + u32::try_from(rest).unwrap_or(u32::MAX)
    }

    /// The same in words. What ends by itself goes before a time, which is often set only to look
    /// after it.
    pub fn waiting(&self) -> Option<Waiting> {
        let mut commands = self.commands_waited_for().map(|task| task.name.trim());
        let what = match (self.background_agents, commands.next_back()) {
            (0, Some("")) => Some("a command".to_owned()),
            (0, Some(name)) => Some(name.to_owned()),
            (0, None) => None,
            (1, _) => Some("1 agent".to_owned()),
            (agents, _) => Some(format!("{agents} agents")),
        };
        let until_ms = match what {
            Some(_) => None,
            None => Some(self.wake_ups.iter().map(|it| it.at_ms).min()?),
        };
        Some(Waiting { what, until_ms })
    }

    /// Ends every background task still running, as when the agent's process goes; true when
    /// anything changed.
    pub fn stop_background(&mut self, at_ms: i64) -> bool {
        let mut changed = std::mem::take(&mut self.background_agents) > 0;
        changed |= !std::mem::take(&mut self.wake_ups).is_empty();
        for task in &mut self.background_tasks {
            if task.ended.is_none() {
                task.ended = Some(TaskEnd {
                    outcome: TaskOutcome::Stopped,
                    at_ms,
                });
                changed = true;
            }
        }
        changed
    }
}

fn is_zero<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// A sub-agent, shell command, monitor or workflow the agent runs in the background.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct BackgroundTask {
    pub id: String,
    pub kind: TaskKind,
    /// What the agent called it, or its command line when the agent gave no name.
    pub name: String,
    /// An agent's type, a command's or monitor's command line, or a workflow's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<String>,
    /// Started by a sub-agent, not by the main agent.
    #[serde(default, skip_serializing_if = "is_false")]
    pub by_subagent: bool,
    /// A server or a watcher, which does not end by itself, so nothing waits for it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub for_good: bool,
    /// The tool call that started it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub item_id: Option<ItemId>,
    pub started_ms: i64,
    /// Absent while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ended: Option<TaskEnd>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Agent,
    Command,
    Monitor,
    Workflow,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct TaskEnd {
    pub outcome: TaskOutcome,
    pub at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TaskOutcome {
    Done,
    Failed,
    Stopped,
}

/// A compaction under way. Claude Code reports no progress, so the interface estimates it from
/// these.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct Compacting {
    pub started_ms: i64,
    /// Tokens in the context when it started, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_tokens: Option<u64>,
    /// The last compaction on this install with all its figures, which the estimate is scaled
    /// by; absent before the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<Compacted>,
}

/// The Remote Control link and session name, as far as Claude Code's reply gave them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct RemoteControl {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AccountKind {
    Subscription,
    ApiKey,
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Choice {
    pub id: String,
    pub label: String,
}

/// A model, by its choice's id, and the effort levels it takes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ModelEfforts {
    pub model: String,
    pub efforts: Vec<Choice>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SlashCommand {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ContextUse {
    pub used_tokens: u64,
    pub max_tokens: u64,
}

/// What is in the agent's context, from its own report.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct ContextReport {
    pub used: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<u64>,
    /// What takes up the context, largest first.
    pub categories: Vec<ContextCategory>,
    /// The messages' share split by kind: tool calls, tool results, attachments, assistant, user.
    pub breakdown: Vec<ContextCategory>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ContextCategory {
    pub name: String,
    pub tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct RateLimit {
    pub label: String,
    pub used_percent: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resets_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct McpServer {
    pub name: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cost_usd: Option<f64>,
    pub duration_ms: u64,
}

/// How busy the PC is. Sizes are in bytes, rounded so that only a change worth showing is one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Load {
    /// In percent, over all threads.
    pub cpu: u8,
    pub threads: u32,
    pub ram_used: u64,
    pub ram_total: u64,
    /// Every fixed drive.
    pub drives: Vec<Drive>,
    /// The letter of the drive temporary files go to; told of a device while a command runs there,
    /// the one it runs on.
    pub temp_drive: String,
    /// Past the limit at which working Claudes are told.
    pub cpu_high: bool,
    pub ram_high: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Drive {
    pub letter: String,
    pub free: u64,
    pub total: u64,
    /// So little space is left that it needs attention.
    pub low: bool,
}
