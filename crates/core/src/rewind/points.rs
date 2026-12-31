//! What a folder's files are at one moment, as a git tree. It is made with an index and an object
//! folder of Feresa's own, so nothing changes in the repository. What git ignores is not in it.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::git::{self, Extra};
use crate::store::new_id;

/// Before the agent's first tool runs, so it cannot take long.
pub(crate) const TAKE_LIMIT: Duration = Duration::from_secs(20);
const PUT_LIMIT: Duration = Duration::from_secs(120);
/// A repository inside this one, of which a tree holds only the commit.
const GITLINK: &str = "160000";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Point {
    pub tree: String,
    /// Missing before the first commit.
    pub head: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Blob {
    mode: String,
    id: String,
}

/// A file that is not the same at two points; missing at the one where it was not there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Change {
    pub path: String,
    pub from: Option<Blob>,
    pub to: Option<Blob>,
    /// Its lines on disk end without a carriage return, which its blob does not tell.
    #[serde(default)]
    pub lf: bool,
}

impl Change {
    pub fn back(self) -> Change {
        Change {
            path: self.path,
            from: self.to,
            to: self.from,
            lf: self.lf,
        }
    }
}

pub(crate) struct Points {
    folder: PathBuf,
    workdir: PathBuf,
}

impl Points {
    /// Of the files in `workdir`, kept in `folder`.
    pub fn new(folder: PathBuf, workdir: impl Into<PathBuf>) -> Points {
        Points {
            folder,
            workdir: workdir.into(),
        }
    }

    pub async fn take(&self) -> anyhow::Result<Point> {
        let bench = self.bench(TAKE_LIMIT).await?;
        let own = bench.git_path("index").await?;
        if own.exists() {
            // Its record of which files are unchanged saves reading them all.
            tokio::fs::copy(&own, &bench.index)
                .await
                .context("copying git's index")?;
        }
        bench.run(&["add", "-A", "--", "."], &[]).await?;
        let tree = text(bench.run(&["write-tree"], &[]).await?)?;
        let head = git::output(&self.workdir, &["rev-parse", "-q", "--verify", "HEAD"]).await?;
        let head = head
            .status
            .success()
            .then(|| text(head.stdout))
            .transpose()?;
        Ok(Point { tree, head })
    }

    /// What differs between two trees, or commits; repositories inside this one are left out.
    pub async fn changes(&self, from: &str, to: &str) -> anyhow::Result<Vec<Change>> {
        if from == to {
            return Ok(Vec::new());
        }
        let bench = self.bench(TAKE_LIMIT).await?;
        let args = [
            "diff-tree",
            "-r",
            "-z",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            from,
            to,
        ];
        read_changes(&text(bench.run(&args, &[]).await?)?)
    }

    pub async fn paths_changed(&self, from: &str, to: &str) -> anyhow::Result<HashSet<String>> {
        let changes = self.changes(from, to).await?;
        Ok(changes.into_iter().map(|change| change.path).collect())
    }

    /// The changes toward `tree`, without those of files that git ignores now or did then: the
    /// copies do not hold what is in such a file.
    pub async fn known(&self, changes: Vec<Change>, tree: &str) -> anyhow::Result<Vec<Change>> {
        let unseen = self.unseen(&changes).await?;
        let ignored = self.ignored_in(tree, &changes).await?;
        let (root, mut changes) = (self.workdir.clone(), changes);
        changes.retain(|change| !unseen.contains(&change.path) && !ignored.contains(&change.path));
        let looked = tokio::task::spawn_blocking(move || {
            for change in changes.iter_mut().filter(|change| change.from.is_some()) {
                let text = std::fs::read(root.join(&change.path)).unwrap_or_default();
                change.lf = text.contains(&b'\n') && !text.windows(2).any(|two| two == b"\r\n");
            }
            changes
        });
        Ok(looked.await?)
    }

