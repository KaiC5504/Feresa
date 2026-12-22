//! Reading a folder into two trees without touching it, and bundling them.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Output;

use anyhow::Context;
use feresa_protocol::SessionId;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::lineage;
use super::refs::{has_commit, on_branch};
use super::refusals::{is_partial, is_shallow, refuse_reason};
use super::upstream::{Upstream, upstream_of};
use super::{
    LITERALLY, LONG, MOVE_REFS, REFRESH, Work, entries, files_of, is_object_id, line, nul_list,
    on_disk, output, paths, refreshed, run, settled, text, tree_of, trimmed,
};
use crate::git;
use crate::worktrees;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Trees {
    pub(super) staged: String,
    pub(super) work: String,
}

/// What two trees cannot say about a folder, kept in the message of the `work` commit.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Notes {
    /// Makes each packing its own commit, so a second one within a second is never an empty
    /// bundle.
    pub(super) id: String,
    /// Files that differ from what is staged by the packing side's own line-end rules.
    pub(super) changed: Vec<String>,
    pub(super) intent_to_add: Vec<String>,
    pub(super) assume_unchanged: Vec<String>,
    pub(super) skip_worktree: Vec<String>,
    pub(super) upstream: Option<Upstream>,
    /// What the owner calls the branch, where it may have had to land under another name.
    pub(super) name: String,
}

/// The commits a repository has, so a bundle for it can leave them out. None for a shallow or
/// partial clone, which lacks things behind the commits it has.
pub async fn tips(repo: &Path) -> anyhow::Result<Vec<String>> {
    git::with_limit(LONG, tips_of(repo)).await
}

async fn tips_of(repo: &Path) -> anyhow::Result<Vec<String>> {
    if is_shallow(repo).await? || is_partial(repo).await? {
        return Ok(Vec::new());
    }
    let format = "--format=%(objecttype) %(objectname)%0a%(*objecttype) %(*objectname)";
    let listed = git::run(repo, &["for-each-ref", format]).await?;
    let mut tips: Vec<_> = String::from_utf8_lossy(&listed)
        .lines()
        .filter_map(|line| line.strip_prefix("commit "))
        .map(str::to_owned)
        .collect();
    tips.sort_unstable();
    tips.dedup();
    Ok(tips)
}

/// Bundles the folder's work into `out`, without what the commits in `known` bring along. With
/// `whole`, all branches, tags and what is known of `origin` go too. The owner's branch, index
/// and files are only read.
pub async fn pack(
    folder: &Path,
    session: &SessionId,
    known: &[String],
    whole: bool,
    out: &Path,
) -> anyhow::Result<Work> {
    git::with_limit(LONG, pack_up(folder, session, known, whole, out)).await
}

async fn pack_up(
    folder: &Path,
    session: &SessionId,
    known: &[String],
    whole: bool,
    out: &Path,
) -> anyhow::Result<Work> {
    if let Some(reason) = refuse_reason(folder).await? {
        anyhow::bail!(reason);
    }
    let branch = on_branch(folder)
        .await?
        .context("the folder is not on a branch")?;
    let head = worktrees::rev(folder, "HEAD").await?;
    let bench = Bench::new(folder).await?;
    let (trees, mut notes) = bench.trees_and_notes().await?;
    notes.upstream = upstream_of(folder, &branch).await?;
    let lineage = lineage::of(folder, &branch).await?;
    notes.name = lineage.name;
    let staged = commit(folder, &trees.staged, &[&head], "What was staged").await?;
    let message = format!(
        "Every file as it was on the disk\n\n{}",
        serde_json::to_string(&notes)?
    );
    // The remote branch can have commits the session's does not, and as a parent it brings them.
    let mut parents = vec![staged.as_str()];
    parents.extend(notes.upstream.iter().filter_map(|it| it.tip.as_deref()));
    let work = commit(folder, &trees.work, &parents, &message).await?;
    let reference = format!("{MOVE_REFS}{}", session.0);
    git::run(folder, &["update-ref", &reference, &work]).await?;

    let out = std::path::absolute(out)?;
    let mut args = vec!["bundle", "create", "-q", text(&out)?, &reference];
    if whole {
        args.extend(["--branches", "--tags", "--remotes=origin"]);
    }
    args.push("--stdin");
    let mut not = String::new();
    for commit in commits_here(folder, known).await? {
        not.push_str(&format!("^{commit}\n"));
    }
    run(folder, &args, not.as_bytes(), &[]).await?;
    Ok(Work {
        branch,
        line: lineage.line,
        head,
        staged,
        work,
        base: worktrees::origin_head(folder).await?,
    })
}

