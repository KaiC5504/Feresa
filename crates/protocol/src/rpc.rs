use serde::{Deserialize, Serialize, de::DeserializeOwned};
use ts_rs::TS;

use crate::{
    AfterMerge, AfterMergeDecideParams, AfterMergeParams, AfterMergeProposeParams, AgentKind,
    AppAsked, AppInstall, AppPrograms, AppUseParams, AtWork, Bookmark, BrowserAnswerParams,
    BrowserAsked, BrowserForgetParams, BrowserHistoryParams, BrowserLookedParams,
    BrowserPictureParams, BrowserSetBookmarkParams, BrowserSuggestParams, BrowserUseParams,
    BrowserVisitParams, Changes, ChatPrograms, Completed, ContextReport, Decision, DefaultBranches,
    DeleteCheck, DeviceCheckProjectParams, DeviceCheckUp, DeviceCheckUpParams,
    DeviceDefaultBranchParams, DeviceFolders, DeviceFoldersParams, DeviceLocalFilesParams,
    DevicePairAddressParams, DevicePairConfirmParams, DevicePairPickParams, DeviceRenameParams,
    DeviceRunEnded, DeviceRunOutput, DeviceRunParams, DeviceSendFilesParams,
    DeviceSendProjectParams, DeviceSetRunsFolderParams, DeviceStopFilesParams,
    DeviceTaskStopParams, DeviceTasks, DeviceTasksWatchParams, DeviceUnpairParams, Devices,
    DownloadRecord, DraftCreateParams, DraftIdParams, DraftUpdateParams, FileAskParams, FileAsked,
    FileAttachment, FileDiff, FileRead, FileReadParams, FileWriteParams, FileWritten,
    FilesFolderParams, FilesNamedParams, FolderChecks, FolderListing, GithubChangeIssueParams,
    GithubChangeParams, GithubChangedIssue, GithubComment, GithubCommentParams, GithubCounts,
    GithubCreateIssueParams, GithubCreatePrParams, GithubImageParams, GithubIssue,
    GithubItemParams, GithubLink, GithubListParams, GithubMeta, GithubPage, GithubPrPreviewParams,
    GithubProjectParams, GithubPull, GithubPullChecks, GithubReadParams, GithubSetStateParams,
    GithubStatus, GithubSummary, GithubSummaryParams, GithubText, GithubWriteIssueParams,
    GithubWriteIssueStopParams, IssueDraft, IssueSoFar, Item, ItemId, Landing, LandingAnswer,
    LandingAskParams, LandingCancelParams, LandingChanged, LandingOutputParams, Load, LocalFiles,
    LocalIssueChanged, LocalIssueFollowParams, LocalIssuePostParams, LocalIssueText,
    LocalIssueUpdateParams, LocalIssuesReadParams, MacClosed, MacCommands, MadeSize, Move,
    MoveCheck, OutsideAllowParams, OutsideOpinion, OutsideTextParams, OwnerAsked, PageAnswer,
    PageLook, PageLookOver, PageSeen, PageSuggestion, PageVisit, PhoneLogPage, PhoneLogParams,
    PhoneRemoveParams, PhoneSendFilesParams, PhoneSetPushKeyParams, PhoneStatus,
    PhoneStopFilesParams, PrPreview, ProgramStopParams, ProgramStopped, Programs,
    ProgramsListParams, ProgramsWatchParams, Project, ProjectCheck, ProjectCreateParams, ProjectId,
    ProjectProposal, ProjectProposalParams, ProjectProposeParams, ReadMark, ScreenAsked,
    ScreenUseParams, Session, SessionId, SessionMoveCancelParams, SessionMoveCheckParams,
    SessionMoveParams, SessionTakeParams, SimulatorAsked, SimulatorUseParams, SkillApproveParams,
    SkillFileParams, SkillFileShown, SkillIdParams, SkillLockSetParams, SkillLockState,
    SkillProposal, SkillProposeParams, SlashCommand, SshFile, SshFolder, SshFolderParams,
    SshPathParams, SshSendParams, SshSent, SshTransfer, SshTransferParams, Terminal,
    TerminalAttach, TerminalId, TerminalOutput, TerminalRemoved, Thread, ThreadAlert, ThreadEvent,
    ThreadId, ThreadMeta, Trip, TripFixedParams, TripFixing, TripIdParams, TripInstalled,
    TripsByItself, WebImageParams, WorkThrough, WorkThroughChanged, WorkThroughParams,
    WorkThroughPickParams, WorkThroughStartParams, WorkThroughStartPickedParams, WrittenIssue,
};

pub trait Method {
    const NAME: &'static str;
    type Params: Serialize + DeserializeOwned + TS + 'static;
    type Result: Serialize + DeserializeOwned + TS + 'static;
}

pub trait EventKind {
    const NAME: &'static str;
    type Data: Serialize + DeserializeOwned + TS + 'static;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct RpcError {
    pub code: ErrorCode,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    BadRequest,
    NotFound,
    Conflict,
    AgentMissing,
    AgentSignedOut,
    AgentBusy,
    Unavailable,
    /// `gh` is missing or signed out, or the project has no GitHub remote; the message says which.
    GithubUnavailable,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(untagged)]
pub enum ClientFrame {
    Request {
        id: u64,
        /// Made by whoever asks, for a request that does something: the core does what it asks a
        /// single time, and answers the same again to any other request with it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        once: Option<String>,
        method: String,
        params: serde_json::Value,
    },
}

