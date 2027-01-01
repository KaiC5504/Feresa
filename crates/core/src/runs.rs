//! Running one heavy command of a session on another of the owner's devices while the session
//! stays here: the files as they are now go there, and its output and exit code come back.
//!
//! One stream carries one run. What the two say on it, in order: `Opening::Run`, `Said::Ready`,
//! `Load` with a bundle and then the ignored files behind it, and `Said` until one ends the run.
//! After `Said::Started` the asking side may say `Wanted` at any time. Hanging up on either side
//! stops the command.

pub mod cli;
mod extra;
mod heavy;
mod here;
mod printed;
mod room;
mod shell;
mod tasks;
mod there;

use std::collections::{HashMap, HashSet};
use std::io::{self, ErrorKind};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use feresa_link::{Stream, frame};
use feresa_protocol::ProjectId;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::time::{Instant, timeout};

pub(crate) use extra::{elsewhere, learn};
pub(crate) use here::serve;
pub(crate) use printed::Printed;
pub(crate) use room::{keep_small, set_folder, spare, usual_folder};
pub(crate) use shell::Shell;
pub(crate) use tasks::{By, show as show_tasks};
pub(crate) use there::run;

use crate::lock;
use crate::moves::wire::STANDSTILL;

const GB: u64 = 1 << 30;

/// How much of this device's disk the commands of other devices may take, and how long.
#[derive(Debug, Clone)]
pub struct RunLimits {
    /// No command starts with less than this free.
    pub free_to_start: u64,
    /// One that runs is stopped, and its files deleted, once less than this is free.
    pub free_always: u64,
    /// What may stay on the disk between commands, of all projects together.
    pub kept: u64,
    /// How long a project's files stay without another command.
    pub kept_for: Duration,
    pub look_every: Duration,
    /// How long a command that has ended still shows.
    pub shown_for: Duration,
    /// How long a heavy command that is about to start here waits for a device to be found.
    pub find_within: Duration,
    /// How long a device named to one Claude is kept for that command.
    pub named_for: Duration,
    /// How long a device without room is not asked again.
    pub no_room_for: Duration,
}

impl Default for RunLimits {
    fn default() -> Self {
        RunLimits {
            free_to_start: 12 * GB,
            free_always: 5 * GB,
            kept: 30 * GB,
            kept_for: Duration::from_secs(24 * 60 * 60),
            look_every: Duration::from_secs(60),
            shown_for: Duration::from_secs(60),
            // A chat's other calls wait meanwhile, and Claude Code goes on without an answer
            // after 30 s.
            find_within: Duration::from_secs(4),
            named_for: Duration::from_secs(30),
            no_room_for: Duration::from_secs(10),
        }
    }
}

#[derive(Default)]
pub(crate) struct Runs {
    /// One lock for each folder of a project here, held while a command uses it.
    folders: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Held while a command picks its folder, so that two never pick the same new one.
    choosing: Mutex<()>,
    /// Read for as long as another device's command is at work here, and written while the folder
    /// of all projects changes.
    using: tokio::sync::RwLock<()>,
    /// Until when a device is not named to a Claude for a project's command.
    kept: Mutex<HashMap<extra::With, Instant>>,
    /// The whole test runs that were over soon the last time, by project and words.
    short: Mutex<HashSet<(ProjectId, String)>>,
    pub(crate) tasks: Arc<tasks::Tasks>,
}

impl Runs {
    fn folder(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        lock(&self.folders)
            .entry(key.to_owned())
            .or_default()
            .clone()
    }
}

/// Asks for a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    /// Tells the project's repository apart from others of the same device.
    pub project: String,
    /// Tells its worktrees apart. An older Feresa says none.
    #[serde(default)]
    pub worktree: String,
}

/// What is to run. The bytes of the bundle follow it.
#[derive(Debug, Serialize, Deserialize)]
struct Load {
    command: String,
    /// Where in the project to run it, with `/`.
    folder: String,
    commit: String,
    reference: String,
    bundle: u64,
    files: Vec<SmallFile>,
}

/// One that git ignores, such as `.env`.
#[derive(Debug, Serialize, Deserialize)]
struct SmallFile {
    path: String,
    #[serde(with = "as_base64")]
    content: Vec<u8>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Said {
    /// Nothing new, but still at it.
    Working,
    /// As `Working`, with how busy the device is.
    Busy(Box<feresa_protocol::Load>),
    /// Another command uses the project's files there.
    Waiting,
    /// The command runs, and what is `Wanted` is heard.
    Started,
    Listed {
        ask: u32,
        now: feresa_protocol::Programs,
    },
    /// `None` when the command has no such program. After one for the whole command nothing more
    /// is said.
    Stopped {
        ask: u32,
        went: Option<feresa_protocol::ProgramStopped>,
    },
    /// Send the files; `have` is the commit that is there from the last time.
    Ready {
        have: Option<String>,
    },
    Output {
        err: bool,
        #[serde(with = "as_base64")]
        data: Vec<u8>,
    },
    Ended {
        code: i32,
    },
    /// Why it did not run or was stopped, in a sentence.
    Failed(String),
}

/// About the programs of a command that runs. Each answer carries its `ask`.
#[derive(Debug, Serialize, Deserialize)]
struct Wanted {
    ask: u32,
    what: What,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum What {
    List,
    /// All of the command ends.
    StopAll,
    /// The one the list gave this id, and what it started.
    Stop(String),
}

mod as_base64 {
    use serde::{Deserializer, Serializer, de::Error};

    use super::*;

    pub fn serialize<S: Serializer>(bytes: &[u8], to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(from)?;
        STANDARD.decode(text).map_err(D::Error::custom)
    }
}

async fn say<T: Serialize>(stream: &mut Stream, said: &T) -> io::Result<()> {
    timeout(STANDSTILL, frame::write(&mut stream.send, said)).await?
}

/// Copies exactly `bytes`, telling `moved` how many are through, and fails once nothing has moved
/// for a while.
async fn copy(
    from: &mut (impl tokio::io::AsyncRead + Unpin),
    to: &mut (impl tokio::io::AsyncWrite + Unpin),
    bytes: u64,
    moved: impl Fn(u64),
) -> io::Result<()> {
    use tokio::io::AsyncReadExt;

    let mut left = bytes;
    let mut chunk = vec![0; 256 << 10];
    while left > 0 {
        let want = left.min(chunk.len() as u64) as usize;
        let read = timeout(STANDSTILL, from.read(&mut chunk[..want])).await??;
        if read == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        timeout(STANDSTILL, to.write_all(&chunk[..read])).await??;
        left -= read as u64;
        moved(bytes - left);
    }
    timeout(STANDSTILL, to.flush()).await?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_from_an_older_feresa_is_read() {
        let run: Run = serde_json::from_str(r#"{"project":"a"}"#).unwrap();
        assert_eq!((run.project.as_str(), run.worktree.as_str()), ("a", ""));
    }
}