async fn commits_here(repo: &Path, known: &[String]) -> anyhow::Result<Vec<String>> {
    let asked: String = known
        .iter()
        .filter(|id| is_object_id(id))
        .map(|id| format!("{id}\n"))
        .collect();
    if asked.is_empty() {
        return Ok(Vec::new());
    }
    let args = ["cat-file", "--batch-check=%(objectname) %(objecttype)"];
    let said = run(repo, &args, asked.as_bytes(), &[]).await?;
    Ok(String::from_utf8_lossy(&said)
        .lines()
        .filter_map(|line| line.strip_suffix(" commit"))
        .map(str::to_owned)
        .collect())
}

pub(super) async fn commit(
    folder: &Path,
    tree: &str,
    parents: &[&str],
    message: &str,
) -> anyhow::Result<String> {
    let (name, email) = (OsStr::new("Feresa"), OsStr::new("feresa@localhost"));
    let mut args = vec!["-c", "i18n.commitEncoding=UTF-8", "commit-tree", tree];
    for parent in parents {
        args.extend(["-p", parent]);
    }
    args.extend(["-F", "-"]);
    let said = run(
        folder,
        &args,
        message.as_bytes(),
        &[
            ("GIT_AUTHOR_NAME", name),
            ("GIT_AUTHOR_EMAIL", email),
            ("GIT_COMMITTER_NAME", name),
            ("GIT_COMMITTER_EMAIL", email),
        ],
    )
    .await?;
    Ok(trimmed(&said))
}

/// Whether the folder still holds exactly this work: the same branch at the same commit, the
/// same staged and the same on the disk. Ignored files do not count.
pub async fn saved_as(folder: &Path, work: &Work) -> anyhow::Result<bool> {
    git::with_limit(LONG, holds(folder, work)).await
}

async fn holds(folder: &Path, work: &Work) -> anyhow::Result<bool> {
    if refuse_reason(folder).await?.is_some()
        || on_branch(folder).await?.as_ref() != Some(&work.branch)
        || worktrees::rev(folder, "HEAD").await? != work.head
        || !has_commit(folder, &work.staged).await?
        || !has_commit(folder, &work.work).await?
    {
        return Ok(false);
    }
    let was = Trees {
        staged: tree_of(folder, &work.staged).await?,
        work: tree_of(folder, &work.work).await?,
    };
    Ok(Bench::new(folder).await?.trees().await? == was)
}

pub(super) async fn notes_of(repo: &Path, work: &str) -> anyhow::Result<Notes> {
    let commit = settled(repo, &["cat-file", "commit", work]).await?;
    let commit = String::from_utf8(commit).context("the work's notes are not valid text")?;
    let notes = commit.lines().last().unwrap_or_default();
    serde_json::from_str(notes).context("the work's notes cannot be read")
}

/// Throwaway indexes over a folder. Each starts from a tree, without the times and sizes a used
/// index remembers, so git reads every file instead of trusting that nothing changed.
pub(super) struct Bench<'a> {
    pub(super) folder: &'a Path,
    pub(super) git_dir: PathBuf,
    dir: PathBuf,
    /// The empty tree, read in place of every `.gitattributes` so none of them converts a file.
    no_attributes: String,
}

impl Drop for Bench<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// `raw` runs git so that it takes and gives files byte for byte, `own` by the owner's rules.
/// With `_in` it works on another folder than the repository's.
impl<'a> Bench<'a> {
    pub(super) async fn new(folder: &'a Path) -> anyhow::Result<Self> {
        let git_dir = line(folder, &["rev-parse", "--absolute-git-dir"]).await?;
        Self::with(folder, git_dir.into()).await
    }

    /// Over a folder that is not where git knows it to be.
    pub(super) async fn with(folder: &'a Path, git_dir: PathBuf) -> anyhow::Result<Self> {
        let at = format!("--git-dir={}", text(&git_dir)?);
        let empty = [&at, "hash-object", "-t", "tree", "--stdin"];
        let no_attributes = line(folder, &empty).await?;
        let dir = std::env::temp_dir().join(format!("feresa-move-{}", Uuid::now_v7()));
        std::fs::create_dir(&dir).with_context(|| format!("making {}", dir.display()))?;
        Ok(Self {
            folder,
            git_dir,
            dir,
            no_attributes,
        })
    }