    /// The files that are there though the changes take them for missing.
    pub async fn unseen(&self, changes: &[Change]) -> anyhow::Result<HashSet<String>> {
        // Windows finds a file by its name in other letters too, as when only those changed.
        let going = changes.iter().filter(|change| change.to.is_none());
        let going: HashSet<String> = going.map(|change| change.path.to_lowercase()).collect();
        let created = changes.iter().filter(|change| change.from.is_none());
        let created = created.filter(|change| !going.contains(&change.path.to_lowercase()));
        let created: Vec<String> = created.map(|change| change.path.clone()).collect();
        let root = self.workdir.clone();
        let there = move |path: &String| {
            std::fs::symlink_metadata(root.join(path)).is_ok_and(|found| !found.is_dir())
        };
        let look = move || created.into_iter().filter(there).collect();
        Ok(tokio::task::spawn_blocking(look).await?)
    }

    /// The files the changes delete that the ignore rules in `tree` leave out.
    async fn ignored_in(&self, tree: &str, changes: &[Change]) -> anyhow::Result<HashSet<String>> {
        let going = changes.iter().filter(|change| change.to.is_none());
        let going: Vec<&str> = going.map(|change| change.path.as_str()).collect();
        if going.is_empty() {
            return Ok(HashSet::new());
        }
        let bench = self.bench(TAKE_LIMIT).await?;
        let listed = text(bench.run(&["ls-tree", "-r", "-z", tree], &[]).await?)?;
        let rules = listed.split_inclusive('\0').filter(|entry| {
            let path = entry.trim_end_matches('\0').split('\t').nth(1);
            path.is_some_and(|path| path.rsplit('/').next() == Some(".gitignore"))
        });
        let rules: String = rules.collect();
        // Git reads the rules from a folder, so they get one with nothing else in it.
        let folder = self.folder.join(format!("rules-{}", new_id()));
        tokio::fs::create_dir(&folder)
            .await
            .context("making a folder for the rules")?;
        let ignored = self.ignored_by(&bench, &rules, &folder, &going).await;
        let _ = tokio::fs::remove_dir_all(&folder).await;
        ignored
    }

    async fn ignored_by(
        &self,
        bench: &Bench,
        rules: &str,
        folder: &Path,
        paths: &[&str],
    ) -> anyhow::Result<HashSet<String>> {
        if !rules.is_empty() {
            let index = ["update-index", "-z", "--index-info"];
            bench.run(&index, rules.as_bytes()).await?;
            let into = folder.to_string_lossy().replace('\\', "/");
            let into = format!("--prefix={into}/");
            let write = ["checkout-index", "-a", "-f", "-q", &into];
            bench.run(&write, &[]).await?;
        }
        let git_dir = text(git::run(&self.workdir, &["rev-parse", "--absolute-git-dir"]).await?)?;
        let asked = paths.join("\0") + "\0";
        let extra = Extra {
            limit: TAKE_LIMIT,
            stdin: asked.as_bytes(),
            env: &[
                ("GIT_DIR", git_dir.as_ref()),
                ("GIT_WORK_TREE", folder.as_os_str()),
            ],
        };
        let args = ["check-ignore", "--no-index", "-z", "--stdin"];
        let said = git::output_with(folder, &args, &extra).await?;
        // It ends with 1 when none is ignored.
        if said.status.code() != Some(1) {
            git::succeeded(&self.workdir, &args, said.status, &said.stderr)?;
        }
        let said = text(said.stdout)?;
        let ignored = said.split('\0').filter(|path| !path.is_empty());
        Ok(ignored.map(str::to_owned).collect())
    }

    /// Makes each file what it is `to` be. When that fails halfway, what was done is undone first.
    pub async fn put(&self, changes: &[Change]) -> anyhow::Result<()> {
        self.all_there(changes).await?;
        let (gone, written): (Vec<Change>, Vec<Change>) = changes
            .iter()
            .cloned()
            .partition(|change| change.to.is_none());
        let mut done = Vec::new();
        let put = async {
            for change in gone {
                self.delete(&change.path).await?;
                done.push(change.back());
            }
            self.way_is_free(&written).await?;
            let result = self.write(&written).await;
            done.extend(written.into_iter().map(Change::back));
            result
        };
        let Err(err) = put.await else { return Ok(()) };
        for change in done.iter().filter(|change| change.to.is_none()) {
            self.delete(&change.path).await?;
        }
        done.retain(|change| change.to.is_some());
        match self.write(&done).await {
            Ok(()) => Err(err),
            Err(also) => Err(err.context(format!("putting the files back failed too: {also:#}"))),
        }
    }

