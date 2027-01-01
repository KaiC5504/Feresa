use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{Load, ProjectId, SessionId, ThreadId};

/// The device's public key, in hex.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(transparent)]
pub struct DeviceId(pub String);

/// New for every attempt, so a late reply from a cancelled one is told apart.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(transparent)]
pub struct MoveId(pub String);

/// What a device looks like, for its icon.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    Laptop,
    #[default]
    Desktop,
}

/// A paired device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct Device {
    pub id: DeviceId,
    pub name: String,
    #[serde(default)]
    pub kind: DeviceKind,
    pub online: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen_ms: Option<i64>,
    /// When the Feresa it runs was built, as far as it has said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub built_ms: Option<i64>,
    /// A newer version from this device that is not in there yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<DeviceUpdate>,
    /// The files on their way there, or how the last ones went.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<FilesSent>,
}

/// Files that go from this device to another one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FilesSent {
    pub count: u32,
    /// The name of the project or folder they go into.
    pub to: String,
    /// They are a project of its own, which was not there.
    #[serde(default, skip_serializing_if = "crate::rpc::is_false")]
    #[ts(as = "Option<bool>", optional)]
    pub whole_project: bool,
    pub state: FilesSentState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FilesSentState {
    /// An iPhone fetches them once Feresa is open on it.
    Waiting,
    /// A project's history is put together here, before any of it goes.
    Packing,
    /// In bytes. Until all are there nothing changes on the other device.
    Sending {
        sent: u64,
        total: u64,
    },
    /// All are there and are put in place, which cannot be stopped.
    Placing,
    Done {
        ended_ms: i64,
        /// How many of them are in place.
        placed: u32,
        /// What else the owner should know, in whole sentences.
        notes: Vec<String>,
    },
    /// Why, in a sentence.
    Failed {
        why: String,
    },
    Stopped,
}

/// How a file that only this device's git leaves out compares with the one on another device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum LocalFileState {
    /// It is not there.
    New,
    /// Changed only here since both had the same.
    Newer,
    /// Changed only there since then.
    Older,
    /// Changed on both since then.
    Both,
    /// The two never had the same, as far as is known.
    Different,
    /// A key or sign-in file the owner has not picked.
    NotCompared,
    /// A key or sign-in file, which the Feresa there is too old to take.
    Refused,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct LocalFile {
    /// From the project's folder, with `/`.
    pub path: String,
    pub bytes: u64,
    pub state: LocalFileState,
    /// The hash of the one there, which sending this one replaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub there: Option<String>,
    /// What it is when it holds a secret, such as "a key or certificate". It goes only when the
    /// owner ticks it, each time anew.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub key: Option<String>,
}

/// What a project has here that git does not carry to another device.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct LocalFiles {
    /// Why nothing can be told, in a sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// The other device does not have the project; what sending it there would take.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_project: Option<MissingProject>,
    /// Without those that are the same on both.
    pub files: Vec<LocalFile>,
    /// The folders git ignores as a whole, which are made again there.
    pub folders: Vec<String>,
    /// The files that are never sent, each with why.
    pub left_out: Vec<String>,
    /// The files git does not carry that are there and not here.
    #[serde(default)]
    pub only_there: Vec<String>,
}

