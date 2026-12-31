//! Sending files that git does not carry to another of the owner's devices: a project's local
//! files into the same project there, any files into a folder there, or a project it does not have.
//!
//! One stream carries one batch. What the two say on it, in order: `Opening::Files`,
//! `Answer::SendThem`, each file's bytes with its hash behind them, `Reply::Received`, `Place`,
//! and `Answer::Placed`. A project of its own is one file, a git bundle. Hanging up before `Place` leaves the other device as it was.

mod branch;
mod folders;
mod local;
mod project;
mod send;
mod take;

use std::collections::{BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::SystemTime;

use feresa_protocol::{Device, DeviceId, Project, ProjectId, RpcError};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

pub(crate) use branch::{compare as compare_branch, here as branch_here};
pub(crate) use folders::{ask as folders, of_this_device as folders_here};
pub(crate) use local::{answer, compare};
pub(crate) use project::send as send_project;
pub(crate) use send::{look_at, modified_ms, notes, send, stop};
pub(crate) use take::{
    Landing, Staging, is_name, landing, landing_in, place_all, refused, remove_unfinished, take,
};

use super::Unreachable;
use crate::moves::Hashes;
use crate::moves::wire::{ProjectMarks, hash_of};
use crate::router::{conflict, not_found};
use crate::store::{prefs, projects};
use crate::{Core, lock};

/// The most files of one batch, and of one project's list.
const MOST: usize = 2_000;

/// Why a device gave no answer. One that does not know the question drops the stream.
pub(crate) fn no_answer(name: &str, err: &Unreachable) -> String {
    if err.0.kind() == io::ErrorKind::UnexpectedEof {
        format!("Update Feresa on {name} first.")
    } else {
        format!("{name} did not answer.")
    }
}

/// Asks what a project of the asking device has there of some files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Compare {
    /// What the owner of the asking device calls the other one.
    pub called: String,
    pub project: ProjectMarks,
    pub files: Hashes,
    /// The device that asks knows `Answer::NotThere`. Any other is told in words.
    #[serde(default)]
    pub knows_not_there: bool,
    /// The keys and sign-in files among them, each picked by the owner. A device that says so
    /// knows `Answer::ComparedAll`.
    #[serde(default)]
    pub picked: Option<BTreeSet<String>>,
}

/// Announces a batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Batch {
    pub called: String,
    pub to: Goal,
    pub files: Vec<Coming>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Goal {
    Project(ProjectMarks),
    Folder(String),
    NewProject(Box<NewProject>),
}

/// A project that goes there whole.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewProject {
    pub marks: ProjectMarks,
    /// The one it gets there, which is new or empty.
    pub folder: String,
    /// `origin`'s address without a login.
    pub origin: Option<String>,
    /// The default branch of `origin`, when it is known here.
    pub origin_head: Option<String>,
    /// The branch the folder is on here, checked out there when no default one is known.
    pub branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Coming {
    /// Below where the batch goes, with `/`.
    pub path: String,
    pub bytes: u64,
    pub modified_ms: Option<u64>,
    /// The hash of the one there it may replace.
    pub replaces: Option<String>,
    /// It is a key or sign-in file, and the owner ticked it on the device that sends it.
    #[serde(default)]
    pub picked: bool,
}

/// Follows the bytes of a file.
#[derive(Debug, Serialize, Deserialize)]
struct Sum {
    /// In hex.
    sha256: String,
}

/// Says that the files that have arrived are to be put in place.
#[derive(Debug, Serialize, Deserialize)]
struct Place {}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Placed {
    /// By their paths in the batch.
    pub placed: Vec<String>,
    /// Those of them whose older one went to the Recycle Bin.
    pub replaced: Vec<String>,
    /// Those whose name was taken, with the one they got.
    pub renamed: Vec<(String, String)>,
    /// Those that were not put in place, each with why.
    pub stayed: Vec<String>,
}

#[derive(Default)]
pub(crate) struct Files {
    /// The batches that leave this device, one for each other device.
    leaving: Mutex<HashMap<DeviceId, send::Leaving>>,
    /// Batches on their way in either direction.
    under_way: AtomicU32,
    /// The hashes of files by their size and time, so a large one is read once.
    hashes: Mutex<HashMap<PathBuf, (u64, SystemTime, String)>>,
}