    /// Git deletes objects nothing refers to in time, and a commit's are the repository's.
    async fn all_there(&self, changes: &[Change]) -> anyhow::Result<()> {
        let blobs = changes.iter().flat_map(|change| [&change.from, &change.to]);
        let mut ids: Vec<&str> = blobs.flatten().map(|blob| blob.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            return Ok(());
        }
        let bench = self.bench(PUT_LIMIT).await?;
        let asked = ids.join("\n") + "\n";
        let said = bench
            .run(&["cat-file", "--batch-check"], asked.as_bytes())
            .await?;
        let gone = text(said)?.lines().any(|line| line.ends_with(" missing"));
        anyhow::ensure!(!gone, "git no longer has some of these files");
        Ok(())
    }

    async fn delete(&self, name: &str) -> anyhow::Result<()> {
        let (root, path) = (self.workdir.clone(), self.workdir.join(name));
        let deleted = tokio::task::spawn_blocking(move || {
            remove(&path)?;
            remove_empty(&path, &root);
            std::io::Result::Ok(())
        });
        deleted
            .await?
            .with_context(|| format!("{name} cannot be deleted"))
    }

    /// Git would delete whatever stands where a file or its folder has to be.
    async fn way_is_free(&self, changes: &[Change]) -> anyhow::Result<()> {
        let root = self.workdir.clone();
        let paths: Vec<PathBuf> = changes
            .iter()
            .map(|change| root.join(&change.path))
            .collect();
        let look = move || {
            for path in &paths {
                let found = |path: &Path| std::fs::symlink_metadata(path).ok();
                let folder = found(path).is_some_and(|it| it.is_dir());
                anyhow::ensure!(!folder, "a folder is in the way at {}", path.display());
                let above = path.ancestors().skip(1).take_while(|above| *above != root);
                for above in above {
                    let file = found(above).is_some_and(|it| !it.is_dir());
                    anyhow::ensure!(!file, "a file is in the way at {}", above.display());
                }
            }
            Ok(())
        };
        tokio::task::spawn_blocking(look).await?
    }

    async fn write(&self, changes: &[Change]) -> anyhow::Result<()> {
        let (lf, usual): (Vec<&Change>, Vec<&Change>) = changes.iter().partition(|it| it.lf);
        self.write_as(&usual, &[]).await?;
        let plain = ["-c", "core.autocrlf=false", "-c", "core.eol=lf"];
        self.write_as(&lf, &plain).await
    }

    async fn write_as(&self, changes: &[&Change], settings: &[&str]) -> anyhow::Result<()> {
        let entries = changes.iter().filter_map(|change| {
            let blob = change.to.as_ref()?;
            Some(format!("{} {}\t{}\0", blob.mode, blob.id, change.path))
        });
        let entries: String = entries.collect();
        if entries.is_empty() {
            return Ok(());
        }
        let bench = self.bench(PUT_LIMIT).await?;
        let index = ["update-index", "-z", "--index-info"];
        bench.run(&index, entries.as_bytes()).await?;
        let args = [settings, &["checkout-index", "-a", "-f", "-q"]].concat();
        bench.run(&args, &[]).await?;
        Ok(())
    }

    async fn bench(&self, limit: Duration) -> anyhow::Result<Bench> {
        let objects = self.folder.join("objects");
        tokio::fs::create_dir_all(&objects)
            .await
            .with_context(|| format!("making {}", objects.display()))?;
        let mut bench = Bench {
            index: self.folder.join(format!("index-{}", new_id())),
            workdir: self.workdir.clone(),
            objects: objects.into(),
            repo_objects: OsString::new(),
            limit,
        };
        bench.repo_objects = bench.git_path("objects").await?.into();
        Ok(bench)
    }
}