/// How a project's default branch on a device compares with `origin`'s, newly fetched.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DefaultBranch {
    /// Its name, once it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub branch: Option<String>,
    /// What the owner calls `origin`.
    pub remote: String,
    pub state: DefaultBranchState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DefaultBranchState {
    Same,
    Behind {
        commits: u32,
        /// Why an update leaves it as it is, to go on after "as".
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        held: Option<String>,
    },
    /// It has commits that `origin` does not, and lacks none.
    Ahead {
        commits: u32,
    },
    /// The project has no `origin`.
    NoRemote,
    Unchecked {
        why: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DefaultBranches {
    pub here: DefaultBranch,
    pub there: DefaultBranch,
}

/// How far a version of this device's is on its way into another one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DeviceUpdate {
    /// When the version was built, which is what tells versions apart.
    pub built_ms: i64,
    pub state: DeviceUpdateState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DeviceUpdateState {
    /// The device is off, and gets it once it is on.
    Off,
    /// In bytes.
    Sending { sent: u64, total: u64 },
    /// It is there, and goes in once that device is idle.
    Waiting { work: AtWork },
    /// Tried again later. Why, in a sentence.
    Failed { why: String },
}

/// What a version that puts itself in waits for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AtWork {
    /// Sessions at work or waiting for the owner's answer.
    #[serde(default)]
    pub agents: u32,
    /// Sessions on their way to or from another device.
    #[serde(default)]
    pub moves: u32,
    /// Commands run for another device, or by one for this device, and those that follow a merge.
    #[serde(default)]
    pub commands: u32,
    /// Batches of files on their way to or from another device, and files to or from an SSH host.
    #[serde(default)]
    pub files: u32,
    /// Screens shown between this device and another.
    #[serde(default)]
    pub screens: u32,
    /// A newer version is being taken in, which a new core would cut off.
    #[serde(default)]
    pub arriving: bool,
}

/// A device on the network that has Pair a device open too.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FoundDevice {
    pub id: DeviceId,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct PairConfirm {
    pub device: FoundDevice,
    /// Six digits, the same on both screens.
    pub digits: String,
    /// The owner said yes on this device; the other one has yet to.
    pub confirmed_here: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct Pairing {
    pub until_ms: i64,
    pub found: Vec<FoundDevice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm: Option<PairConfirm>,
    /// Why the last try paired nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct Devices {
    /// This device, as the others know it; absent while the link is closed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<DeviceId>,
    /// This device's own name.
    pub name: String,
    /// What this device is.
    #[serde(default)]
    pub kind: DeviceKind,
    /// Whether the link is open on the network; it stays closed until the first pairing.
    pub linked: bool,
    /// When the Feresa of this device was built.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub built_ms: Option<i64>,
    /// Where this device can be reached, to type on the other one.
    pub addresses: Vec<String>,
    /// Where commands of other devices run here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs_folder: Option<String>,
    pub devices: Vec<Device>,
    /// Present while Pair a device is open.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pairing: Option<Pairing>,
}

/// Which device a session runs on; anywhere but `Here` it is locked on this one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionPlace {
    #[default]
    Here,
    /// On its way to `device`, and still this device's until it is handed over.
    Moving {
        device: String,
    },
    Moved {
        device_id: DeviceId,
        device: String,
    },
    /// Installed here from `device`, which has not yet said to go.
    Arriving {
        device_id: DeviceId,
        device: String,
    },
}

impl SessionPlace {
    pub fn is_here(&self) -> bool {
        *self == Self::Here
    }
}

/// What to do with whatever else runs in the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum MoveRunning {
    Wait,
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum RunningKind {
    Chat,
    /// A chat with an unanswered question.
    Question,
    BackgroundAgent,
    BackgroundCommand,
    /// A program in a terminal.
    Terminal,
    /// Another session's turn in the same folder.
    OtherSession,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct RunningThing {
    pub kind: RunningKind,
    pub name: String,
    /// Whether it ends by itself.
    pub can_wait: bool,
    pub can_stop: bool,
    /// When it started, where that is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub started_ms: Option<i64>,
}

/// The project is not on the other device and would be sent there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct MissingProject {
    pub bytes: u64,
    /// Where Feresa suggests putting it.
    pub folder: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DeviceCheckProjectParams {
    pub device_id: DeviceId,
    pub project_id: ProjectId,
}

/// Whether a session of the project could start on another device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct ProjectCheck {
    /// Why it cannot at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_project: Option<MissingProject>,
}

/// What stands between a session and its move.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct MoveCheck {
    /// Why it cannot move at all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    pub running: Vec<RunningThing>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_project: Option<MissingProject>,
    /// The other sessions working in the same folder, whose uncommitted changes go along.
    pub shares_folder: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MovePhase {
    /// Until the session is quiet; the only phase that can be cancelled.
    Waiting,
    Closing,
    /// In bytes.
    Sending {
        sent: u64,
        total: u64,
    },
    Starting,
    HandingOver,
    Done,
    Failed {
        why: String,
    },
    Cancelled,
}

/// What a session on its way here is called, before it has a row of its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Arrival {
    pub title: String,
    /// Its project's name.
    pub project: String,
    /// Absent while the project itself is still being sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<ProjectId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Move {
    pub id: MoveId,
    pub session_id: SessionId,
    /// The chat that asked for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_id: Option<ThreadId>,
    /// The other device: where the session goes, or where it comes from when `arriving`.
    pub device_id: DeviceId,
    pub device: String,
    pub phase: MovePhase,
    /// When it came to `phase`.
    pub updated_ms: i64,
    /// Files not sent because of their size or kind.
    pub left_out: Vec<String>,
    /// What else the owner should know of it, in whole sentences.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// Present only on the device the session comes to.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub arriving: Option<Arrival>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DevicePairPickParams {
    pub device_id: DeviceId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DevicePairAddressParams {
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DevicePairConfirmParams {
    /// Whether the owner sees the same digits on both devices.
    pub same: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DeviceRenameParams {
    /// This device when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub device_id: Option<DeviceId>,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DeviceSetRunsFolderParams {
    /// Feresa makes a folder of its own in it.
    pub folder: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DeviceUnpairParams {
    pub device_id: DeviceId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DeviceLocalFilesParams {
    pub device_id: DeviceId,
    pub project_id: ProjectId,
    /// A key or sign-in file the owner has picked, compared from now on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pick: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DeviceDefaultBranchParams {
    pub device_id: DeviceId,
    pub project_id: ProjectId,
    /// Brings it up to date on both first, where nothing of the owner's is in the way.
    pub update: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileToSend {
    /// From the project's folder with `/`, or a full path for a folder there.
    pub path: String,
    /// The hash of the one there it may replace. Any other one stays.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub replaces: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FilesGoTo {
    /// The same project there.
    Project { project_id: ProjectId },
    /// A full path there.
    Folder { path: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DeviceSendFilesParams {
    pub device_id: DeviceId,
    pub to: FilesGoTo,
    pub files: Vec<FileToSend>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DeviceSendProjectParams {
    pub device_id: DeviceId,
    pub project_id: ProjectId,
    /// The full path it gets there, of a folder that is new or empty.
    pub folder: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DeviceStopFilesParams {
    pub device_id: DeviceId,
}

/// What can be checked for whether it is ready for work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CheckedDevice {
    Here,
    Paired {
        device_id: DeviceId,
    },
    /// The Mac that the simulators run on, over SSH.
    Mac,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum CheckUpState {
    Fine,
    Problem,
    /// The check could not run, so nothing is known.
    Unknown,
}

/// What one check of a device found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct CheckLine {
    /// What was checked, such as "Git".
    pub what: String,
    pub state: CheckUpState,
    /// Beside `what` when it is fine, and otherwise a sentence of its own.
    pub says: String,
    /// What to do about it, or why nothing is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todo: Option<String>,
    /// The command that puts it right, which follows `todo`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct CheckUp {
    pub checked_ms: i64,
    pub lines: Vec<CheckLine>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct DeviceCheckUp {
    pub of: CheckedDevice,
    /// False when it is off, and `last` is then from before.
    pub reached: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<CheckUp>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DeviceCheckUpParams {
    pub of: CheckedDevice,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DeviceFoldersParams {
    pub device_id: DeviceId,
    /// The owner's Downloads there when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
}

/// A folder of another device, for picking where files land.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DeviceFolders {
    pub path: String,
    /// The names of the folders in it.
    pub folders: Vec<String>,
    pub places: Vec<DevicePlace>,
    pub drives: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DevicePlace {
    pub kind: DevicePlaceKind,
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum DevicePlaceKind {
    Home,
    Desktop,
    Documents,
    Downloads,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DeviceRunParams {
    /// The name the owner gave it.
    pub device: String,
    /// A full path in a git repository here.
    pub folder: String,
    /// A line for Bash.
    pub command: String,
    /// The folder for temporary files it was given, which tells its session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub temp: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DeviceRunEnded {
    pub code: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DeviceRunOutput {
    pub err: bool,
    /// In base64: a chunk can end inside a character.
    pub data: String,
}

/// A command that another device runs for a session here.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(transparent)]
pub struct DeviceTaskId(pub String);

/// What runs between this device and the others, or ended in the last minute.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct DeviceTasks {
    pub devices: Vec<BusyDevice>,
    /// The devices whose commands run here, by the owner's names for them.
    pub helping: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct BusyDevice {
    pub id: DeviceId,
    pub name: String,
    pub kind: DeviceKind,
    /// Only while it runs something and answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub load: Option<Load>,
    /// Oldest first.
    pub tasks: Vec<DeviceTask>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct DeviceTask {
    pub id: DeviceTaskId,
    /// `None` when it was not a session's Claude that ran it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    pub command: String,
    pub state: DeviceTaskState,
    /// Nothing was heard of it for some seconds.
    pub silent: bool,
    pub started_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<i64>,
    /// Only what was counted: bytes sent, or what the command itself printed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<TaskProgress>,
    /// The last lines it printed.
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DeviceTaskState {
    Sending,
    /// For another command on the same project there.
    Waiting,
    Running,
    Done,
    Failed {
        why: String,
    },
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct TaskProgress {
    pub done: u64,
    pub total: u64,
    pub unit: ProgressUnit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ProgressUnit {
    Bytes,
    Tests,
    Steps,
    Percent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DeviceTasksWatchParams {
    pub on: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DeviceTaskStopParams {
    pub task_id: DeviceTaskId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SessionMoveCheckParams {
    pub session_id: SessionId,
    pub device_id: DeviceId,
    /// The chat that asks, whose own turn is not listed as running.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_id: Option<ThreadId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct SessionMoveParams {
    pub session_id: SessionId,
    pub device_id: DeviceId,
    /// The chat that asks; the move starts when its turn ends.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    /// Needed when the check lists something running.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running: Option<MoveRunning>,
    /// Where to put the project there; needed when the check says it is missing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_folder: Option<String>,
    /// What Claude goes on with once there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continue_with: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SessionMoveCancelParams {
    pub session_id: SessionId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SessionTakeParams {
    pub session_id: SessionId,
}