/// Counts as one under way until it is dropped.
pub(super) struct UnderWay<'a>(&'a AtomicU32);

impl UnderWay<'_> {
    pub(super) fn count(all: &AtomicU32) -> UnderWay<'_> {
        all.fetch_add(1, Ordering::SeqCst);
        UnderWay(all)
    }
}

impl Drop for UnderWay<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Files {
    pub(crate) fn under_way(&self) -> u32 {
        self.under_way.load(Ordering::SeqCst)
    }

    fn count(&self) -> UnderWay<'_> {
        UnderWay::count(&self.under_way)
    }

    /// Blocks.
    fn hash(&self, file: &Path) -> io::Result<String> {
        let about = file.metadata()?;
        let (bytes, modified) = (about.len(), about.modified()?);
        if let Some((of, at, hash)) = lock(&self.hashes).get(file)
            && (*of, *at) == (bytes, modified)
        {
            return Ok(hash.clone());
        }
        let (_, hash) = hash_of(file)?;
        let known = (bytes, modified, hash.clone());
        lock(&self.hashes).insert(file.to_owned(), known);
        Ok(hash)
    }
}

/// The device with `id`, which has to be on.
fn reachable(core: &Core, id: &DeviceId) -> Result<Device, RpcError> {
    let device = core.devices.paired(id)?;
    if !device.online {
        return Err(conflict(format!("{} is off.", device.name)));
    }
    Ok(device)
}

async fn project_with(core: &Core, id: ProjectId) -> Result<Project, RpcError> {
    let project = core.db(move |db| projects::get(db, &id)).await?;
    project.ok_or_else(|| not_found("That project is not in Feresa any more."))
}

const SAME: &str = "files.same.";

/// Notes files that are now the same on both, or logs why it cannot.
async fn keep_same(core: &Core, device: DeviceId, project: ProjectId, same: Hashes) {
    let kept = core
        .store
        .call(move |db| are_same(db, &device, &project, same));
    if let Err(err) = kept.await {
        tracing::error!("cannot note which files are the same: {err:#}");
    }
}

/// The answer is the hashes of the project's files as both last had them before.
fn are_same(
    db: &Connection,
    device: &DeviceId,
    project: &ProjectId,
    files: Hashes,
) -> anyhow::Result<Hashes> {
    let key = format!("{SAME}{}.{}", device.0, project.0);
    let before: Hashes = prefs::get(db, &key)?.unwrap_or_default();
    let mut now = before.clone();
    now.extend(files);
    if now != before {
        prefs::set(db, &key, &now)?;
    }
    Ok(before)
}

const KEYS: &str = "files.keys.";

/// The keys and sign-in files of the project that the owner has picked for the device, with `new`
/// from now on.
fn picked_keys(
    db: &Connection,
    device: &DeviceId,
    project: &ProjectId,
    new: Option<String>,
) -> anyhow::Result<BTreeSet<String>> {
    let key = format!("{KEYS}{}.{}", device.0, project.0);
    let mut picked: BTreeSet<String> = prefs::get(db, &key)?.unwrap_or_default();
    if let Some(new) = new
        && picked.insert(new)
    {
        prefs::set(db, &key, &picked)?;
    }
    Ok(picked)
}

pub(super) fn forget(db: &Connection, device: &DeviceId) -> anyhow::Result<()> {
    prefs::remove_all(db, &format!("{SAME}{}.", device.0))?;
    prefs::remove_all(db, &format!("{KEYS}{}.", device.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_device_that_compares_is_told_in_words() {
        let marks = r#"{"name":"app","path":"C:\\app","github":null,"roots":[]}"#;
        let asked = format!(r#"{{"called":"Laptop","project":{marks},"files":{{}}}}"#);
        let asked: Compare = serde_json::from_str(&asked).unwrap();
        assert!(!asked.knows_not_there);
        assert_eq!(asked.picked, None);
    }

    #[test]
    fn a_device_that_drops_the_question_needs_an_update() {
        let said = |kind: io::ErrorKind| no_answer("Laptop", &Unreachable(kind.into()));
        let dropped = said(io::ErrorKind::UnexpectedEof);
        assert_eq!(dropped, "Update Feresa on Laptop first.");
        let off = said(io::ErrorKind::TimedOut);
        assert_eq!(off, "Laptop did not answer.");
    }
}