/// Git with an index of its own, gone with this.
struct Bench {
    index: PathBuf,
    workdir: PathBuf,
    objects: OsString,
    repo_objects: OsString,
    limit: Duration,
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.index);
        let _ = std::fs::remove_file(self.index.with_extension("lock"));
    }
}

impl Bench {
    async fn git_path(&self, name: &str) -> anyhow::Result<PathBuf> {
        let args = ["rev-parse", "--path-format=absolute", "--git-path", name];
        Ok(text(git::run(&self.workdir, &args).await?)?.into())
    }

    async fn run(&self, args: &[&str], stdin: &[u8]) -> anyhow::Result<Vec<u8>> {
        let settings = [
            // Git tells a hook of every index it writes, and the hook can be a stranger's file.
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.safecrlf=false",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.longpaths=true",
            "-c",
            "advice.addEmbeddedRepo=false",
        ];
        let args: Vec<&str> = settings.iter().chain(args).copied().collect();
        let extra = Extra {
            limit: self.limit,
            stdin,
            env: &[
                ("GIT_INDEX_FILE", self.index.as_os_str()),
                ("GIT_OBJECT_DIRECTORY", &self.objects),
                ("GIT_ALTERNATE_OBJECT_DIRECTORIES", &self.repo_objects),
            ],
        };
        let output = git::output_with(&self.workdir, &args, &extra).await?;
        git::succeeded(&self.workdir, &args, output.status, &output.stderr)?;
        Ok(output.stdout)
    }
}

fn text(said: Vec<u8>) -> anyhow::Result<String> {
    let mut said = String::from_utf8(said).context("a file's name is not valid text")?;
    said.truncate(said.trim_end_matches(['\r', '\n']).len());
    Ok(said)
}

/// `:<mode> <mode> <id> <id> <status>`, then the path, each ended by a NUL.
fn read_changes(said: &str) -> anyhow::Result<Vec<Change>> {
    let mut changes = Vec::new();
    let mut fields = said.split('\0');
    while let (Some(about), Some(path)) = (fields.next().filter(|f| !f.is_empty()), fields.next()) {
        let about: Vec<&str> = about.trim_start_matches(':').split(' ').collect();
        let [from_mode, to_mode, from, to, _] = about[..] else {
            anyhow::bail!("git listed a change in another way");
        };
        if from_mode == GITLINK || to_mode == GITLINK {
            continue;
        }
        let blob = |mode: &str, id: &str| {
            (mode != "000000").then(|| Blob {
                mode: mode.into(),
                id: id.into(),
            })
        };
        changes.push(Change {
            path: path.into(),
            from: blob(from_mode, from),
            to: blob(to_mode, to),
            lf: false,
        });
    }
    Ok(changes)
}

fn remove(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        // Windows deletes a link to a folder only as a folder; one with files in it stays.
        Err(err) => std::fs::remove_dir(path).map_err(|_| err),
        Ok(()) => Ok(()),
    }
}

