//! Reading a folder into two trees without touching it, and bundling them.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Mutex, PoisonError};

use anyhow::Context;
use feresa_agents::{AgentProcess, Output as Said, Spawn};
use feresa_protocol::SessionId;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::lineage;
use super::refs::head_of;
use super::refusals::{is_shallow, look};
use super::settings::is_partial;
use super::upstream::{Upstream, upstream_of};
use super::{
    Commit, Entry, HEADS, LITERALLY, LONG, MOVE_REFS, SETTLED, Work, commits, common_dir, files_of,
    is_object_id, nul_list, on_disk, output, paths, run, text, trimmed,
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
    if is_shallow(&common_dir(repo)?)? || is_partial(repo).await? {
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

/// Bundles a project's commits into `out`: all branches, tags and what is known of `origin`.
/// Nothing of it goes on once this is dropped.
pub async fn pack_whole(folder: &Path, out: &Path) -> anyhow::Result<()> {
    let out = std::path::absolute(out)?;
    let bundle = ["bundle", "create", "-q", text(&out)?];
    let args = [SETTLED, &bundle, WHOLE].concat();
    let spec = Spawn {
        exe: "git".into(),
        args: args.iter().map(Into::into).collect(),
        cwd: folder.to_owned(),
        env: std::env::vars_os()
            .chain([("GIT_OPTIONAL_LOCKS".into(), "0".into())])
            .collect(),
    };
    let packing = async {
        // The git that packs is one that this git starts, and would go on without it.
        let mut git = AgentProcess::spawn(spec).context("cannot run git")?;
        git.close_stdin();
        while git.next_line_or_exit().await != Said::Closed {}
        let exit = git.wait().await;
        anyhow::ensure!(
            exit.code == Some(0),
            "git bundle failed: {}",
            exit.stderr_tail.trim()
        );
        Ok(())
    };
    tokio::time::timeout(LONG, packing)
        .await
        .context("git bundle took too long")?
}

/// What a bundle of a whole project holds.
const WHOLE: &[&str] = &["--branches", "--tags", "--remotes=origin"];

async fn pack_up(
    folder: &Path,
    session: &SessionId,
    known: &[String],
    whole: bool,
    out: &Path,
) -> anyhow::Result<Work> {
    let looked = look(folder).await?.map_err(anyhow::Error::msg)?;
    let (branch, head) = (looked.branch, looked.head);
    let (trees, mut notes) = looked.bench.trees_and_notes(&looked.tracked).await?;
    let base = looked.tips.base.clone();
    notes.upstream = upstream_of(folder, looked.tips).await?;
    let lineage = lineage::of(&looked.settings, &branch)?;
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
    let mut args = vec!["bundle", "create", "-q", text(&out)?];
    if whole {
        args.extend(WHOLE);
    } else {
        // The other device can know commits that are not here. With `whole` this would also leave
        // out a branch whose commit is lost, without a word.
        args.push("--ignore-missing");
    }
    args.push(&reference);
    args.push("--stdin");
    let known = known.iter().filter(|id| is_object_id(id));
    let not: String = known.map(|id| format!("^{id}\n")).collect();
    run(folder, &args, not.as_bytes(), &[]).await?;
    Ok(Work {
        branch,
        line: lineage.line,
        head,
        staged,
        work,
        base,
    })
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
    let still_holds = async {
        let Some((bench, was)) = holding(folder, work).await? else {
            return Ok(false);
        };
        // Looking through the files takes a while, and the owner can commit or stage meanwhile.
        let on = head_of(&bench.git_dir).await;
        Ok(on == Some(format!("{HEADS}{}", work.branch))
            && worktrees::rev(folder, "HEAD").await? == work.head
            && bench.staged().await? == was.staged)
    };
    git::with_limit(LONG, still_holds).await
}

/// The work's trees when the folder still holds exactly them, with the bench that told.
pub(super) async fn holding<'a>(
    folder: &'a Path,
    work: &Work,
) -> anyhow::Result<Option<(Bench<'a>, Trees)>> {
    let Ok(looked) = look(folder).await? else {
        return Ok(None);
    };
    if looked.branch != work.branch || looked.head != work.head {
        return Ok(None);
    }
    let [Some(staged), Some(all)] = commits(folder, [&work.staged, &work.work]).await? else {
        return Ok(None);
    };
    let was = Trees {
        staged: staged.tree()?,
        work: all.tree()?,
    };
    let holds = looked.bench.trees(&looked.tracked).await? == was;
    Ok(holds.then_some((looked.bench, was)))
}

impl Notes {
    pub(super) fn of(work: &Commit) -> anyhow::Result<Self> {
        let commit = str::from_utf8(&work.0).context("the work's notes are not valid text")?;
        let notes = commit.lines().last().unwrap_or_default();
        serde_json::from_str(notes).context("the work's notes cannot be read")
    }
}

/// Throwaway indexes over a folder. Each starts from a tree, without the times and sizes a used
/// index remembers, so git reads every file instead of trusting that nothing changed.
pub(super) struct Bench<'a> {
    pub(super) folder: &'a Path,
    pub(super) git_dir: PathBuf,
    dir: PathBuf,
    /// The empty tree, read in place of every `.gitattributes` so none of them converts a file.
    no_attributes: &'static str,
    /// The trees there is an untouched index of.
    read: Mutex<HashMap<String, PathBuf>>,
}