    pub(super) async fn own_output(
        &self,
        folder: &Path,
        index: &str,
        args: &[&str],
        stdin: &[u8],
    ) -> anyhow::Result<Output> {
        let index = self.dir.join(index);
        let env = [
            ("GIT_INDEX_FILE", index.as_os_str()),
            ("GIT_DIR", self.git_dir.as_os_str()),
            ("GIT_WORK_TREE", folder.as_os_str()),
            // One warning is recognised by its words.
            ("LC_ALL", OsStr::new("C")),
        ];
        output(folder, args, stdin, &env).await
    }

    async fn raw_output(
        &self,
        folder: &Path,
        index: &str,
        args: &[&str],
        stdin: &[u8],
    ) -> anyhow::Result<Output> {
        let attributes = format!("--attr-source={}", self.no_attributes);
        let as_they_are = [
            attributes.as_str(),
            "-c",
            "core.attributesFile=",
            "-c",
            "core.autocrlf=false",
            "-c",
            "core.safecrlf=false",
        ];
        let args = [&as_they_are[..], args].concat();
        self.own_output(folder, index, &args, stdin).await
    }

    pub(super) async fn raw_in(
        &self,
        folder: &Path,
        index: &str,
        args: &[&str],
        stdin: &[u8],
    ) -> anyhow::Result<Vec<u8>> {
        let said = self.raw_output(folder, index, args, stdin).await?;
        git::succeeded(folder, args, said.status, &said.stderr)?;
        // Git skips a folder it cannot open and still succeeds, which would drop its files.
        let warned = String::from_utf8_lossy(&said.stderr);
        if let Some(line) = warned
            .lines()
            .find(|line| line.contains("could not open directory"))
        {
            anyhow::bail!("{line}");
        }
        Ok(said.stdout)
    }

    pub(super) async fn raw(
        &self,
        index: &str,
        args: &[&str],
        stdin: &[u8],
    ) -> anyhow::Result<Vec<u8>> {
        self.raw_in(self.folder, index, args, stdin).await
    }

    pub(super) async fn own_in(
        &self,
        folder: &Path,
        index: &str,
        args: &[&str],
        stdin: &[u8],
    ) -> anyhow::Result<Vec<u8>> {
        let said = self.own_output(folder, index, args, stdin).await?;
        git::succeeded(folder, args, said.status, &said.stderr)?;
        Ok(said.stdout)
    }

    /// The files in a folder that differ from an index, by the owner's rules.
    pub(super) async fn changed_in(
        &self,
        folder: &Path,
        index: &str,
    ) -> anyhow::Result<Vec<String>> {
        refreshed(folder, &self.own_output(folder, index, REFRESH, &[]).await?)?;
        let args = ["diff-files", "--name-only", "-z"];
        Ok(paths(&self.own_in(folder, index, &args, &[]).await?))
    }

    pub(super) async fn write_tree(&self, index: &str) -> anyhow::Result<String> {
        Ok(trimmed(&self.raw(index, &["write-tree"], &[]).await?))
    }