/// Untagged: a frame is told apart by whether it has `result`, `error` or `event`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(untagged)]
pub enum ServerFrame {
    Result {
        id: u64,
        result: serde_json::Value,
    },
    Error {
        id: u64,
        error: RpcError,
    },
    Event {
        event: String,
        data: serde_json::Value,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadEventData {
    pub thread_id: ThreadId,
    pub seq: u64,
    pub event: ThreadEvent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SessionRemoved {
    pub session_id: SessionId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ProjectRemoved {
    pub project_id: ProjectId,
}

/// `items` are the thread's items from index `first_index` on, out of `total_items`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadSnapshot {
    pub thread: Thread,
    pub seq: u64,
    pub total_items: u32,
    pub first_index: u32,
    pub items: Vec<Item>,
    /// The last list of steps, when it stands before `items`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub steps: Option<Item>,
    pub meta: ThreadMeta,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ImageInput {
    pub media_type: String,
    pub data_base64: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Empty {}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct CoreHandoverParams {
    /// The core that waits for its turn, by its process.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct HelloParams {
    pub protocol_version: u32,
    pub client: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct HelloResult {
    pub protocol_version: u32,
    pub core_version: String,
    pub dev: bool,
    /// When the database was missing as this core started and a backup was put in its place:
    /// the time that backup was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub restored_from_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TakenBack {
    /// None of them was stopped.
    pub all: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ProjectListParams {}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ProjectAddParams {
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ProjectRemoveCheckParams {
    pub project_id: ProjectId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ProjectRemoveParams {
    pub project_id: ProjectId,
    /// The `project.remove_check` whose losses the owner agreed to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agreed: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ProjectUpdateParams {
    pub project_id: ProjectId,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub collapsed: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ProjectCommandsParams {
    pub project_id: ProjectId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct StartSettingsParams {
    pub project_id: ProjectId,
}

/// How a project's sessions start.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct StartSettings {
    /// The skill the first message from an issue runs through, by name without the slash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub skill: Option<String>,
    /// Whether the project has that skill, as far as is known. Without it the message goes
    /// without, as Claude Code would refuse the whole message.
    pub skill_ready: bool,
    /// The files and folders a new worktree gets, as far as git does not track them. Named from
    /// the project's folder, with `/` between the parts and after a folder.
    pub files: Vec<String>,
    /// What Feresa runs in the project's folder, in Git Bash, after it has merged a pull request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub after_merge: Option<String>,
    /// What that does, for the bar while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub after_merge_about: Option<String>,
    /// How the project's iPhone app is installed after one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub app_install: Option<AppInstall>,
    /// Whether Feresa found that in the project's code, and the owner set none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub app_install_found: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SetStartSettingsParams {
    pub project_id: ProjectId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub skill: Option<String>,
    pub files: Vec<String>,
    /// `""` for nothing; without it that stays as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub after_merge: Option<String>,
    /// What that does; the same goes for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub after_merge_about: Option<String>,
    /// With an empty command for none, also where the code names one; without it that stays as it
    /// is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub app_install: Option<AppInstall>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct UntrackedParams {
    pub project_id: ProjectId,
    /// Named from the project's folder; `""` for that folder.
    pub folder: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct OwnWorkParams {
    pub project_id: ProjectId,
}

/// The work in a project's own folder that is only on this device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct OwnWork {
    /// Without a remote every commit is only here, and none is counted.
    pub has_remote: bool,
    /// On its branch and on no branch of the remote, as last fetched.
    pub commits: u32,
    /// Changed or new, and not committed.
    pub files: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SessionFromOwnParams {
    pub project_id: ProjectId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct UntrackedEntry {
    pub name: String,
    pub folder: bool,
    /// `false` for a folder git tracks that only leads to files it does not.
    pub copyable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ProjectReorderParams {
    pub project_ids: Vec<ProjectId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SessionListParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<ProjectId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SessionCreateParams {
    pub project_id: ProjectId,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    /// Gives the session a new worktree of its own, on a new branch.
    #[serde(default, skip_serializing_if = "is_false")]
    pub worktree: bool,
    /// Starts it from an issue (a worktree on a new `issue-<n>` branch) or a pull request (a
    /// worktree on its head); `worktree` is then implied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub from: Option<GithubLink>,
    /// With an issue `from`: the other issues the one session works on, in a worktree on a new
    /// `issues-<a>-<b>-…` branch.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more_issues: Vec<GithubLink>,
}

/// What a session that gets a worktree is at while it is being made, told as each step begins.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SessionMaking {
    pub project_id: ProjectId,
    /// What it starts from, as `session.create` was given it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub from: Option<GithubLink>,
    pub step: MakingStep,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MakingStep {
    /// Left out when another session being made in the project just fetched.
    Fetching,
    /// Git checks out the branch.
    Adding,
    /// The files the project's start settings name; left out when there are none.
    Copying { files: u32 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct SessionUpdateParams {
    pub session_id: SessionId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archived: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SessionReorderParams {
    pub session_ids: Vec<SessionId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SessionDeleteParams {
    pub session_id: SessionId,
    /// Also deletes the worktree's branch, unless it was the owner's before the session (the
    /// delete check's `branch_kept`); that branch always stays.
    #[serde(default, skip_serializing_if = "is_false")]
    pub delete_branch: bool,
    /// Deletes whatever the worktree and branch hold, for one git cannot read.
    #[serde(default, skip_serializing_if = "is_false")]
    pub force: bool,
    /// The `id` of the delete check whose losses the owner agreed to; one that would lose
    /// anything else is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agreed: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct SessionDeleted {
    /// Tells the owner why the branch that was to go is still there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_stays: Option<String>,
    /// Tells the owner which folders the session made are still there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folders_stay: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SessionDeleteCheckParams {
    pub session_id: SessionId,
}

/// From Feresa's MCP server, on Claude's `finish_session`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SessionFinishParams {
    /// The chat whose Claude asks; its own turn does not count as work still running.
    pub thread_id: ThreadId,
    /// Lets the scratch repositories in the session's temp folder go with their unsaved work: the
    /// code an earlier answer gave for them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub scratch_repositories: Option<String>,
    /// What Claude wrote for the card, which Feresa shows by itself when a merge has to end first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub card: Option<FinishCard>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FinishCard {
    pub summary: String,
    pub completed: Vec<Completed>,
    pub how_to_test: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FinishReport {
    pub safe: bool,
    /// Nothing is left but the merge Feresa waits for, or what runs after it. It checks again by
    /// itself after that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub later: bool,
    /// What keeps the session from being safe to remove.
    pub left: Vec<String>,
    /// What Feresa found and removed.
    pub facts: Vec<String>,
    /// Folders Claude was stopped from deleting that are still there. They keep no session from
    /// being safe to remove.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub still_here: Vec<String>,
}

const SAFE: &str = "Safe to remove.";
const STILL_HERE: &str = "Still here, not known to be this session's:";

fn dashed(lines: &[String]) -> String {
    lines.iter().map(|line| format!("\n- {line}")).collect()
}

fn dashed_under(text: &str, head: &str) -> Vec<String> {
    text.lines()
        .skip_while(|line| *line != head)
        .skip(1)
        .map_while(|line| line.strip_prefix("- ").map(str::to_owned))
        .collect()
}

impl FinishReport {
    /// What `finish_session` answers Claude; `finish_facts_in` reads the facts back for the card.
    pub fn text(&self) -> String {
        let mut still_here = dashed(&self.still_here);
        if !still_here.is_empty() {
            still_here = format!("\n{STILL_HERE}{still_here}");
        }
        if self.safe {
            let mut text = format!(
                "{SAFE}{}{still_here}\nThe owner sees this as a card in the chat. Say in one sentence that the session is safe to remove, without the list.",
                dashed(&self.facts)
            );
            if !still_here.is_empty() {
                text += " Add that the card also names folders still here, which only the owner's click deletes.";
            }
            return text;
        }
        let mut text = format!("Not safe to remove yet:{}", dashed(&self.left));
        if self.later {
            return text
                + "\nNothing else is left. Feresa checks again by itself after that and then shows the owner the card with what you wrote, so do not wait and do not call this again, unless you work on in this session before that: then call it again when that is done, or no card is shown. Until then never say that the session is safe to remove, done with or can be deleted: say that Feresa shows it here once it is. End your turn.";
        }
        if !self.facts.is_empty() {
            text += &format!("\nDone:{}", dashed(&self.facts));
        }
        text += "\nSort these out, asking the owner where it is theirs to decide, and call finish_session again.";
        if !still_here.is_empty() {
            text +=
                &format!("{still_here}\nThose do not keep the session from being safe to remove.");
        }
        text
    }
}

/// The folders a `finish_session` answer names as still there.
pub fn finish_still_here_in(text: &str) -> Vec<String> {
    dashed_under(text, STILL_HERE)
}

/// The facts in a `finish_session` answer that found the session safe to remove.
pub fn finish_facts_in(text: &str) -> Option<Vec<String>> {
    let mut lines = text.lines();
    (lines.next()? == SAFE).then(|| {
        lines
            .map_while(|line| line.strip_prefix("- ").map(str::to_owned))
            .collect()
    })
}

/// The folders on a card of the chat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FoldersParams {
    pub thread_id: ThreadId,
    pub folders: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FoldersAsked {
    /// Those the owner is shown, as they are on disk.
    pub shown: Vec<String>,
    /// Those the owner's click could not delete, each with the reason.
    pub stay: Vec<String>,
}

const ASKED: &str = "Shown to the owner:";

impl FoldersAsked {
    /// What `ask_to_delete` answers Claude; `asked_folders_in` reads the folders back for the card.
    pub fn text(&self) -> String {
        let mut text = format!("{ASKED}{}", dashed(&self.shown));
        if !self.stay.is_empty() {
            text += &format!("\nThese stay:{}", dashed(&self.stay));
        }
        text + "\nOnly the owner's click on the card deletes a folder. Tell them so in one sentence."
    }
}

/// The folders in an `ask_to_delete` answer that the owner is shown.
pub fn asked_folders_in(text: &str) -> Vec<String> {
    dashed_under(text, ASKED)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FolderDeleteParams {
    /// The chat whose card it is on.
    pub thread_id: ThreadId,
    pub folder: String,
    /// The `folder.check` whose losses the owner agreed to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agreed: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadListParams {
    pub session_id: SessionId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadGetParams {
    pub thread_id: ThreadId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadCreateParams {
    pub session_id: SessionId,
    pub agent: AgentKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadOpenParams {
    pub thread_id: ThreadId,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tail: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadCloseParams {
    pub thread_id: ThreadId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadItemsParams {
    pub thread_id: ThreadId,
    pub start: u32,
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadCardsParams {
    pub thread_id: ThreadId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadSendParams {
    pub thread_id: ThreadId,
    pub text: String,
    pub images: Vec<ImageInput>,
    pub mentions: Vec<String>,
    /// Already written into `text` as `@` references; kept so the message can show them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<FileAttachment>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadSendResult {
    pub item_id: ItemId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadStopParams {
    pub thread_id: ThreadId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadSendNowParams {
    pub thread_id: ThreadId,
    pub item_id: ItemId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct QueueHoldParams {
    pub thread_id: ThreadId,
    pub item_id: ItemId,
    pub hold: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct QueueRemoveParams {
    pub thread_id: ThreadId,
    pub item_id: ItemId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct QueueMoveParams {
    pub thread_id: ThreadId,
    pub item_id: ItemId,
    /// The queued message it goes in front of; last without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub before: Option<ItemId>,
}

/// Everything the message says from now on, as in `thread.send`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct QueueEditParams {
    pub thread_id: ThreadId,
    pub item_id: ItemId,
    pub text: String,
    pub images: Vec<ImageInput>,
    pub mentions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<FileAttachment>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadStopTaskParams {
    pub thread_id: ThreadId,
    /// A task's `id` in the thread's `background_tasks`.
    pub task_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadPrewarmParams {
    pub thread_id: ThreadId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadRetryParams {
    pub thread_id: ThreadId,
}

/// One of the owner's messages that went out, or one of the agent's replies.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadPointParams {
    pub thread_id: ThreadId,
    pub item_id: ItemId,
}

/// What taking the chat back to before a message would do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct RewindCheck {
    /// The owner's messages that would leave the chat, this one included.
    pub messages: u32,
    pub files: RewindFiles,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RewindFiles {
    /// They can go back too; empty when none changed.
    Ready { changes: Vec<RewindFile> },
    /// They stay as they are, and why.
    Stay { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct RewindFile {
    pub path: String,
    /// It was not there before the message, so it goes.
    pub removed: bool,
    /// Changed between the agent's turns too, which only the owner or a program of theirs does.
    pub own: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct RewindParams {
    pub thread_id: ThreadId,
    pub item_id: ItemId,
    pub files: bool,
    /// The `own` files the owner was told of; any other found by then answers `conflict`.
    pub losing: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct RewindUndoParams {
    pub thread_id: ThreadId,
}

/// What a session forked from a reply can start with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ForkCheck {
    /// The project can give a session a worktree of its own.
    pub worktree: bool,
    /// Its files can be as they were at the reply.
    pub files: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ForkParams {
    pub thread_id: ThreadId,
    pub item_id: ItemId,
    /// Into a session with a worktree of its own, instead of a tab beside this chat.
    pub new_session: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadRenameParams {
    pub thread_id: ThreadId,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadMarkReadParams {
    pub thread_id: ThreadId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadReadParams {
    pub thread_id: ThreadId,
    pub read: ReadMark,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadContextParams {
    pub thread_id: ThreadId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadRemoteControlParams {
    pub thread_id: ThreadId,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadSetModelParams {
    pub thread_id: ThreadId,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ThreadSetModeParams {
    pub thread_id: ThreadId,
    pub mode: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ApprovalAnswerParams {
    pub thread_id: ThreadId,
    pub item_id: ItemId,
    pub decision: Decision,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct HeldCheckParams {
    pub thread_id: ThreadId,
    pub item_id: ItemId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct QuestionAnswerParams {
    pub thread_id: ThreadId,
    pub item_id: ItemId,
    pub answers: Vec<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct PlanAnswerParams {
    pub thread_id: ThreadId,
    pub item_id: ItemId,
    pub approve: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub feedback: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileSearchParams {
    pub session_id: SessionId,
    pub query: String,
    pub limit: u32,
    /// In the folder the session works in now, rather than its own.
    #[serde(default, skip_serializing_if = "is_false")]
    pub works_in: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FilesExistParams {
    pub session_id: SessionId,
    /// Relative to the session's folder, with `/` or `\` between folders.
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ImageGetParams {
    pub thread_id: ThreadId,
    pub image_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TerminalListParams {
    pub session_id: SessionId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct TerminalCreateParams {
    pub session_id: SessionId,
    /// Signs in to this host over SSH in place of a shell here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Runs this file of the session's folder, from the file's own folder. The shell stays open
    /// after it, and one started later in this terminal does not run it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TerminalAttachParams {
    pub terminal_id: TerminalId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TerminalDetachParams {
    pub terminal_id: TerminalId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TerminalCloseParams {
    pub terminal_id: TerminalId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TerminalInputParams {
    pub terminal_id: TerminalId,
    pub data: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TerminalResizeParams {
    pub terminal_id: TerminalId,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ChangesListParams {
    pub session_id: SessionId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ChangesDiffParams {
    pub session_id: SessionId,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ChangesDiscardParams {
    pub session_id: SessionId,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct LoadWatchParams {
    pub on: bool,
}

pub(crate) fn is_false(value: &bool) -> bool {
    !value
}

pub(crate) trait MethodVisitor {
    fn visit<M: Method>(&mut self);
}

macro_rules! methods {
    ($($(#[$attr:meta])* $method:ident = $name:literal: $params:ty => $result:ty;)*) => {
        $(
            $(#[$attr])*
            #[derive(Debug, Clone, Copy)]
            pub struct $method;

            impl Method for $method {
                const NAME: &'static str = $name;
                type Params = $params;
                type Result = $result;
            }
        )*

        /// Every method's `NAME`, in table order.
        pub const METHOD_NAMES: &[&str] = &[$(<$method as Method>::NAME),*];

        /// Visits every method in table order, so whatever is built from it cannot miss one.
        pub(crate) fn visit_methods(visitor: &mut impl MethodVisitor) {
            $(visitor.visit::<$method>();)*
        }
    };
}

methods! {
    Hello = "hello": HelloParams => HelloResult;
    ProjectList = "project.list": ProjectListParams => Vec<Project>;
    ProjectAdd = "project.add": ProjectAddParams => Project;
    /// The repositories in its sessions' temp folders that hold unsaved work, or have to stay, in
    /// the answer's `made`.
    ProjectRemoveCheck = "project.remove_check": ProjectRemoveCheckParams => DeleteCheck;
    /// Its sessions' temp folders go with it; unsaved work in them, or a pull request that waits to
    /// be merged, that `agreed` does not tell of answers `conflict`. Worktrees and the project's own folder stay.
    ProjectRemove = "project.remove": ProjectRemoveParams => Empty;
    /// Changes the fields that are given.
    ProjectUpdate = "project.update": ProjectUpdateParams => Project;
    /// Puts the projects in this order, in the places they held; every project whose `position`
    /// changed comes back as `project.changed`. Ids no longer in Feresa are left out; an id
    /// given twice answers `bad_request`.
    ProjectReorder = "project.reorder": ProjectReorderParams => Empty;
    /// The slash commands Claude Code last listed in one of the project's chats; before it has in
    /// any, the last it listed anywhere without those that belong to a project. Empty until it has
    /// listed some.
    ProjectCommands = "project.commands": ProjectCommandsParams => Vec<SlashCommand>;
    ProjectStartSettings = "project.start_settings": StartSettingsParams => StartSettings;
    ProjectSetStartSettings = "project.set_start_settings": SetStartSettingsParams => StartSettings;
    /// What a folder of the project holds that git does not track. `bad_request` for a project
    /// that is not a git repository and for a folder outside it.
    ProjectUntracked = "project.untracked": UntrackedParams => Vec<UntrackedEntry>;
    /// `bad_request` for a project that is not a git repository.
    ProjectOwnWork = "project.own_work": OwnWorkParams => OwnWork;
    /// The project that holds the chats without one, made the first time.
    ProjectChats = "project.chats": Empty => Project;
    /// Only from a chat without a project, once its folder has a PLAN.md. Takes the place of the
    /// chat's proposal before it.
    ProjectPropose = "project.propose": ProjectProposeParams => ProjectProposal;
    ProjectProposalGet = "project.proposal": ProjectProposalParams => ProjectProposal;
    ProjectDismiss = "project.dismiss": ProjectProposalParams => ProjectProposal;
    /// Makes the project's folder with a copy of the chat's files, and adds it. A folder that is
    /// there already answers `conflict`; when anything fails nothing is left of the new one.
    ProjectCreate = "project.create": ProjectCreateParams => ProjectProposal;
    SessionList = "session.list": SessionListParams => Vec<Session>;
    SessionCreate = "session.create": SessionCreateParams => Session;
    /// In a new worktree that starts from the project folder's own branch as it is here, the
    /// commits that are on no remote included.
    SessionFromOwn = "session.create_from_own": SessionFromOwnParams => Session;
    SessionUpdate = "session.update": SessionUpdateParams => Session;
    /// As `project.reorder`, for sessions: one project's take this order in the `position`s they
    /// held, the pinned in the `pinned_position`s they held; those that changed come back as
    /// `session.changed`. A list that mixes pinned and unpinned sessions answers `bad_request`.
    SessionReorder = "session.reorder": SessionReorderParams => Empty;
    SessionDelete = "session.delete": SessionDeleteParams => SessionDeleted;
    SessionDeleteCheck = "session.delete_check": SessionDeleteCheckParams => DeleteCheck;
    /// Of the folders in the check's `made`; counting them can take seconds.
    SessionMadeSizes = "session.made_sizes": SessionDeleteCheckParams => Vec<MadeSize>;
    /// Checks that nothing of the session would be lost, removes the extra worktrees and temp
    /// files it made, and marks it safe to remove.
    SessionFinish = "session.finish": SessionFinishParams => FinishReport;
    /// Merges the chat's pull request once its checks have passed, or calls that off. The answer
    /// is for Claude.
    LandingAsk = "landing.ask": LandingAskParams => LandingAnswer;
    LandingList = "landing.list": Empty => Vec<Landing>;
    LandingCancel = "landing.cancel": LandingCancelParams => Empty;
    /// Stops the command that runs after the merge of the session's work.
    LandingStop = "landing.stop": LandingCancelParams => Empty;
    /// The last lines that command printed.
    LandingOutput = "landing.output": LandingOutputParams => Vec<String>;
    /// Takes the place of the project's open suggestion before it.
    AfterMergePropose = "after_merge.propose": AfterMergeProposeParams => AfterMerge;
    AfterMergeGet = "after_merge.get": AfterMergeParams => AfterMerge;
    AfterMergeDecide = "after_merge.decide": AfterMergeDecideParams => AfterMerge;
    /// The open issues Claude may take by itself, in the order it would.
    WorkThroughIssues = "work_through.issues": WorkThroughParams => Vec<GithubSummary>;
    WorkThroughList = "work_through.list": Empty => Vec<WorkThrough>;
    /// Replaces one that has ended; `conflict` while another is under way in the project.
    WorkThroughStart = "work_through.start": WorkThroughStartParams => WorkThrough;
    /// Has Claude pick the issues, which come with `work_through.changed`. Replaces a list not
    /// started yet; `conflict` while another run is under way.
    WorkThroughPick = "work_through.pick": WorkThroughPickParams => WorkThrough;
    /// Starts the issues Claude picked.
    WorkThroughStartPicked = "work_through.start_picked": WorkThroughStartPickedParams => WorkThrough;
    /// Starts no more issues; the ones being worked on go on to their end.
    WorkThroughStop = "work_through.stop": WorkThroughParams => Empty;
    /// Takes one that has ended, or was never started, off the page.
    WorkThroughClear = "work_through.clear": WorkThroughParams => Empty;
    /// Notes the folders Claude asks to have deleted, for a card in the chat; deletes nothing.
    FolderAsk = "folder.ask": FoldersParams => FoldersAsked;
    /// What the folders on a chat's card are, and what deleting each would lose.
    FolderChecksGet = "folder.check": FoldersParams => FolderChecks;
    /// Counting them can take seconds.
    FolderSizes = "folder.sizes": FoldersParams => Vec<MadeSize>;
    /// On the owner's click only. A folder that Claude was not stopped from deleting and has not
    /// asked about answers `not_found`; one that has to stay, or holds unsaved work that `agreed`
    /// does not tell of, `conflict`.
    FolderDelete = "folder.delete": FolderDeleteParams => Empty;
    ThreadList = "thread.list": ThreadListParams => Vec<Thread>;
    /// Unlike `thread.open`, neither subscribes to the chat nor marks it read.
    ThreadGet = "thread.get": ThreadGetParams => Thread;
    ThreadCreate = "thread.create": ThreadCreateParams => Thread;
    /// Also subscribes the connection to the thread's events. Those events can arrive before
    /// this reply: a client holds every `thread.event` for the thread until the snapshot is
    /// in, then applies only those whose `seq` is greater than the snapshot's `seq` and drops
    /// the rest. `tail` defaults to 200 items and is capped at 1000.
    ThreadOpen = "thread.open": ThreadOpenParams => ThreadSnapshot;
    ThreadClose = "thread.close": ThreadCloseParams => Empty;
    /// At most 1000 items, however large `limit` is.
    ThreadItems = "thread.items": ThreadItemsParams => Vec<Item>;
    /// The chat's cards the owner has not decided on, oldest first: drafts neither posted nor
    /// discarded, and skills neither approved nor rejected.
    ThreadCards = "thread.cards": ThreadCardsParams => Vec<Item>;
    ThreadSend = "thread.send": ThreadSendParams => ThreadSendResult;
    /// Ends the running turn and the tool call it is in; background tasks carry on.
    ThreadStop = "thread.stop": ThreadStopParams => Empty;
    /// For a message still marked `queued`, which otherwise goes out when the turn is over: gives
    /// it to the agent now, ahead of the others. The agent reads it before its next step. Nothing
    /// is stopped: a command or an agent the turn waits on carries on in the background. Any
    /// message not marked `queued` answers `conflict`.
    ThreadSendNow = "thread.send_now": ThreadSendNowParams => Empty;
    /// The owner has the message open to change, or no longer: it does not go out meanwhile. Also
    /// over once it is edited, removed or sent now, or the connection ends.
    QueueHold = "thread.queue_hold": QueueHoldParams => Empty;
    /// These three answer `conflict` once the message was given to the agent.
    QueueRemove = "thread.queue_remove": QueueRemoveParams => Empty;
    QueueMove = "thread.queue_move": QueueMoveParams => Empty;
    QueueEdit = "thread.queue_edit": QueueEditParams => Empty;
    /// Stops one task in the thread's `background_tasks`, and whatever that task started; the
    /// turn and the other tasks carry on. A task that is not running answers `conflict`.
    ThreadStopTask = "thread.stop_task": ThreadStopTaskParams => Empty;
    /// Starts the agent ahead of the next message without changing the thread's status. Does
    /// nothing for a thread whose status is `failed`.
    ThreadPrewarm = "thread.prewarm": ThreadPrewarmParams => Empty;
    /// Only for a thread whose status is `failed`: carries on the turn that was cut off, if
    /// there is one, or else starts the agent again so the next message can be sent. Any
    /// other status answers `conflict`.
    ThreadRetry = "thread.retry": ThreadRetryParams => Empty;
    RewindCheckGet = "thread.rewind_check": ThreadPointParams => RewindCheck;
    /// Takes the chat back to before one of the owner's messages; `conflict` while the agent works.
    ThreadRewind = "thread.rewind": RewindParams => Empty;
    /// Until the next message is sent.
    ThreadRewindUndo = "thread.rewind_undo": RewindUndoParams => Empty;
    ForkCheckGet = "thread.fork_check": ThreadPointParams => ForkCheck;
    /// A new chat that goes on from one of the agent's replies.
    ThreadFork = "thread.fork": ForkParams => Thread;
    ThreadRename = "thread.rename": ThreadRenameParams => Thread;
    ThreadMarkRead = "thread.mark_read": ThreadMarkReadParams => Empty;
    /// Adds to what the owner has read of the chat; nothing read before is unread by it.
    ThreadRead = "thread.read": ThreadReadParams => Empty;
    ThreadRemoteControl = "thread.remote_control": ThreadRemoteControlParams => Empty;
    /// Asks a running agent for its context report; without one, the last report kept.
    ThreadContext = "thread.context": ThreadContextParams => ContextReport;
    ThreadSetModel = "thread.set_model": ThreadSetModelParams => Empty;
    ThreadSetMode = "thread.set_mode": ThreadSetModeParams => Empty;
    ApprovalAnswer = "thread.answer_approval": ApprovalAnswerParams => Empty;
    /// Has a held command read again after that failed.
    HeldCheckAgain = "thread.check_held": HeldCheckParams => Empty;
    QuestionAnswer = "thread.answer_question": QuestionAnswerParams => Empty;
    PlanAnswer = "thread.answer_plan": PlanAnswerParams => Empty;
    FileSearch = "files.search": FileSearchParams => Vec<String>;
    /// One answer per path, in order: whether it is a file or folder inside the session's folder.
    /// A path that is absolute or climbs out with `..` is never there.
    FilesExist = "files.exist": FilesExistParams => Vec<bool>;
    /// One folder of the one the session works in, `.git` left out.
    FilesFolder = "files.folder": FilesFolderParams => FolderListing;
    /// One answer per path, in order: the file's path from the folder the session works in, or
    /// nothing for one that is no file in there.
    FilesNamed = "files.named": FilesNamedParams => Vec<Option<String>>;
    /// Like all here that take a `path`, only for a file in the folder the session works in, links
    /// followed.
    FileReadGet = "files.read": FileReadParams => FileRead;
    /// Keeps the file's encoding and line ends. Answers `conflict` when the file is not at `version`.
    FileWrite = "files.write": FileWriteParams => FileWritten;
    /// Has the window that takes `browser.asked` open the file for the owner; `unavailable` while there
    /// is none.
    FileAsk = "files.ask": FileAskParams => FileAsked;
    ImageGet = "image.get": ImageGetParams => ImageInput;
    TerminalList = "terminal.list": TerminalListParams => Vec<Terminal>;
    TerminalCreate = "terminal.create": TerminalCreateParams => Terminal;
    /// Also subscribes the connection to the terminal's `terminal.output`.
    AttachTerminal = "terminal.attach": TerminalAttachParams => TerminalAttach;
    TerminalDetach = "terminal.detach": TerminalDetachParams => Empty;
    TerminalClose = "terminal.close": TerminalCloseParams => Empty;
    TerminalInput = "terminal.input": TerminalInputParams => Empty;
    TerminalResize = "terminal.resize": TerminalResizeParams => Empty;
    /// The names in this PC's SSH settings.
    SshHosts = "ssh.hosts": Empty => Vec<String>;
    SshFolderGet = "ssh.folder": SshFolderParams => SshFolder;
    SshFileGet = "ssh.file": SshPathParams => SshFile;
    /// Starts to copy a file to this PC's Downloads; `ssh.transfer` says how far it is.
    SshSave = "ssh.save": SshPathParams => Empty;
    SshSend = "ssh.send": SshSendParams => SshSent;
    /// The ones under way.
    SshTransfers = "ssh.transfers": Empty => Vec<SshTransfer>;
    SshTransferStop = "ssh.transfer_stop": SshTransferParams => Empty;
    ChangesList = "changes.list": ChangesListParams => Changes;
    ChangesDiff = "changes.diff": ChangesDiffParams => FileDiff;
    ChangesDiscard = "changes.discard": ChangesDiscardParams => Empty;
    /// Starts or stops this connection's `load.changed`. Answers the latest reading; without
    /// one, the first comes as an event.
    LoadWatch = "load.watch": LoadWatchParams => Option<Load>;
    /// The session's programs, those it runs on other devices included.
    ProgramsList = "programs.list": ProgramsListParams => Programs;
    /// Turns `programs.changed` for one chat on or off for this connection.
    ProgramsWatch = "programs.watch": ProgramsWatchParams => Empty;
    /// Ends one and everything it started, and answers once each has ended or would not.
    ProgramStop = "programs.stop": ProgramStopParams => ProgramStopped;
    /// What keeps failing on this device, the most frequent first.
    TripsList = "trips.list": Empty => Vec<Trip>;
    /// Installs what is missing and answers once it is there.
    TripInstall = "trips.install": TripIdParams => TripInstalled;
    /// Takes one off the list until it fails again.
    TripClear = "trips.clear": TripIdParams => Empty;
    /// Starts a session that fixes the cause. Answers the one under way when there is one.
    TripFixStart = "trips.fix": TripIdParams => TripFixing;
    TripFixed = "trips.fixed": TripFixedParams => Empty;
    TripsByItselfGet = "trips.by_itself": Empty => TripsByItself;
    TripsByItselfSet = "trips.set_by_itself": TripsByItself => Empty;
    CoreShutdown = "core.shutdown": Empty => Empty;
    /// Answers, then saves every chat and terminal and exits, leaving the agents and shells
    /// running in the helper for the next core. Requests after it answer `unavailable`. With
    /// `next` it waits for a moment in which nothing is being asked, and is a `conflict` when none
    /// comes.
    CoreHandover = "core.handover": CoreHandoverParams => Empty;
    /// What became of the agents and shells the last core left running. Answers once each was
    /// taken back, or as soon as one was not.
    CoreTakenBack = "core.taken_back": Empty => TakenBack;
    /// What a version another device sent waits for before it puts itself in.
    CoreAtWork = "core.at_work": Empty => AtWork;
    GithubStatusGet = "github.status": Empty => GithubStatus;
    /// Open issues and pull requests.
    GithubCountsGet = "github.counts": GithubProjectParams => GithubCounts;
    GithubMetaGet = "github.meta": GithubProjectParams => GithubMeta;
    /// 30 at a time, newest first.
    GithubList = "github.list": GithubListParams => GithubPage;
    GithubIssueGet = "github.issue": GithubItemParams => GithubIssue;
    GithubPullGet = "github.pull": GithubItemParams => GithubPull;
    /// Only the checks, small enough to ask every few seconds while they run. Never kept, so
    /// `cached` changes nothing.
    GithubPullChecksGet = "github.pull_checks": GithubItemParams => GithubPullChecks;
    GithubPullFiles = "github.pull_files": GithubItemParams => Vec<FileDiff>;
    GithubSummaryGet = "github.summary": GithubSummaryParams => GithubSummary;
    GithubCreateIssue = "github.create_issue": GithubCreateIssueParams => GithubLink;
    /// Claude writes an issue from the owner's words, in the project's folder with tools that
    /// only read; it posts nothing. A run started while the project has one stops that one,
    /// which answers `conflict`, as does a run `github.write_issue_stop` ends.
    GithubWriteIssue = "github.write_issue": GithubWriteIssueParams => WrittenIssue;
    /// Ends the `github.write_issue` sent with `run`, and its `claude`. A run not yet begun is
    /// stopped as it begins.
    GithubWriteIssueStop = "github.write_issue_stop": GithubWriteIssueStopParams => Empty;
    GithubCommentAdd = "github.comment": GithubCommentParams => GithubComment;
    GithubSetState = "github.set_state": GithubSetStateParams => GithubSummary;
    /// Read the item again for what became of it.
    GithubChangeItem = "github.change": GithubChangeParams => Empty;
    /// Lets agents read a text by somebody other than the owner, or no longer.
    OutsideAllow = "github.outside_allow": OutsideAllowParams => Empty;
    /// Has a Claude without any tools judge such a text, with the whole item beside it.
    OutsideAsk = "github.outside_ask": OutsideTextParams => OutsideOpinion;
    /// An issue or a pull request for an agent, without the texts the owner has not allowed.
    GithubRead = "github.read": GithubReadParams => GithubText;
    GithubPrPreview = "github.pr_preview": GithubPrPreviewParams => PrPreview;
    /// Pushes the session's branch first, then links the new pull request to the session.
    GithubCreatePr = "github.create_pr": GithubCreatePrParams => GithubLink;
    /// Only from GitHub's own hosts, at most 10 MB, so the window loads nothing from the web.
    GithubImage = "github.image": GithubImageParams => ImageInput;
    WebImage = "web.image": WebImageParams => ImageInput;
    /// The issues Feresa keeps itself, also those a project had before it got a GitHub remote.
    /// `github.*` answers with them too, for a project that has none.
    LocalIssuesCounts = "local_issues.counts": GithubProjectParams => GithubCounts;
    LocalIssuesMeta = "local_issues.meta": GithubProjectParams => GithubMeta;
    /// All at once, so there is never a `cursor`.
    LocalIssuesList = "local_issues.list": GithubListParams => GithubPage;
    LocalIssueGet = "local_issues.issue": GithubItemParams => GithubIssue;
    LocalIssueSummary = "local_issues.summary": GithubSummaryParams => GithubSummary;
    /// The issue as it is now, which is GitHub's once it was posted there.
    LocalIssueFollow = "local_issues.follow": LocalIssueFollowParams => GithubSummary;
    LocalIssueComment = "local_issues.comment": GithubCommentParams => GithubComment;
    LocalIssueSetState = "local_issues.set_state": GithubSetStateParams => GithubSummary;
    /// The title, the texts and the labels; the rest is only on GitHub.
    LocalIssueChange = "local_issues.change": GithubChangeParams => Empty;
    /// Posts it to the project's GitHub repository, with its comments; Feresa's own is then gone.
    LocalIssuePost = "local_issues.post": LocalIssuePostParams => GithubLink;
    LocalIssuesRead = "local_issues.read": LocalIssuesReadParams => LocalIssueText;
    LocalIssueUpdate = "local_issues.update": LocalIssueUpdateParams => LocalIssueText;
    /// Gives an issue on GitHub another title or priority, with the labels to match.
    GithubChangeIssue = "github.change_issue": GithubChangeIssueParams => GithubChangedIssue;
    /// The project's drafts not yet posted or discarded, oldest first.
    DraftList = "draft.list": GithubProjectParams => Vec<IssueDraft>;
    DraftGet = "draft.get": DraftIdParams => IssueDraft;
    DraftCreate = "draft.create": DraftCreateParams => IssueDraft;
    DraftUpdate = "draft.update": DraftUpdateParams => IssueDraft;
    DraftDiscard = "draft.discard": DraftIdParams => IssueDraft;
    /// Posts the draft as it is now, edits included.
    DraftPost = "draft.post": DraftIdParams => IssueDraft;
    /// Posts what Claude found itself, which nobody has read yet: only into Feresa or a repository
    /// the owner can write to.
    DraftPostFound = "draft.post_found": DraftIdParams => IssueDraft;
    /// Copies the skill out of the quarantine, scans the copy and has it reviewed, for a card in the
    /// chat. The same files again answer with the card they are on already.
    SkillPropose = "skill.propose": SkillProposeParams => SkillProposal;
    SkillGet = "skill.get": SkillIdParams => SkillProposal;
    SkillFileGet = "skill.file": SkillFileParams => SkillFileShown;
    /// Has the files reviewed once more, after a review that gave no verdict.
    SkillReviewAgain = "skill.review": SkillIdParams => SkillProposal;
    /// On the owner's click only. Has the skill lock approve the files, then installs them. A wrong
    /// PIN, or files that are no longer the ones shown, answer `conflict`.
    SkillApprove = "skill.approve": SkillApproveParams => SkillProposal;
    /// Deletes the skill's files, those in the quarantine too.
    SkillReject = "skill.reject": SkillIdParams => SkillProposal;
    SkillLockGet = "skill.lock": Empty => SkillLockState;
    /// Changes how the owner approves skills. The first time, and with `reset`, it waits for the
    /// Windows admin prompt, and one the owner declines answers `conflict`, as a wrong PIN does.
    SkillLockSet = "skill.set_lock": SkillLockSetParams => SkillLockState;
    DeviceList = "device.list": Empty => Devices;
    /// Looks for other devices for two minutes. The first one ever opens the link on the network.
    DevicePairStart = "device.pair_start": Empty => Devices;
    DevicePairStop = "device.pair_stop": Empty => Devices;
    /// Agrees on the digits with a device in the pairing's `found`.
    DevicePairPick = "device.pair_pick": DevicePairPickParams => Empty;
    /// As `device.pair_pick`, for a device the search does not find.
    DevicePairAddress = "device.pair_address": DevicePairAddressParams => Empty;
    /// Pairs once both devices have said `same`; a no on either ends the try.
    DevicePairConfirm = "device.pair_confirm": DevicePairConfirmParams => Empty;
    DeviceRename = "device.rename": DeviceRenameParams => Empty;
    DeviceSetRunsFolder = "device.set_runs_folder": DeviceSetRunsFolderParams => Empty;
    /// Refused while a session moves to or from the device.
    DeviceUnpair = "device.unpair": DeviceUnpairParams => Empty;
    /// Compares what git does not carry of a project with the same project on a paired device.
    DeviceLocalFiles = "device.local_files": DeviceLocalFilesParams => LocalFiles;
    /// Asks `origin`, so it can take a while.
    DeviceDefaultBranch = "device.default_branch": DeviceDefaultBranchParams => DefaultBranches;
    /// Answers once they are on their way; the device's `files` say how it goes. One batch at a
    /// time for each device, and a file there that `replaces` does not name is never replaced.
    DeviceSendFiles = "device.send_files": DeviceSendFilesParams => Empty;
    /// Puts a project the device does not have there: its commits, without its local files. Goes
    /// as a batch of files does.
    DeviceSendProject = "device.send_project": DeviceSendProjectParams => Empty;
    /// Leaves the other device as it was. Answers `conflict` once the files are put in place.
    DeviceStopFiles = "device.stop_files": DeviceStopFilesParams => Empty;
    DeviceFoldersGet = "device.folders": DeviceFoldersParams => DeviceFolders;
    /// Checks whether a device is ready for work, which changes nothing on it.
    DeviceCheckUpRun = "device.check_up": DeviceCheckUpParams => DeviceCheckUp;
    /// How the last check of each device went, without checking anything. The Mac is among them only
    /// when this device's SSH settings name one, and is never `reached`.
    DeviceCheckUps = "device.check_ups": Empty => Vec<DeviceCheckUp>;
    /// Whether the project is on the device, and what sending it there would take.
    DeviceCheckProject = "device.check_project": DeviceCheckProjectParams => ProjectCheck;
    /// Runs a command on a paired device with the files of a folder here as they are now, and
    /// answers once it has ended. Closing the connection stops it.
    DeviceRun = "device.run": DeviceRunParams => DeviceRunEnded;
    /// Turns `device.tasks_changed` on or off for this connection, and answers with what there is.
    DeviceTasksWatch = "device.watch_tasks": DeviceTasksWatchParams => DeviceTasks;
    /// One that has ended answers `conflict`.
    DeviceTaskStop = "device.stop_task": DeviceTaskStopParams => Empty;
    /// Stops nothing.
    SessionMoveCheck = "session.move_check": SessionMoveCheckParams => MoveCheck;
    /// Answers before the move has run; `move.changed` follows it. While the check still has
    /// something the params leave open, answers `bad_request` naming it.
    SessionMove = "session.move": SessionMoveParams => Move;
    /// Only while the move is `waiting`; any later answers `conflict`.
    SessionMoveCancel = "session.move_cancel": SessionMoveCancelParams => Empty;
    /// Makes a moved or arriving session run here, though the other device may have it too.
    SessionTake = "session.take": SessionTakeParams => Session;
    MoveList = "move.list": Empty => Vec<Move>;
    /// A page visited again moves to the top of the history instead of being listed twice.
    /// `about:`, `data:` and `blob:` pages and addresses over 4096 bytes are not kept, here or as
    /// bookmarks, and titles are cut to 300 characters.
    BrowserVisit = "browser.visit": BrowserVisitParams => Empty;
    /// The last 90 days, newest first.
    BrowserHistory = "browser.history": BrowserHistoryParams => Vec<PageVisit>;
    /// Bookmarks first, then the most visited pages; an empty query matches every page. A bookmark
    /// is also found by the title its page was last visited under.
    BrowserSuggest = "browser.suggest": BrowserSuggestParams => Vec<PageSuggestion>;
    /// Bookmarks stay.
    BrowserForget = "browser.forget": BrowserForgetParams => Empty;
    /// Oldest first.
    BrowserBookmarks = "browser.bookmarks": Empty => Vec<Bookmark>;
    BrowserSetBookmark = "browser.set_bookmark": BrowserSetBookmarkParams => Vec<Bookmark>;
    /// The last 90 days, newest first.
    BrowserDownloads = "browser.downloads": Empty => Vec<DownloadRecord>;
    /// Always kept; a `data:` address or one over 4096 bytes is kept as only its scheme.
    BrowserAddDownload = "browser.add_download": DownloadRecord => Empty;
    /// This connection's window has a browser, and takes `browser.asked` from here on. The last one
    /// to say so gets them.
    BrowserServe = "browser.serve": Empty => Empty;
    /// Waits for the window's answer; `unavailable` while no window has a browser.
    BrowserUse = "browser.use": BrowserUseParams => PageAnswer;
    /// An answer nobody waits for any more is dropped.
    BrowserAnswer = "browser.answer": BrowserAnswerParams => Empty;
    /// All pages of the session a phone looks at, again whenever something of them changes.
    BrowserLooked = "browser.looked": BrowserLookedParams => Empty;
    /// How the page that is shown looks now. The window sends the next one after `browser.seen`.
    BrowserPicture = "browser.picture": BrowserPictureParams => Empty;
    /// As `browser.use`, for the iOS simulator; the window answers with `browser.answer` too.
    SimulatorUse = "simulator.use": SimulatorUseParams => PageAnswer;
    /// As `browser.use`, for the screen of another device; the window answers with `browser.answer` too.
    ScreenUse = "screen.use": ScreenUseParams => PageAnswer;
    /// As `browser.use`, for a Windows app in the session's tab; the window answers with
    /// `browser.answer` too.
    AppUse = "app.use": AppUseParams => PageAnswer;
    /// The window closed a program on the Mac that the chat's command had started, which its Claude
    /// is told.
    MacClosedTell = "mac.closed": MacClosed => Empty;
    PhoneStatusGet = "phone.status": Empty => PhoneStatus;
    /// Shows a new code for one phone, in place of any before it.
    PhonePairStart = "phone.pair_start": Empty => PhoneStatus;
    PhonePairStop = "phone.pair_stop": Empty => PhoneStatus;
    /// Drops the phone's connection at once and forgets its keys.
    PhoneRemove = "phone.remove": PhoneRemoveParams => PhoneStatus;
    /// Has files ready for a phone, which fetches them once Feresa is open on it. More of them
    /// join those that still wait.
    PhoneSendFiles = "phone.send_files": PhoneSendFilesParams => PhoneStatus;
    /// Lets go of the files that wait for a phone or are on their way to it.
    PhoneStopFiles = "phone.stop_files": PhoneStopFilesParams => PhoneStatus;
    /// Keeps a copy of the key; `bad_request` says what is wrong with the file, or that its id
    /// must be given.
    PhoneSetPushKey = "phone.set_push_key": PhoneSetPushKeyParams => PhoneStatus;
    /// Sends a notification to every paired phone; fails with what Apple said.
    PhoneTestPush = "phone.test_push": Empty => Empty;
    /// What the paired phones logged; `not_found` when `phone` names none of them.
    PhoneLogRead = "phone.log": PhoneLogParams => PhoneLogPage;
}

pub(crate) trait EventVisitor {
    fn visit<E: EventKind>(&mut self);
}

macro_rules! events {
    ($($(#[$attr:meta])* $event:ident = $name:literal: $data:ty;)*) => {
        $(
            $(#[$attr])*
            #[derive(Debug, Clone, Copy)]
            pub struct $event;

            impl EventKind for $event {
                const NAME: &'static str = $name;
                type Data = $data;
            }
        )*

        /// Every event's `NAME`, in table order.
        pub const EVENT_NAMES: &[&str] = &[$(<$event as EventKind>::NAME),*];

        /// Visits every event in table order, so whatever is built from it cannot miss one.
        pub(crate) fn visit_events(visitor: &mut impl EventVisitor) {
            $(visitor.visit::<$event>();)*
        }
    };
}

events! {
    OnThreadEvent = "thread.event": ThreadEventData;
    OnThreadChanged = "thread.changed": Thread;
    OnSessionChanged = "session.changed": Session;
    OnProjectChanged = "project.changed": Project;
    OnSessionMaking = "session.making": SessionMaking;
    /// The session's threads are gone with it; no event is sent for each of them.
    OnSessionRemoved = "session.removed": SessionRemoved;
    /// The project's sessions and their threads are gone with it; no event is sent for each of them.
    OnProjectRemoved = "project.removed": ProjectRemoved;
    /// Only to the connections attached to the terminal.
    OnTerminalOutput = "terminal.output": TerminalOutput;
    OnTerminalChanged = "terminal.changed": Terminal;
    OnTerminalRemoved = "terminal.removed": TerminalRemoved;
    OnSshTransfer = "ssh.transfer": SshTransfer;
    OnThreadAlert = "thread.alert": ThreadAlert;
    OnDraftChanged = "draft.changed": IssueDraft;
    OnLocalIssueChanged = "local_issues.changed": LocalIssueChanged;
    /// Only to the connection whose `github.write_issue` it belongs to.
    OnIssueSoFar = "github.issue_so_far": IssueSoFar;
    /// To the last connection that sent `browser.serve`.
    OnFileAsked = "files.asked": FileAsked;
    OnSkillChanged = "skill.changed": SkillProposal;
    OnProjectProposalChanged = "project.proposal_changed": ProjectProposal;
    /// What keeps failing is to be read again.
    OnTripsChanged = "trips.changed": Empty;
    OnLandingChanged = "landing.changed": LandingChanged;
    OnAfterMergeChanged = "after_merge.changed": AfterMerge;
    OnWorkThroughChanged = "work_through.changed": WorkThroughChanged;
    OnDevicesChanged = "devices.changed": Devices;
    /// Only to the connection whose `device.run` it belongs to.
    OnDeviceRunOutput = "device.run_output": DeviceRunOutput;
    /// Only to the connections that asked with `device.watch_tasks`.
    OnDeviceTasks = "device.tasks_changed": DeviceTasks;
    OnMoveChanged = "move.changed": Move;
    OnPhoneChanged = "phone.changed": PhoneStatus;
    /// Only to the connections that asked with `load.watch`.
    OnLoad = "load.changed": Load;
    /// Only to the connections that asked with `programs.watch`, without other devices' programs.
    OnPrograms = "programs.changed": ChatPrograms;
    /// Only to the last connection that sent `browser.serve`, which owes a `browser.answer`.
    OnBrowserAsked = "browser.asked": BrowserAsked;
    /// As `browser.asked`, in the order the owner did it on the phone.
    OnOwnerAsked = "browser.owner_asked": OwnerAsked;
    /// Only to the last connection that sent `browser.serve`, as the two below.
    OnPageLook = "browser.look": PageLook;
    OnPageLookOver = "browser.look_over": PageLookOver;
    OnPageSeen = "browser.seen": PageSeen;
    /// As `browser.asked`.
    OnSimulatorAsked = "simulator.asked": SimulatorAsked;
    /// As `browser.asked`.
    OnScreenAsked = "screen.asked": ScreenAsked;
    /// All there are now, to the last connection that sent `browser.serve`.
    OnMacCommands = "mac.commands": MacCommands;
    /// As `browser.asked`.
    OnAppAsked = "app.asked": AppAsked;
    /// As `mac.commands`.
    OnAppPrograms = "app.programs": AppPrograms;
}
