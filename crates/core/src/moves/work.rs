//! Carrying a session's work in progress in a git bundle. Two commits kept away from the owner's
//! branches hold it: what is staged, and on top of that every file git does not ignore, byte for
//! byte.

mod arriving;
mod folders;
mod index;
mod landing;
mod lineage;
mod mark;
mod packing;
mod project;
mod refs;
mod refusals;
mod settings;
mod swap;
mod undo_place;
mod undo_worktree;
mod undoing;
mod upstream;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use anyhow::Context;
use serde::{Deserialize, Serialize};

pub use self::index::clear_locks;
pub use self::landing::{Landed, Landing, LandingPlace, WorkUndo, install, install_recording};
pub use self::packing::{pack, saved_as, tips};
pub use self::project::set_up_project;
pub use self::refusals::refuse_reason;
pub use self::undoing::{Undone, undo};
use crate::git::{self, Extra};
use crate::worktrees;

/// Hashing, bundling or writing out a large project takes minutes.
const LONG: Duration = Duration::from_secs(20 * 60);
pub(super) const MOVE_REFS: &str = "refs/feresa/move/";
const HEADS: &str = "refs/heads/";

/// Over the owner's settings that would leave a file out or start a watcher that holds the
/// folder.
const SETTLED: &[&str] = &[
    "-c",
    "core.longpaths=true",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.sparseCheckout=false",
    "-c",
    "core.splitIndex=false",
    "-c",
    "add.ignoreErrors=false",
];

/// A session's work as commits of its repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Work {
    pub branch: String,
    /// The branch's id, the same on every device it has landed on.
    pub line: String,
    /// The branch's own newest commit.
    pub head: String,
    /// On top of `head`: what is staged.
    pub staged: String,
    /// On top of `staged`: every file as it is on the disk, ignored ones aside.
    pub work: String,
    /// `origin`'s default branch, such as `origin/main`.
    pub base: Option<String>,
}

const FETCH: &[&str] = &[
    "fetch",
    "-q",
    "--no-write-fetch-head",
    "--no-auto-maintenance",
    "--no-recurse-submodules",
];

fn on_disk(folder: &Path, path: &str) -> bool {
    folder.join(path).symlink_metadata().is_ok()
}

/// A file name with `*` in it is a name, not a pattern.
const LITERALLY: &str = "--literal-pathspecs";
const REFRESH: &[&str] = &["update-index", "-q", "--refresh"];

type Env<'a> = &'a [(&'a str, &'a OsStr)];

struct Entry {
    tag: char,
    mode: String,
    id: String,
    stage: String,
    path: String,
}

/// What `ls-files -v -s -z` prints: `<tag> <mode> <id> <stage>\t<path>`.
fn entries(listed: &[u8]) -> Vec<Entry> {
    paths(listed)
        .into_iter()
        .filter_map(|entry| {
            let (about, path) = entry.split_once('\t')?;
            let mut about = about.split(' ');
            Some(Entry {
                tag: about.next()?.chars().next()?,
                mode: about.next()?.to_owned(),
                id: about.next()?.to_owned(),
                stage: about.next()?.to_owned(),
                path: path.to_owned(),
            })
        })
        .collect()
}

fn refreshed(folder: &Path, said: &Output) -> anyhow::Result<()> {
    // Exits 1 when some file has changed.
    if said.status.code() == Some(1) {
        return Ok(());
    }
    git::succeeded(folder, REFRESH, said.status, &said.stderr)
}

async fn output(
    folder: &Path,
    args: &[&str],
    stdin: &[u8],
    env: Env<'_>,
) -> anyhow::Result<Output> {
    let extra = Extra {
        limit: LONG,
        stdin,
        env,
    };
    git::output_with(folder, &[SETTLED, args].concat(), &extra).await
}

async fn run(folder: &Path, args: &[&str], stdin: &[u8], env: Env<'_>) -> anyhow::Result<Vec<u8>> {
    let said = output(folder, args, stdin, env).await?;
    git::succeeded(folder, args, said.status, &said.stderr)?;
    Ok(said.stdout)
}

async fn settled(folder: &Path, args: &[&str]) -> anyhow::Result<Vec<u8>> {
    run(folder, args, &[], &[]).await
}

async fn common_dir(folder: &Path) -> anyhow::Result<PathBuf> {
    let args = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    Ok(line(folder, &args).await?.into())
}

async fn tree_of(repo: &Path, commit: &str) -> anyhow::Result<String> {
    worktrees::rev(repo, &format!("{commit}^{{tree}}")).await
}

async fn files_of(repo: &Path, tree: &str) -> anyhow::Result<Vec<String>> {
    let args = ["ls-tree", "-r", "--name-only", "-z", tree];
    Ok(paths(&settled(repo, &args).await?))
}

/// The files that differ between two trees, each with git's letter for how.
async fn differences(repo: &Path, from: &str, to: &str) -> anyhow::Result<Vec<(char, String)>> {
    let args = [
        "diff-tree",
        "-r",
        "-z",
        "--no-renames",
        "--name-status",
        from,
        to,
    ];
    let said = paths(&settled(repo, &args).await?);
    Ok(said
        .as_chunks()
        .0
        .iter()
        .map(|[kind, path]| (kind.chars().next().unwrap_or('M'), path.clone()))
        .collect())
}

async fn line(folder: &Path, args: &[&str]) -> anyhow::Result<String> {
    Ok(trimmed(&git::run(folder, args).await?))
}

fn trimmed(said: &[u8]) -> String {
    String::from_utf8_lossy(said).trim().to_owned()
}

fn text(path: &Path) -> anyhow::Result<&str> {
    path.to_str()
        .with_context(|| format!("{} is not valid text", path.display()))
}

fn paths(listed: &[u8]) -> Vec<String> {
    listed
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect()
}

fn nul_list(files: &[String]) -> Vec<u8> {
    let mut list = Vec::new();
    for file in files {
        list.extend_from_slice(file.as_bytes());
        list.push(0);
    }
    list
}

fn is_object_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}
