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
mod snapshot;
mod swap;
mod undo_place;
mod undo_worktree;
mod undoing;
mod upstream;

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use anyhow::Context;
use serde::{Deserialize, Serialize};

pub use self::index::clear_locks;
pub use self::landing::{Landed, Landing, LandingPlace, WorkUndo, install, install_recording};
pub use self::packing::{pack, pack_whole, saved_as, tips};
pub use self::project::{set_up_project, take_back_project};
pub use self::refusals::{refuse_reason, refuse_whole};
pub use self::snapshot::{Snapshot, snapshot, unpack};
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

/// Git's own folder for what is checked out in `folder`: `.git` itself, or in a worktree what
/// that file names.
fn git_dir_of(folder: &Path) -> anyhow::Result<PathBuf> {
    let dot_git = folder.join(".git");
    let git_dir = match dot_git.is_dir() {
        true => dot_git,
        false => {
            let link = std::fs::read_to_string(&dot_git)
                .with_context(|| format!("reading {}", dot_git.display()))?;
            let to = link.strip_prefix("gitdir: ");
            let to = to.with_context(|| format!("{} names no folder", dot_git.display()))?;
            folder.join(to.trim_end_matches(['\r', '\n']))
        }
    };
    anyhow::ensure!(
        git_dir.join("HEAD").try_exists()?,
        "{} is not a git repository",
        folder.display()
    );
    Ok(std::path::absolute(git_dir)?)
}

/// The git folder that all worktrees of a repository share, from that of any of them.
fn shared_by(git_dir: &Path) -> anyhow::Result<PathBuf> {
    let link = git_dir.join("commondir");
    match std::fs::read_to_string(&link) {
        Ok(to) => {
            let to = git_dir.join(to.trim_end_matches(['\r', '\n']));
            Ok(std::path::absolute(to)?)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(git_dir.to_path_buf()),
        Err(err) => Err(err).with_context(|| format!("reading {}", link.display())),
    }
}

fn common_dir(folder: &Path) -> anyhow::Result<PathBuf> {
    shared_by(&git_dir_of(folder)?)
}

/// What git has under each of these names, all asked at once: its kind and its content. `None`
/// for one that is not there.
async fn objects(repo: &Path, names: &[&str]) -> anyhow::Result<Vec<Option<(String, Vec<u8>)>>> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let asked: String = names.iter().map(|name| format!("{name}\n")).collect();
    let said = run(repo, &["cat-file", "--batch"], asked.as_bytes(), &[]).await?;
    let mut rest = said.as_slice();
    let mut found = Vec::new();
    for name in names {
        let end = rest.iter().position(|byte| *byte == b'\n');
        let end = end.with_context(|| format!("git said nothing of {name}"))?;
        let about = String::from_utf8_lossy(&rest[..end]).into_owned();
        rest = &rest[end + 1..];
        // `<name> missing`, or `<id> <kind> <size>` and the content on the lines after it.
        let about: Vec<_> = about.rsplitn(3, ' ').collect();
        let [size, kind, _] = about[..] else {
            found.push(None);
            continue;
        };
        let size: usize = size
            .parse()
            .with_context(|| format!("git cannot read {name}"))?;
        anyhow::ensure!(rest.len() > size, "git gave only a part of {name}");
        found.push(Some((kind.to_owned(), rest[..size].to_vec())));
        rest = &rest[size + 1..];
    }
    Ok(found)
}

struct Commit(Vec<u8>);

impl Commit {
    fn header(&self, key: &str) -> anyhow::Result<String> {
        let mut lines = self.0.split(|byte| *byte == b'\n');
        let mut headers = lines.by_ref().take_while(|line| !line.is_empty());
        let value = headers.find_map(|line| line.strip_prefix(key.as_bytes())?.strip_prefix(b" "));
        let value = value.with_context(|| format!("a commit has no {key}"))?;
        Ok(trimmed(value))
    }

    fn tree(&self) -> anyhow::Result<String> {
        self.header("tree")
    }

    /// The first one.
    fn parent(&self) -> anyhow::Result<String> {
        self.header("parent")
    }
}

/// The commits with these ids; `None` for one the repository does not have.
async fn commits<const N: usize>(
    repo: &Path,
    ids: [&str; N],
) -> anyhow::Result<[Option<Commit>; N]> {
    let mut found = objects(repo, &ids).await?.into_iter();
    Ok(ids.map(|_| {
        let (kind, content) = found.next().flatten()?;
        (kind == "commit").then_some(Commit(content))
    }))
}

/// A commit asked for by an id that something of the move's names, so it has to be there.
fn there(commit: Option<Commit>) -> anyhow::Result<Commit> {
    commit.context("the repository lacks a commit of the session's work")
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
