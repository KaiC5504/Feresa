//! What a session's Claude has running, as the core tracks it.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{ItemId, ThreadId};

/// Stands for one program for good, though Windows gives its process id out again.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(transparent)]
pub struct ProgramId(pub String);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ProgramsListParams {
    /// Any chat of the session.
    pub thread_id: ThreadId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ProgramsWatchParams {
    /// The chat in front; without one the events stop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_id: Option<ThreadId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ProgramStopParams {
    /// Any chat of the session whose program it is.
    pub thread_id: ThreadId,
    /// One the list names, or a process id.
    pub program: ProgramId,
}

/// Oldest first; those that ended are the last few.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct Programs {
    pub programs: Vec<Program>,
    /// What Feresa cannot tell, each in a sentence. With one, a missing program may still run.
    pub unsure: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ChatPrograms {
    pub thread_id: ThreadId,
    #[serde(flatten)]
    pub now: Programs,
}

/// One command, or what one left running, with everything inside it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Program {
    pub id: ProgramId,
    /// Absent for one of another device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pid: Option<u32>,
    /// The device it runs on, when that is another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub device: Option<String>,
    pub kind: ProgramKind,
    /// What Claude called the command, or its command line.
    pub name: String,
    /// The command line, when it is not the name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub command: Option<String>,
    /// What Claude said the command it is or comes from is for; absent when it said nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    /// For `background`, the command that started it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub from: Option<String>,
    /// The tool call that started it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub item_id: Option<ItemId>,
    pub started_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ended: Option<ProgramEnd>,
    /// In percent of the whole PC, with all inside it; absent until it was measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cpu: Option<f32>,
    /// In bytes, with all inside it.
    pub ram: u64,
    /// Every program that runs in it, itself included, those using most first.
    pub inside: Vec<ProgramInside>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ProgramKind {
    Command,
    /// Still runs after the command that started it has ended.
    Background,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ProgramInside {
    pub id: ProgramId,
    pub pid: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cpu: Option<f32>,
    pub ram: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ProgramEnd {
    pub at_ms: i64,
    /// Absent when Feresa could not read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub code: Option<i32>,
}

/// How a stop went, from looking again at what runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ProgramStopped {
    pub name: String,
    /// How many Feresa saw end; none when it had ended before.
    pub ended: u32,
    /// Those that still run, or of which Feresa cannot tell. Only without any did all of it end.
    pub left: Vec<ProgramLeft>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ProgramLeft {
    pub name: String,
    pub pid: Option<u32>,
    pub why: String,
}