/// Git keeps no empty folders, so the last file takes its folder along.
fn remove_empty(path: &Path, root: &Path) {
    for folder in path.ancestors().skip(1) {
        if folder == root || std::fs::remove_dir(folder).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder {
        dir: tempfile::TempDir,
        points: Points,
    }

    impl Folder {
        async fn new() -> Folder {
            let dir = tempfile::tempdir().unwrap();
            let repo = dir.path().join("repo");
            std::fs::create_dir(&repo).unwrap();
            let folder = Folder {
                points: Points::new(dir.path().join("points"), &repo),
                dir,
            };
            folder.git(&["init", "-q"]).await;
            folder.git(&["config", "user.name", "t"]).await;
            folder.git(&["config", "user.email", "t@t"]).await;
            folder.write(".gitignore", "*.log\n");
            folder.write("kept.txt", "kept\n");
            folder.write("src/a.txt", "one\n");
            folder.git(&["add", "."]).await;
            folder.git(&["commit", "-qm", "first"]).await;
            folder
        }

        fn path(&self, name: &str) -> PathBuf {
            self.dir.path().join("repo").join(name)
        }

        fn write(&self, name: &str, text: &str) {
            let path = self.path(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn read(&self, name: &str) -> Option<String> {
            let text = std::fs::read_to_string(self.path(name)).ok()?;
            Some(text.replace("\r\n", "\n"))
        }

        async fn git(&self, args: &[&str]) -> String {
            let said = git::run(&self.path(""), args).await.unwrap();
            String::from_utf8(said).unwrap()
        }
    }

    #[tokio::test]
    async fn files_go_back_with_untracked_ones_and_the_repository_stays_as_it_is() {
        let f = Folder::new().await;
        f.write("notes/new.txt", "mine\n");
        f.write("run.log", "ignored\n");
        let before = f.points.take().await.unwrap();

        f.write("src/a.txt", "two\n");
        f.write("made/deep/b.txt", "made\n");
        std::fs::remove_file(f.path("notes/new.txt")).unwrap();
        f.git(&["add", "src"]).await;
        let status = f.git(&["status", "--porcelain"]).await;
        let objects = f.git(&["count-objects"]).await;
        let after = f.points.take().await.unwrap();
        assert_eq!(f.git(&["status", "--porcelain"]).await, status);
        assert_eq!(f.git(&["count-objects"]).await, objects);

        let changes = f.points.changes(&after.tree, &before.tree).await.unwrap();
        let mut paths: Vec<_> = changes
            .iter()
            .map(|c| (c.path.as_str(), c.to.is_none()))
            .collect();
        paths.sort_unstable();
        let wanted = [
            ("made/deep/b.txt", true),
            ("notes/new.txt", false),
            ("src/a.txt", false),
        ];
        assert_eq!(paths, wanted);
        f.points.put(&changes).await.unwrap();
        assert_eq!(f.read("src/a.txt").unwrap(), "one\n");
        assert_eq!(f.read("notes/new.txt").unwrap(), "mine\n");
        assert_eq!(f.read("run.log").unwrap(), "ignored\n");
        assert!(!f.path("made").exists());
        assert_eq!(f.points.take().await.unwrap(), before);

        // And forward again.
        let forward: Vec<Change> = changes.into_iter().map(Change::back).collect();
        f.points.put(&forward).await.unwrap();
        assert_eq!(f.points.take().await.unwrap(), after);
    }

    #[tokio::test]
    async fn a_commit_made_since_stays_while_its_files_go_back() {
        let f = Folder::new().await;
        let before = f.points.take().await.unwrap();
        f.write("src/a.txt", "two\n");
        f.git(&["commit", "-qam", "second"]).await;
        let after = f.points.take().await.unwrap();
        assert_ne!(before.head, after.head);
        let changes = f.points.changes(&after.tree, &before.tree).await.unwrap();
        f.points.put(&changes).await.unwrap();
        assert_eq!(f.read("src/a.txt").unwrap(), "one\n");
        assert_eq!(
            f.git(&["rev-parse", "HEAD"]).await.trim(),
            after.head.unwrap()
        );
    }

    #[tokio::test]
    async fn nothing_is_touched_when_a_copy_is_gone_or_a_file_cannot_be_written() {
        let f = Folder::new().await;
        f.write("src/a.txt", "two\n");
        let before = f.points.take().await.unwrap();
        f.write("src/a.txt", "three\n");
        f.write("z.txt", "new\n");
        let after = f.points.take().await.unwrap();
        let mut changes = f.points.changes(&after.tree, &before.tree).await.unwrap();
        for change in &mut changes {
            if let Some(blob) = &mut change.to {
                blob.id = "1".repeat(40);
            }
        }
        f.points.put(&changes).await.unwrap_err();
        assert_eq!(f.points.take().await.unwrap(), after);

        // A folder with files in the way of a deletion.
        let mut changes = f.points.changes(&after.tree, &before.tree).await.unwrap();
        std::fs::create_dir_all(f.path("zz/in")).unwrap();
        f.write("zz/in/the.way", "x\n");
        let blob = changes[0].from.clone();
        changes.push(Change {
            path: "zz".into(),
            from: blob,
            to: None,
            lf: false,
        });
        f.points.put(&changes).await.unwrap_err();
        assert_eq!(f.read("src/a.txt").unwrap(), "three\n");
        assert_eq!(f.read("z.txt").unwrap(), "new\n");
        assert_eq!(f.read("zz/in/the.way").unwrap(), "x\n");
    }

    impl Folder {
        async fn back_to(&self, then: &Point) -> Vec<Change> {
            let now = self.points.take().await.unwrap();
            let changes = self.points.changes(&now.tree, &then.tree).await.unwrap();
            self.points.known(changes, &then.tree).await.unwrap()
        }
    }

    #[tokio::test]
    async fn a_file_git_ignores_now_or_did_then_stays() {
        let f = Folder::new().await;
        f.write("tracked.env", "old\n");
        f.write("modules/m.js", "m\n");
        f.write("sub/.gitignore", "own/\n");
        f.write("sub/own/o.txt", "o\n");
        f.git(&["add", "tracked.env"]).await;
        f.git(&["commit", "-qm", "second"]).await;
        let before = f.points.take().await.unwrap();

        f.git(&["rm", "-q", "--cached", "tracked.env"]).await;
        f.write(".gitignore", "*.env\nmodules/\n");
        f.write("sub/.gitignore", "");
        f.write("tracked.env", "the owner's\n");
        f.write("run.log", "no longer ignored\n");
        f.write("made.txt", "made\n");
        let changes = f.back_to(&before).await;
        let mut paths: Vec<_> = changes.iter().map(|it| it.path.as_str()).collect();
        paths.sort_unstable();
        assert_eq!(paths, [".gitignore", "made.txt", "sub/.gitignore"]);
        f.points.put(&changes).await.unwrap();
        assert_eq!(f.read(".gitignore").unwrap(), "*.log\n");
        let back: Vec<Change> = changes.into_iter().map(Change::back).collect();
        assert_eq!(f.points.unseen(&back).await.unwrap(), HashSet::new());
        f.points.put(&back).await.unwrap();
        assert_eq!(f.read("tracked.env").unwrap(), "the owner's\n");
        assert_eq!(f.read("modules/m.js").unwrap(), "m\n");
        assert_eq!(f.read("run.log").unwrap(), "no longer ignored\n");
        assert_eq!(f.read("sub/own/o.txt").unwrap(), "o\n");
        assert_eq!(f.read("made.txt").unwrap(), "made\n");
    }

    #[tokio::test]
    async fn a_folder_with_ignored_files_in_a_files_place_stops_it() {
        let f = Folder::new().await;
        let before = f.points.take().await.unwrap();
        std::fs::remove_file(f.path("kept.txt")).unwrap();
        f.write("kept.txt/in.log", "ignored\n");
        f.write("src/a.txt", "two\n");
        let changes = f.back_to(&before).await;
        f.points.put(&changes).await.unwrap_err();
        assert_eq!(f.read("kept.txt/in.log").unwrap(), "ignored\n");
        assert_eq!(f.read("src/a.txt").unwrap(), "two\n");
    }

    #[tokio::test]
    async fn a_file_keeps_how_its_lines_end() {
        let f = Folder::new().await;
        f.git(&["config", "core.autocrlf", "true"]).await;
        f.write("run.sh", "one\n");
        f.write("win.txt", "one\r\n");
        let before = f.points.take().await.unwrap();
        f.write("run.sh", "two\n");
        f.write("win.txt", "two\r\n");
        let changes = f.back_to(&before).await;
        f.points.put(&changes).await.unwrap();
        let raw = |name: &str| std::fs::read_to_string(f.path(name)).unwrap();
        assert_eq!(
            (raw("run.sh"), raw("win.txt")),
            ("one\n".into(), "one\r\n".into())
        );
    }
}