    /// Writes files of a tree into an empty folder.
    pub(super) async fn write_into(
        &self,
        folder: &Path,
        tree: &str,
        files: &[String],
    ) -> anyhow::Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        self.raw_in(folder, "out", &["read-tree", tree], &[])
            .await?;
        let args = ["checkout-index", "-z", "--stdin"];
        self.raw_in(folder, "out", &args, &nul_list(files)).await?;
        Ok(())
    }

    /// A throwaway folder with these files of a tree.
    pub(super) async fn folder_of(&self, tree: &str, files: &[String]) -> anyhow::Result<PathBuf> {
        let folder = self.dir.join(Uuid::now_v7().to_string());
        std::fs::create_dir(&folder)?;
        self.write_into(&folder, tree, files).await?;
        Ok(folder)
    }

    /// An index file with everything the notes say besides the tree, stamped with this folder's
    /// files.
    pub(super) async fn index_of(&self, staged: &str, notes: &Notes) -> anyhow::Result<PathBuf> {
        const INDEX: &str = "next";
        self.own_in(self.folder, INDEX, &["read-tree", staged], &[])
            .await?;
        refreshed(
            self.folder,
            &self.own_output(self.folder, INDEX, REFRESH, &[]).await?,
        )?;
        let add = [
            LITERALLY,
            "add",
            "-N",
            "-f",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ];
        let marks: [(&[&str], &[String]); 3] = [
            (&add, &notes.intent_to_add),
            (
                &["update-index", "--assume-unchanged", "-z", "--stdin"],
                &notes.assume_unchanged,
            ),
            (
                &["update-index", "--skip-worktree", "-z", "--stdin"],
                &notes.skip_worktree,
            ),
        ];
        for (args, files) in marks {
            if !files.is_empty() {
                self.own_in(self.folder, INDEX, args, &nul_list(files))
                    .await?;
            }
        }
        Ok(self.dir.join(INDEX))
    }

    /// The tree of what is staged.
    pub(super) async fn staged(&self) -> anyhow::Result<String> {
        let index = self.git_dir.join("index");
        let copy = self.dir.join("copy");
        let _ = std::fs::remove_file(&copy);
        match std::fs::copy(&index, &copy) {
            Err(err) if err.kind() != ErrorKind::NotFound => {
                return Err(err).with_context(|| format!("copying {}", index.display()));
            }
            _ => {}
        }
        self.write_tree("copy").await
    }

    pub(super) async fn trees(&self) -> anyhow::Result<Trees> {
        Ok(self.read_folder().await?.0)
    }

    async fn trees_and_notes(&self) -> anyhow::Result<(Trees, Notes)> {
        let (trees, mut notes, absent) = self.read_folder().await?;
        self.raw("owner", &["read-tree", &trees.staged], &[])
            .await?;
        notes.changed = self.changed_in(self.folder, "owner").await?;
        notes.changed.retain(|path| !absent.contains(path));
        notes.id = Uuid::now_v7().to_string();
        Ok((trees, notes))
    }

    /// The folder's two trees, what its index says besides them, and the files its index says are
    /// left out of the folder on purpose, as a sparse checkout does.
    async fn read_folder(&self) -> anyhow::Result<(Trees, Notes, HashSet<String>)> {
        let staged = self.staged().await?;
        let listed = self
            .raw("copy", &["ls-files", "-v", "-s", "-z"], &[])
            .await?;
        let in_tree: HashSet<_> = files_of(self.folder, &staged).await?.into_iter().collect();

        let mut notes = Notes::default();
        let mut absent = HashMap::new();
        for entry in entries(&listed) {
            let there = on_disk(self.folder, &entry.path);
            // Git writes no tree entry for a file that is only announced.
            if !in_tree.contains(&entry.path) {
                if there {
                    notes.intent_to_add.push(entry.path);
                }
                continue;
            }
            if entry.tag.is_ascii_lowercase() {
                notes.assume_unchanged.push(entry.path.clone());
            }
            if entry.tag.eq_ignore_ascii_case(&'S') {
                if there {
                    notes.skip_worktree.push(entry.path);
                } else {
                    absent.insert(entry.path, (entry.mode, entry.id));
                }
            }
        }

        self.raw("work", &["read-tree", &staged], &[]).await?;
        self.raw("work", &["add", "-A"], &[]).await?;
        if !notes.intent_to_add.is_empty() {
            let args = [
                LITERALLY,
                "add",
                "-f",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ];
            self.raw("work", &args, &nul_list(&notes.intent_to_add))
                .await?;
        }
        if !absent.is_empty() {
            let kept: String = absent
                .iter()
                .map(|(path, (mode, id))| format!("{mode} {id} 0\t{path}\0"))
                .collect();
            self.raw(
                "work",
                &["update-index", "-z", "--index-info"],
                kept.as_bytes(),
            )
            .await?;
        }
        let work = self.write_tree("work").await?;
        Ok((Trees { staged, work }, notes, absent.into_keys().collect()))
    }

    /// The files of a tree that are not on the disk byte for byte.
    pub(super) async fn unlike(&self, tree: &str) -> anyhow::Result<HashSet<String>> {
        self.raw("check", &["read-tree", tree], &[]).await?;
        let said = self.raw_output(self.folder, "check", REFRESH, &[]).await?;
        refreshed(self.folder, &said)?;
        let args = ["diff-files", "--name-only", "-z"];
        Ok(paths(&self.raw("check", &args, &[]).await?)
            .into_iter()
            .collect())
    }
}