/// The empty tree's id, which git knows in every repository. Any id tells how this one hashes.
fn empty_tree(like: &str) -> &'static str {
    match like.len() {
        64 => "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321",
        _ => "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
    }
}

/// Stamps an index with the files in a folder, and names those that differ.
const REFRESH: &[&str] = &["update-index", "--refresh"];
const DIFFER: &[&str] = &["diff-files", "--name-only", "-z"];

/// The id of a file with nothing in it, by how a repository hashes.
const EMPTY: [&str; 2] = [
    "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391",
    "473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813",
];

impl Drop for Bench<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// `raw` runs git so that it takes and gives files byte for byte, `own` by the owner's rules.
/// With `_in` it works on another folder than the repository's.
impl<'a> Bench<'a> {
    /// The copy of the folder's own index.
    pub(super) const COPY: &'static str = "copy";
    const OUT: &'static str = "out";

    /// `an_id` is any object's id in the repository. The folder need not be where git knows it to
    /// be.
    pub(super) fn new(folder: &'a Path, git_dir: PathBuf, an_id: &str) -> anyhow::Result<Self> {
        let dir = std::env::temp_dir().join(format!("feresa-move-{}", Uuid::now_v7()));
        std::fs::create_dir(&dir).with_context(|| format!("making {}", dir.display()))?;
        Ok(Self {
            folder,
            git_dir,
            dir,
            no_attributes: empty_tree(an_id),
            read: Mutex::default(),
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

    /// Makes an index of a tree, without times and sizes. Only an id may stand for the tree, as a
    /// tree read before is not read again.
    pub(super) async fn read_tree(&self, index: &str, tree: &str) -> anyhow::Result<()> {
        let known = || self.read.lock().unwrap_or_else(PoisonError::into_inner);
        let read = known().get(tree).cloned();
        let read = match read {
            Some(read) => read,
            None => {
                let name = format!("tree-{tree}");
                self.raw(&name, &["read-tree", tree], &[]).await?;
                let read = self.dir.join(name);
                known().insert(tree.to_owned(), read.clone());
                read
            }
        };
        let index = self.dir.join(index);
        std::fs::copy(&read, &index).with_context(|| format!("writing {}", index.display()))?;
        Ok(())
    }

    /// The files `REFRESH` said to differ. `None` when a name with a line break in it does not
    /// come out whole.
    fn differing(folder: &Path, said: &Output) -> anyhow::Result<Option<Vec<String>>> {
        // Exits 1 when some file has changed.
        if said.status.code() != Some(1) {
            git::succeeded(folder, REFRESH, said.status, &said.stderr)?;
        }
        let named = String::from_utf8_lossy(&said.stdout);
        Ok(named
            .split_terminator('\n')
            .map(|line| Some(line.strip_suffix(": needs update")?.to_owned()))
            .collect())
    }

    /// The files in a folder that differ from an index, by the owner's rules.
    pub(super) async fn changed_in(
        &self,
        folder: &Path,
        index: &str,
    ) -> anyhow::Result<Vec<String>> {
        let said = self.own_output(folder, index, REFRESH, &[]).await?;
        match Self::differing(folder, &said)? {
            Some(changed) => Ok(changed),
            None => Ok(paths(&self.own_in(folder, index, DIFFER, &[]).await?)),
        }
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
        self.read_tree(Self::OUT, tree).await?;
        let args = ["checkout-index", "-z", "--stdin"];
        self.raw_in(folder, Self::OUT, &args, &nul_list(files))
            .await?;
        Ok(())
    }

    /// Writes a whole tree into the folder, over nothing that is there.
    pub(super) async fn write_all(&self, tree: &str) -> anyhow::Result<()> {
        self.read_tree(Self::OUT, tree).await?;
        self.raw(Self::OUT, &["checkout-index", "-a"], &[]).await?;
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
        self.read_tree(INDEX, staged).await?;
        self.changed_in(self.folder, INDEX).await?;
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
        self.copy_index()?;
        self.write_tree(Self::COPY).await
    }

    pub(super) fn copy_index(&self) -> anyhow::Result<()> {
        let index = self.git_dir.join("index");
        let copy = self.dir.join(Self::COPY);
        let _ = std::fs::remove_file(&copy);
        match std::fs::copy(&index, &copy) {
            Err(err) if err.kind() != ErrorKind::NotFound => {
                Err(err).with_context(|| format!("copying {}", index.display()))
            }
            _ => Ok(()),
        }
    }

    /// The folder's trees. `tracked` is what the copy of its index lists.
    pub(super) async fn trees(&self, tracked: &[Entry]) -> anyhow::Result<Trees> {
        Ok(self.read_folder(tracked).await?.0)
    }

    async fn trees_and_notes(&self, tracked: &[Entry]) -> anyhow::Result<(Trees, Notes)> {
        let (trees, mut notes, absent) = self.read_folder(tracked).await?;
        self.read_tree("owner", &trees.staged).await?;
        notes.changed = self.changed_in(self.folder, "owner").await?;
        notes.changed.retain(|path| !absent.contains(path));
        notes.id = Uuid::now_v7().to_string();
        Ok((trees, notes))
    }

    /// The folder's two trees, what its index says besides them, and the files its index says are
    /// left out of the folder on purpose, as a sparse checkout does.
    async fn read_folder(
        &self,
        tracked: &[Entry],
    ) -> anyhow::Result<(Trees, Notes, HashSet<String>)> {
        let staged = self.write_tree(Self::COPY).await?;
        // Git writes no tree entry for a file that is only announced, and lists it as an empty one.
        let empty = tracked.iter().filter(|entry| EMPTY.contains(&&*entry.id));
        let mut announced: HashSet<_> = empty.map(|entry| &entry.path).collect();
        if !announced.is_empty() {
            for path in files_of(self.folder, &staged).await? {
                announced.remove(&path);
            }
        }

        let mut notes = Notes::default();
        let mut absent = HashMap::new();
        for entry in tracked {
            let there = on_disk(self.folder, &entry.path);
            if announced.contains(&entry.path) {
                if there {
                    notes.intent_to_add.push(entry.path.clone());
                }
                continue;
            }
            if entry.tag.is_ascii_lowercase() {
                notes.assume_unchanged.push(entry.path.clone());
            }
            if entry.tag.eq_ignore_ascii_case(&'S') {
                if there {
                    notes.skip_worktree.push(entry.path.clone());
                } else {
                    absent.insert(entry.path.clone(), (&entry.mode, &entry.id));
                }
            }
        }

        self.read_tree("work", &staged).await?;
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
        const INDEX: &str = "check";
        self.read_tree(INDEX, tree).await?;
        let said = self.raw_output(self.folder, INDEX, REFRESH, &[]).await?;
        let unlike = match Self::differing(self.folder, &said)? {
            Some(unlike) => unlike,
            None => paths(&self.raw(INDEX, DIFFER, &[]).await?),
        };
        Ok(unlike.into_iter().collect())
    }
}
