//! A session's work in progress, packed in one repository and landed in another, over real git
//! in temp folders.

#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

mod leftovers;
mod meanwhile;
mod owner;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use feresa_core::meanwhile::{Moment, cut_off, meanwhile};
use feresa_core::moves::work::{
    Landed, Landing, LandingPlace, Undone, Work, WorkUndo, clear_locks, install, install_recording,
    pack, refuse_reason, saved_as, set_up_project, tips, undo,
};
use feresa_protocol::SessionId;

fn git_output(folder: &Path, args: &[&str]) -> Output {
    let mut command = Command::new("git");
    command
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(["-c", "protocol.file.allow=always"])
        .args(["-c", "core.longpaths=true"])
        .args(args)
        .current_dir(folder)
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    command.output().unwrap()
}

fn git(folder: &Path, args: &[&str]) -> String {
    let output = git_output(folder, args);
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .trim_end()
        .to_owned()
}

/// The machine's own git settings must not decide a test, and the code under test reads them.
fn settle_config(repo: &Path, autocrlf: &str) {
    git(repo, &["config", "core.autocrlf", autocrlf]);
    git(repo, &["config", "core.excludesFile", ""]);
}

fn write(folder: &Path, path: &str, bytes: impl AsRef<[u8]>) {
    let file = folder.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, bytes).unwrap();
}

fn commit_all(folder: &Path, message: &str) {
    git(folder, &["add", "-A"]);
    git(folder, &["commit", "-q", "-m", message]);
}

fn status(folder: &Path) -> Vec<String> {
    let mut lines: Vec<_> = git(
        folder,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )
    .split('\0')
    .map(str::to_owned)
    .collect();
    lines.sort();
    lines
}

/// Every file with its bytes, git's own aside.
fn files(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, folder: &Path, into: &mut BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            if entry.file_name() == ".git" {
                continue;
            }
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                walk(root, &path, into);
            } else {
                let name = path.strip_prefix(root).unwrap().to_string_lossy();
                into.insert(name.replace('\\', "/"), std::fs::read(&path).unwrap());
            }
        }
    }
    let mut found = BTreeMap::new();
    walk(folder, folder, &mut found);
    found
}

/// Everything of a repository the owner would miss: refs, worktrees, files, index.
fn snapshot(repo: &Path) -> (String, String, BTreeMap<String, Vec<u8>>, Vec<u8>, String) {
    (
        git(repo, &["for-each-ref"]),
        git(repo, &["worktree", "list", "--porcelain"]),
        files(repo.parent().unwrap()),
        std::fs::read(repo.join(".git/index")).unwrap_or_default(),
        std::fs::read_to_string(repo.join(".git/config")).unwrap(),
    )
}

struct Devices {
    dir: feresa_testing::TempDir,
    pc: PathBuf,
    laptop: PathBuf,
}

const S1: &str = "0197-s1";

/// `core.autocrlf`, as git comes and as it is usually installed on Windows.
const LINE_ENDS: [&str; 2] = ["false", "true"];

impl Devices {
    /// One project on both, `main` checked out in each.
    fn new() -> Self {
        Self::set("false")
    }

    fn set(autocrlf: &str) -> Self {
        let fill = |repo: &Path| write(repo, "readme.md", "hello\n");
        Self::with(fill, autocrlf, autocrlf)
    }

    fn with(fill: impl Fn(&Path), pc_autocrlf: &str, laptop_autocrlf: &str) -> Self {
        let dir = feresa_testing::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let (pc, laptop) = (root.join("pc/app"), root.join("laptop/app"));
        std::fs::create_dir_all(&pc).unwrap();
        std::fs::create_dir_all(laptop.parent().unwrap()).unwrap();
        git(&pc, &["init", "-q", "--initial-branch=main"]);
        settle_config(&pc, pc_autocrlf);
        fill(&pc);
        commit_all(&pc, "first");
        git(
            &root,
            &[
                "-c",
                &format!("core.autocrlf={laptop_autocrlf}"),
                "clone",
                "-q",
                pc.to_str().unwrap(),
                laptop.to_str().unwrap(),
            ],
        );
        git(&laptop, &["remote", "remove", "origin"]);
        settle_config(&laptop, laptop_autocrlf);
        Self { dir, pc, laptop }
    }

    fn worktree(&self, branch: &str) -> PathBuf {
        let folder = self
            .pc
            .parent()
            .unwrap()
            .join(".feresa-worktrees/app")
            .join(branch);
        git(
            &self.pc,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                branch,
                folder.to_str().unwrap(),
            ],
        );
        folder
    }

    fn bundle(&self) -> PathBuf {
        self.dir.path().join("work.bundle")
    }

    async fn send(&self, from: &Path, to: &Path) -> Work {
        let known = tips(to).await.unwrap();
        pack(from, &SessionId(S1.into()), &known, false, &self.bundle())
            .await
            .unwrap()
    }

    async fn land(&self, work: &Work, repo: &Path, place: LandingPlace) -> anyhow::Result<Landed> {
        let to = Landing {
            repo: repo.to_path_buf(),
            place,
        };
        install(&self.bundle(), work, to).await
    }

    async fn move_new(&self, from: &Path, branch: &str) -> (Work, Landed) {
        let work = self.send(from, &self.laptop).await;
        let landed = self.land(&work, &self.laptop, new(branch)).await.unwrap();
        (work, landed)
    }
}

fn new(branch: &str) -> LandingPlace {
    LandingPlace::New {
        branch: branch.into(),
    }
}

fn back(folder: &Path, last: &Work) -> LandingPlace {
    LandingPlace::Back {
        folder: folder.to_path_buf(),
        last: last.clone(),
    }
}

fn same_state(a: &Path, b: &Path) {
    assert_eq!(status(a), status(b));
    assert_eq!(files(a), files(b));
    assert_eq!(
        git(a, &["rev-parse", "HEAD"]),
        git(b, &["rev-parse", "HEAD"])
    );
    assert_eq!(git(a, &["ls-files", "-s"]), git(b, &["ls-files", "-s"]));
}

fn every_state(folder: &Path) {
    write(folder, "unpushed.txt", "committed here\n");
    commit_all(folder, "unpushed");
    write(folder, "staged.txt", "staged\n");
    git(folder, &["add", "staged.txt"]);
    write(folder, "both.txt", "staged version\n");
    git(folder, &["add", "both.txt"]);
    write(folder, "both.txt", "changed after staging\n");
    std::fs::remove_file(folder.join("gone.txt")).unwrap();
    git(folder, &["rm", "-q", "gone-staged.txt"]);
    git(folder, &["mv", "old-name.txt", "new-name.txt"]);
    write(folder, "changed.txt", "changed\n");
    write(folder, "new.txt", "new\n");
    write(folder, "sub/deep/new.bin", [0u8, 255, 13, 10, 0, 10]);
    write(folder, "run.sh", "#!/bin/sh\n");
    git(folder, &["add", "run.sh"]);
    git(folder, &["update-index", "--chmod=+x", "run.sh"]);
}

fn starting_files(repo: &Path) {
    for name in ["gone.txt", "gone-staged.txt", "old-name.txt", "changed.txt"] {
        write(repo, name, format!("this is {name}\n").repeat(5));
    }
}

#[tokio::test]
async fn every_state_arrives_as_it_was() {
    let devices = Devices::with(starting_files, "false", "false");
    let session = devices.worktree("issue-1");
    every_state(&session);
    let (work, landed) = devices.move_new(&session, "issue-1").await;
    assert_eq!(
        (landed.branch.as_str(), landed.made_branch),
        ("issue-1", true)
    );
    assert_eq!(work.branch, "issue-1");
    same_state(&session, &landed.folder);
    let said = git(&landed.folder, &["status", "--porcelain=v1"]);
    for line in ["A  staged.txt", "AM both.txt", " D gone.txt", "?? new.txt"] {
        assert!(said.lines().any(|l| l == line), "{line} is not in {said}");
    }
    assert!(git(&landed.folder, &["ls-files", "-s", "run.sh"]).starts_with("100755"));
    assert!(landed.folder.ends_with(".feresa-worktrees/app/issue-1"));
}

#[tokio::test]
async fn no_hook_runs_on_the_way_there_and_back() {
    let devices = Devices::with(starting_files, "false", "false");
    let session = devices.worktree("topic");
    let log = devices.dir.path().join("ran");
    let to = log.to_str().unwrap().replace('\\', "/");
    let hooks_there = ["post-index-change", "reference-transaction"];
    for repo in [&devices.pc, &devices.laptop] {
        // The machine's own settings can name another folder, and the code under test reads them.
        let folder = repo.join(".git/hooks");
        let folder = folder.to_str().unwrap();
        git(repo, &["config", "core.hooksPath", folder]);
        for name in hooks_there {
            let hook = format!("#!/bin/sh\necho {name} >> '{to}'\n");
            write(repo, &format!(".git/hooks/{name}"), hook);
            #[cfg(unix)]
            std::fs::set_permissions(
                repo.join(".git/hooks").join(name),
                std::os::unix::fs::PermissionsExt::from_mode(0o755),
            )
            .unwrap();
        }
    }
    // Those that ran since the last time.
    let hooks = || {
        let lines = std::fs::read_to_string(&log).unwrap_or_default();
        let _ = std::fs::remove_file(&log);
        lines
    };
    let they_work = |folder: &Path| {
        let ran = hooks();
        for name in hooks_there {
            assert!(ran.contains(name), "{name} in {}", folder.display());
        }
    };
    every_state(&session);
    they_work(&session);

    let (last, landed) = devices.move_new(&session, "topic").await;
    assert_eq!(hooks(), "", "there");
    write(&landed.folder, "there.txt", "there\n");
    commit_all(&landed.folder, "there");
    they_work(&landed.folder);

    let work = devices.send(&landed.folder, &devices.pc).await;
    let mut record = None;
    let to = Landing {
        repo: devices.pc.clone(),
        place: back(&session, &last),
    };
    let keep = |undo: &WorkUndo| {
        record = Some(undo.clone());
        Ok(())
    };
    let home = install_recording(&devices.bundle(), &work, to, keep).await;
    assert_eq!(home.unwrap().folder, session);
    assert_eq!(hooks(), "", "back");
    undo(&record.unwrap()).await.unwrap();
    assert_eq!(hooks(), "", "undone");
}

#[tokio::test]
async fn the_source_is_untouched() {
    let devices = Devices::with(starting_files, "false", "false");
    every_state(&devices.pc);
    let index = devices.pc.join(".git/index");
    let before = (
        std::fs::read(&index).unwrap(),
        git(&devices.pc, &["rev-parse", "HEAD", "main"]),
        files(&devices.pc),
        git(&devices.pc, &["stash", "list"]),
    );
    devices.send(&devices.pc, &devices.laptop).await;
    let after = (
        std::fs::read(&index).unwrap(),
        git(&devices.pc, &["rev-parse", "HEAD", "main"]),
        files(&devices.pc),
        git(&devices.pc, &["stash", "list"]),
    );
    assert!(before == after);
    assert_eq!(
        git(&devices.pc, &["for-each-ref", "--format=%(refname)"]),
        format!("refs/feresa/move/{S1}\nrefs/heads/main")
    );
}

#[tokio::test]
async fn a_change_gits_stat_cache_hides_arrives() {
    let devices = Devices::with(|repo| write(repo, "a.txt", "aaaa\n"), "false", "false");
    let earlier = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let write_at_that_time = |text: &str| {
        write(&devices.pc, "a.txt", text);
        let file = std::fs::File::options()
            .write(true)
            .open(devices.pc.join("a.txt"))
            .unwrap();
        file.set_modified(earlier).unwrap();
    };
    write_at_that_time("aaaa\n");
    git(&devices.pc, &["update-index", "--refresh"]);
    write_at_that_time("bbbb\n");
    assert_eq!(status(&devices.pc), [""], "git itself sees the change");
    let (_, landed) = devices.move_new(&devices.pc, "main-from-pc").await;
    assert_eq!(
        std::fs::read(landed.folder.join("a.txt")).unwrap(),
        b"bbbb\n"
    );
    assert_eq!(status(&landed.folder), ["", " M a.txt"]);
}

#[tokio::test]
async fn files_marked_to_be_left_out_of_git_arrive_marked() {
    let devices = Devices::with(
        |repo| {
            write(repo, ".gitignore", "*.log\n");
            write(repo, "local.json", "{}\n");
            write(repo, "quiet.json", "{}\n");
            write(repo, "absent.json", "{}\n");
        },
        "false",
        "false",
    );
    let pc = &devices.pc;
    write(pc, "planned.txt", "planned\n");
    write(pc, "forced.log", "forced\n");
    git(pc, &["add", "-N", "planned.txt"]);
    git(pc, &["add", "-N", "-f", "forced.log"]);
    write(pc, "local.json", "{\"mine\":1}\n");
    write(pc, "quiet.json", "{\"mine\":2}\n");
    git(
        pc,
        &[
            "update-index",
            "--skip-worktree",
            "local.json",
            "absent.json",
        ],
    );
    git(pc, &["update-index", "--assume-unchanged", "quiet.json"]);
    std::fs::remove_file(pc.join("absent.json")).unwrap();

    let (_, landed) = devices.move_new(pc, "main-from-pc").await;
    let there = &landed.folder;
    assert_eq!(status(there), ["", " A forced.log", " A planned.txt"]);
    assert_eq!(status(there), status(pc));
    for name in ["local.json", "quiet.json", "forced.log", "planned.txt"] {
        assert_eq!(
            std::fs::read(there.join(name)).unwrap(),
            std::fs::read(pc.join(name)).unwrap()
        );
    }
    assert_eq!(std::fs::read(there.join("absent.json")).unwrap(), b"{}\n");
}

#[tokio::test]
async fn a_committed_empty_file_is_not_taken_for_an_announced_one() {
    let devices = Devices::with(|repo| write(repo, "kept/.gitkeep", ""), "false", "false");
    let pc = &devices.pc;
    write(pc, "planned.txt", "");
    git(pc, &["add", "-N", "planned.txt"]);
    let (_, landed) = devices.move_new(pc, "main-from-pc").await;
    assert_eq!(status(&landed.folder), ["", " A planned.txt"]);
    same_state(pc, &landed.folder);
}

#[tokio::test]
async fn a_whole_project_with_a_branch_whose_commit_is_lost_is_not_sent() {
    let devices = Devices::new();
    let pc = &devices.pc;
    let lost = format!("{}\n", "1".repeat(40));
    std::fs::write(pc.join(".git/refs/heads/lost"), lost).unwrap();
    let session = SessionId(S1.into());
    let sent = pack(pc, &session, &[], true, &devices.bundle()).await;
    assert!(sent.is_err());
}

#[tokio::test]
async fn a_sparse_checkout_and_a_link_kept_as_a_file_arrive_whole() {
    let devices = Devices::with(
        |repo| {
            write(repo, "in/a.txt", "a\n");
            write(repo, "out/b.txt", "b\n");
            write(repo, "in/target.txt", "in/a.txt");
            let id = git(repo, &["hash-object", "-w", "in/target.txt"]);
            git(repo, &["config", "core.symlinks", "false"]);
            write(repo, "in/link", "in/a.txt");
            let entry = format!("120000,{id},in/link");
            git(repo, &["update-index", "--add", "--cacheinfo", &entry]);
        },
        "false",
        "false",
    );
    git(&devices.laptop, &["config", "core.symlinks", "false"]);
    git(&devices.laptop, &["sparse-checkout", "set", "in"]);
    let (pc, laptop) = (&devices.pc, &devices.laptop);
    git(pc, &["sparse-checkout", "set", "in"]);
    write(pc, "in/a.txt", "changed\n");
    assert!(!pc.join("out/b.txt").exists());
    let (work, landed) = devices.move_new(pc, "main-from-pc").await;
    assert_eq!(status(&landed.folder), ["", " M in/a.txt"]);
    assert_eq!(
        std::fs::read(landed.folder.join("out/b.txt")).unwrap(),
        b"b\n"
    );
    let link = git(&landed.folder, &["ls-files", "-s", "in/link"]);
    assert!(link.starts_with("120000"), "{link}");
    assert!(saved_as(pc, &work).await.unwrap());
    assert_eq!(status(laptop), [""]);
}

#[tokio::test]
async fn odd_names_and_long_paths_arrive() {
    let devices = Devices::new();
    let session = devices.worktree("odd");
    let deep = format!("{}/end.txt", ["a-folder-with-a-long-name"; 12].join("/"));
    let names = [
        "with space.txt",
        " leading.txt",
        "ünï cödé 文件.txt",
        "-dash.txt",
        "[glob]",
        "#hash.txt",
        "it's.txt",
        deep.as_str(),
    ];
    for name in names {
        write(&session, name, name);
    }
    git(&session, &["add", "-N", "--", "[glob]"]);
    let (_, landed) = devices.move_new(&session, "odd").await;
    assert!(landed.folder.join(&deep).to_string_lossy().len() > 260);
    assert_eq!(files(&session), files(&landed.folder));
    assert_eq!(status(&session), status(&landed.folder));
    // Without this git there would take the long path for a deleted file.
    assert_eq!(
        git(&devices.laptop, &["config", "--local", "core.longpaths"]),
        "true"
    );
    undo(&landed.undo).await.unwrap();
    assert!(!landed.folder.exists());
    let left = git_output(&devices.laptop, &["config", "--local", "core.longpaths"]);
    assert_eq!(left.status.code(), Some(1));
}

#[tokio::test]
async fn different_autocrlf_keeps_the_bytes() {
    for (pc_setting, laptop_setting) in [("true", "false"), ("false", "true"), ("true", "true")] {
        let devices = Devices::with(
            |repo| {
                write(repo, "clean.txt", "one\ntwo\n");
                write(repo, "changed.txt", "one\ntwo\n");
                write(
                    repo,
                    ".gitattributes",
                    "*.bat text eol=crlf\n*.sh text eol=lf\n",
                );
                write(repo, "go.bat", "echo\r\n");
                write(repo, "go.sh", "echo\n");
            },
            pc_setting,
            laptop_setting,
        );
        let session = devices.worktree("eol");
        write(&session, "changed.txt", "one\r\ntwo\r\nthree\n");
        write(&session, "new-crlf.txt", "a\r\nb\r\n");
        write(&session, "new-lf.txt", "a\nb\n");
        write(&session, "staged.txt", "s\r\nt\r\n");
        git(&session, &["add", "staged.txt"]);

        let (_, landed) = devices.move_new(&session, "eol").await;
        let why = format!("from {pc_setting} to {laptop_setting}");
        assert_eq!(status(&session), status(&landed.folder), "{why}");
        let (mut here, mut there) = (files(&session), files(&landed.folder));
        if pc_setting == "true" && laptop_setting == "false" {
            // Nothing unstaged in these on the PC, where git keeps them with Windows line ends.
            // Those bytes would count as a change here, so they are checked out by this
            // repository's own setting.
            for name in ["clean.txt", "staged.txt", ".gitattributes"] {
                let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
                let (pc, laptop) = (here.remove(name).unwrap(), there.remove(name).unwrap());
                assert_eq!(text(pc), text(laptop).replace('\n', "\r\n"), "{name}");
            }
        }
        assert_eq!(here, there, "{why}");
    }
}

/// Both have the same `origin`; `topic` is pushed from the PC, then has a commit `origin` lacks
/// and lacks one `origin` has. The laptop has not fetched since `topic` was made.
fn pushed_topic() -> (Devices, PathBuf) {
    let devices = Devices::new();
    let origin = devices.dir.path().join("origin.git");
    let url = origin.to_str().unwrap();
    git(devices.dir.path(), &["init", "-q", "--bare", url]);
    git(&devices.pc, &["remote", "add", "origin", url]);
    git(&devices.laptop, &["remote", "add", "origin", url]);
    let session = devices.worktree("topic");
    git(&session, &["push", "-q", "-u", "origin", "topic"]);
    push_from_elsewhere(&devices, "elsewhere.txt");
    git(&session, &["fetch", "-q"]);
    write(&session, "here.txt", "here\n");
    commit_all(&session, "here");
    (devices, session)
}

/// A commit on `origin`'s `topic` that neither device has.
fn push_from_elsewhere(devices: &Devices, file: &str) {
    let other = devices.dir.path().join(format!("other-{file}"));
    let origin = devices.dir.path().join("origin.git");
    let args = ["clone", "-q", "-b", "topic", origin.to_str().unwrap()];
    git(
        devices.dir.path(),
        &[&args[..], &[other.to_str().unwrap()]].concat(),
    );
    write(&other, file, "elsewhere\n");
    commit_all(&other, "elsewhere");
    git(&other, &["push", "-q", "origin", "topic"]);
}

/// `git status -sb`'s first line: the branch, what it follows, ahead and behind.
fn standing(folder: &Path) -> String {
    let said = git(folder, &["status", "-sb"]);
    said.lines().next().unwrap().to_owned()
}

#[tokio::test]
async fn a_pushed_branch_arrives_with_its_upstream() {
    let (devices, session) = pushed_topic();
    let laptop = &devices.laptop;
    assert_eq!(
        standing(&session),
        "## topic...origin/topic [ahead 1, behind 1]"
    );
    let (_, landed) = devices.move_new(&session, "topic").await;
    assert_eq!(standing(&landed.folder), standing(&session));
    let topic = "refs/remotes/origin/topic";
    let there = git(&session, &["rev-parse", topic]);
    assert_eq!(git(laptop, &["rev-parse", topic]), there);
    undo(&landed.undo).await.unwrap();

    // A number changes the branch's name, not what it follows. An older `origin/topic` moves on.
    git(laptop, &["update-ref", topic, "main"]);
    git(laptop, &["switch", "-q", "-c", "topic"]);
    let (_, landed) = devices.move_new(&session, "topic").await;
    assert_eq!(
        standing(&landed.folder),
        "## topic-2...origin/topic [ahead 1, behind 1]"
    );
    assert_eq!(git(laptop, &["rev-parse", topic]), there);
    assert_eq!(standing(laptop), "## topic");
    undo(&landed.undo).await.unwrap();

    // Gone from `origin` since, it is gone there too.
    git(&session, &["update-ref", "-d", topic]);
    git(laptop, &["update-ref", "-d", topic]);
    let (_, landed) = devices.move_new(&session, "other").await;
    assert_eq!(standing(&landed.folder), "## other...origin/topic [gone]");
}

#[tokio::test]
async fn a_remote_branch_in_the_way_does_not_stop_the_landing() {
    let (devices, session) = pushed_topic();
    git(
        &devices.laptop,
        &["update-ref", "refs/remotes/origin/topic/old", "main"],
    );
    let work = devices.send(&session, &devices.laptop).await;
    let before = snapshot(&devices.laptop);
    let landed = devices
        .land(&work, &devices.laptop, new("topic"))
        .await
        .unwrap();
    assert_eq!(standing(&landed.folder), "## topic...origin/topic [gone]");
    undo(&landed.undo).await.unwrap();
    assert!(before == snapshot(&devices.laptop));
}

#[tokio::test]
async fn an_unpushed_branch_gets_none() {
    let (devices, _) = pushed_topic();
    let session = devices.worktree("private");
    let before = snapshot(&devices.laptop);
    let (_, landed) = devices.move_new(&session, "private").await;
    assert_eq!(standing(&landed.folder), "## private");
    undo(&landed.undo).await.unwrap();

    // Following a branch that is not on `origin` counts as none.
    git(&session, &["branch", "-q", "--set-upstream-to=main"]);
    let (_, landed) = devices.move_new(&session, "private").await;
    assert_eq!(standing(&landed.folder), "## private");
    undo(&landed.undo).await.unwrap();
    assert!(before == snapshot(&devices.laptop));

    // Nor is there anything to follow on a device without an `origin`.
    git(&devices.pc, &["push", "-q", "-u", "origin", "private"]);
    git(&devices.laptop, &["remote", "remove", "origin"]);
    let (_, landed) = devices.move_new(&session, "private").await;
    let set = git_output(
        &devices.laptop,
        &[
            "config",
            "--get-regexp",
            r"^branch\.private\.(remote|merge)",
        ],
    );
    assert_eq!(set.status.code(), Some(1));
    assert_eq!(standing(&landed.folder), "## private");
}

#[tokio::test]
async fn undo_takes_the_upstream_back() {
    let (devices, session) = pushed_topic();
    let laptop = &devices.laptop;
    let topic = "refs/remotes/origin/topic";
    let work = devices.send(&session, laptop).await;
    let before = snapshot(laptop);
    let landed = devices.land(&work, laptop, new("topic")).await.unwrap();
    undo(&saved(&landed.undo)).await.unwrap();
    assert!(before == snapshot(laptop));

    // An older `origin/topic` and a branch that followed another one.
    git(laptop, &["update-ref", topic, "main"]);
    git(laptop, &["update-ref", "refs/remotes/origin/main", "main"]);
    git(laptop, &["branch", "-q", "topic", "main"]);
    git(
        laptop,
        &["branch", "-q", "--set-upstream-to=origin/main", "topic"],
    );
    let before = snapshot(laptop);
    let landed = devices.land(&work, laptop, new("topic")).await.unwrap();
    assert!(!landed.made_branch);
    assert_eq!(standing(&landed.folder), standing(&session));
    undo(&landed.undo).await.unwrap();
    assert!(before == snapshot(laptop));

    // A fetch and a setting of the owner's since the landing stay.
    let landed = devices.land(&work, laptop, new("topic")).await.unwrap();
    push_from_elsewhere(&devices, "newer.txt");
    git(laptop, &["fetch", "-q", "origin", "topic"]);
    git(
        laptop,
        &["config", "branch.topic.merge", "refs/heads/theirs"],
    );
    let newer = git(laptop, &["rev-parse", topic]);
    assert_ne!(newer, git(&session, &["rev-parse", topic]));
    undo(&landed.undo).await.unwrap();
    assert_eq!(git(laptop, &["rev-parse", topic]), newer);
    assert_eq!(
        git(laptop, &["config", "branch.topic.merge"]),
        "refs/heads/theirs"
    );
    assert_eq!(
        git(laptop, &["rev-parse", "topic"]),
        git(laptop, &["rev-parse", "main"])
    );
}

#[tokio::test]
async fn an_upstream_made_there_comes_back_and_undo_takes_it_away() {
    let (devices, _) = pushed_topic();
    let session = devices.worktree("fresh");
    let (last, landed) = devices.move_new(&session, "fresh").await;
    git(&landed.folder, &["push", "-q", "-u", "origin", "fresh"]);
    let work = devices.send(&landed.folder, &devices.pc).await;
    let refs = || {
        (
            git(&devices.pc, &["for-each-ref"]),
            std::fs::read_to_string(devices.pc.join(".git/config")).unwrap(),
        )
    };
    let before = refs();
    // Only the upstream is new, so nothing else tells the first record that anything landed.
    let mut record = None;
    let to = Landing {
        repo: devices.pc.clone(),
        place: back(&session, &last),
    };
    let keep = |undo: &WorkUndo| {
        record = Some(undo.clone());
        Ok(())
    };
    let home = install_recording(&devices.bundle(), &work, to, keep)
        .await
        .unwrap();
    assert_eq!(home.folder, session);
    assert_eq!(standing(&session), "## fresh...origin/fresh");
    undo(&record.unwrap()).await.unwrap();
    assert_eq!(refs(), before);
    assert_eq!(standing(&session), "## fresh");
}

#[tokio::test]
async fn a_newer_remote_branch_there_stays() {
    let (devices, session) = pushed_topic();
    push_from_elsewhere(&devices, "newer.txt");
    git(&devices.laptop, &["fetch", "-q"]);
    let topic = "refs/remotes/origin/topic";
    let newer = git(&devices.laptop, &["rev-parse", topic]);
    assert_ne!(newer, git(&session, &["rev-parse", topic]));
    let work = devices.send(&session, &devices.laptop).await;
    let before = snapshot(&devices.laptop);
    let landed = devices
        .land(&work, &devices.laptop, new("topic"))
        .await
        .unwrap();
    assert_eq!(git(&devices.laptop, &["rev-parse", topic]), newer);
    assert_eq!(
        standing(&landed.folder),
        "## topic...origin/topic [ahead 1, behind 2]"
    );
    undo(&landed.undo).await.unwrap();
    assert!(before == snapshot(&devices.laptop));
}

#[tokio::test]
async fn a_missing_project_is_set_up_whole() {
    let devices = Devices::new();
    let pc = &devices.pc;
    git(pc, &["tag", "v1"]);
    git(pc, &["tag", "-a", "v2", "-m", "two"]);
    git(pc, &["branch", "other"]);
    git(pc, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(pc, &["update-ref", "refs/remotes/origin/topic", "HEAD"]);
    git(
        pc,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    write(pc, "readme.md", "stashed\n");
    git(pc, &["stash", "-q"]);
    let session = devices.worktree("issue-2");
    write(&session, "unsaved.txt", "unsaved\n");

    let work = pack(
        &session,
        &SessionId(S1.into()),
        &[],
        true,
        &devices.bundle(),
    )
    .await
    .unwrap();
    assert_eq!(work.base.as_deref(), Some("origin/main"));
    let project = devices.dir.path().join("new/place/app");
    let origin = "https://github.com/acme/app.git";
    set_up_project(
        &devices.bundle(),
        &project,
        Some(origin),
        Some("main"),
        None,
    )
    .await
    .unwrap();
    settle_config(&project, "true");
    assert_eq!(
        git(&project, &["for-each-ref", "--format=%(refname)"])
            .lines()
            .collect::<Vec<_>>(),
        [
            "refs/heads/issue-2",
            "refs/heads/main",
            "refs/heads/other",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
            "refs/remotes/origin/topic",
            "refs/tags/v1",
            "refs/tags/v2",
        ]
    );
    assert_eq!(git(&project, &["remote", "get-url", "origin"]), origin);
    assert_eq!(
        git(&project, &["symbolic-ref", "refs/remotes/origin/HEAD"]),
        "refs/remotes/origin/main"
    );
    assert_eq!(git(&project, &["symbolic-ref", "--short", "HEAD"]), "main");
    assert_eq!(
        git(&project, &["rev-parse", "--abbrev-ref", "main@{u}"]),
        "origin/main"
    );
    assert_eq!(git(&project, &["status", "--porcelain"]), "");
    assert_eq!(git(&project, &["stash", "list"]), "");
    git(&project, &["fsck", "--connectivity-only"]);

    let landed = devices.land(&work, &project, new("issue-2")).await.unwrap();
    assert_eq!(
        (landed.branch.as_str(), landed.made_branch),
        ("issue-2", false)
    );
    assert_eq!(status(&session), status(&landed.folder));
}

#[tokio::test]
async fn a_project_is_never_set_up_over_something() {
    let devices = Devices::new();
    pack(
        &devices.pc,
        &SessionId(S1.into()),
        &[],
        true,
        &devices.bundle(),
    )
    .await
    .unwrap();
    let taken = devices.dir.path().join("taken");
    write(&taken, "mine.txt", "mine");
    assert!(
        set_up_project(&devices.bundle(), &taken, None, None, None)
            .await
            .is_err()
    );
    assert_eq!(files(&taken).len(), 1);

    let option = devices.dir.path().join("option");
    for (origin, branch) in [(Some("--unset"), None), (None, Some("--all"))] {
        let made = set_up_project(&devices.bundle(), &option, origin, branch, None).await;
        assert!(made.is_err());
        assert!(!option.exists());
    }

    let broken = devices.dir.path().join("broken.bundle");
    std::fs::write(&broken, "not a bundle").unwrap();
    let folder = devices.dir.path().join("fresh/app");
    assert!(
        set_up_project(&broken, &folder, None, None, None)
            .await
            .is_err()
    );
    assert!(!folder.exists());
    std::fs::create_dir_all(&folder).unwrap();
    assert!(
        set_up_project(&broken, &folder, None, None, None)
            .await
            .is_err()
    );
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
}

#[tokio::test]
async fn a_taken_or_diverged_branch_gets_a_number() {
    let devices = Devices::new();
    let session = devices.worktree("topic");
    write(&session, "a.txt", "a\n");
    commit_all(&session, "here");
    let laptop = &devices.laptop;

    // Diverged.
    git(laptop, &["switch", "-q", "-c", "topic"]);
    write(laptop, "b.txt", "b\n");
    commit_all(laptop, "there");
    git(laptop, &["switch", "-q", "main"]);
    let theirs = git(laptop, &["rev-parse", "topic"]);
    let (_, landed) = devices.move_new(&session, "topic").await;
    assert_eq!(
        (landed.branch.as_str(), landed.made_branch),
        ("topic-2", true)
    );
    assert_eq!(git(laptop, &["rev-parse", "topic"]), theirs);
    undo(&landed.undo).await.unwrap();

    // Behind, but checked out.
    git(laptop, &["switch", "-q", "topic"]);
    git(laptop, &["reset", "-q", "--hard", "main"]);
    let (_, landed) = devices.move_new(&session, "topic").await;
    assert_eq!(landed.branch, "topic-2");
    undo(&landed.undo).await.unwrap();

    // Behind, and held by a rebase that has detached HEAD.
    git(laptop, &["switch", "-q", "--detach"]);
    std::fs::create_dir(laptop.join(".git/rebase-merge")).unwrap();
    let (_, landed) = devices.move_new(&session, "topic").await;
    assert_eq!(landed.branch, "topic-2");
    undo(&landed.undo).await.unwrap();
    std::fs::remove_dir(laptop.join(".git/rebase-merge")).unwrap();

    // Ahead: the owner's newer commits stay on their branch.
    git(
        laptop,
        &["fetch", "-q", devices.pc.to_str().unwrap(), "topic"],
    );
    git(laptop, &["update-ref", "refs/heads/topic", "FETCH_HEAD"]);
    git(laptop, &["switch", "-q", "topic"]);
    write(laptop, "c.txt", "c\n");
    commit_all(laptop, "further");
    git(laptop, &["switch", "-q", "main"]);
    let (_, landed) = devices.move_new(&session, "topic").await;
    assert_eq!(landed.branch, "topic-2");
    undo(&landed.undo).await.unwrap();

    // Another case, which Windows takes for the same branch.
    let theirs = git(laptop, &["rev-parse", "topic"]);
    git(laptop, &["branch", "-q", "-D", "topic"]);
    git(laptop, &["branch", "Topic", &theirs]);
    git(laptop, &["pack-refs", "--all"]);
    let (_, landed) = devices.move_new(&session, "topic").await;
    assert_eq!(landed.branch, "topic-2");
    assert_eq!(git(laptop, &["rev-parse", "Topic"]), theirs);
}

#[tokio::test]
async fn a_branch_behind_is_fast_forwarded() {
    let devices = Devices::new();
    git(&devices.laptop, &["branch", "topic"]);
    let session = devices.worktree("topic");
    write(&session, "a.txt", "a\n");
    commit_all(&session, "more");
    write(&session, "b.txt", "b\n");
    let (work, landed) = devices.move_new(&session, "topic").await;
    assert_eq!(
        (landed.branch.as_str(), landed.made_branch),
        ("topic", false)
    );
    assert_eq!(git(&devices.laptop, &["rev-parse", "topic"]), work.head);
    same_state(&session, &landed.folder);
}

#[tokio::test]
async fn a_folder_session_lands_on_main_from_pc() {
    let devices = Devices::new();
    write(&devices.pc, "loose.txt", "loose\n");
    let before = files(&devices.laptop);
    let (work, landed) = devices.move_new(&devices.pc, "main-from-pc").await;
    assert_eq!(work.branch, "main");
    assert_eq!(
        (landed.branch.as_str(), landed.made_branch),
        ("main-from-pc", true)
    );
    same_state(&devices.pc, &landed.folder);
    assert_eq!(files(&devices.laptop), before);
    assert_eq!(status(&devices.laptop), [""]);

    // A name that is not the session's own is always a new branch, even where it could be
    // fast-forwarded.
    git(
        &devices.laptop,
        &[
            "worktree",
            "remove",
            "--force",
            landed.folder.to_str().unwrap(),
        ],
    );
    write(&devices.pc, "more.txt", "more\n");
    commit_all(&devices.pc, "more");
    let (_, again) = devices.move_new(&devices.pc, "main-from-pc").await;
    assert_eq!(again.branch, "main-from-pc-2");
}

/// Moves to the laptop, works there, and packs the way back.
async fn there_and_worked(devices: &Devices, session: &Path, branch: &str) -> (Work, Work, Landed) {
    let (last, landed) = devices.move_new(session, branch).await;
    write(&landed.folder, "readme.md", "worked on there\n");
    write(&landed.folder, "there.txt", "there\n");
    commit_all(&landed.folder, "there");
    write(&landed.folder, "there-unsaved.txt", "unsaved\n");
    std::fs::remove_file(landed.folder.join("here.txt")).unwrap();
    let work = devices.send(&landed.folder, &devices.pc).await;
    (last, work, landed)
}

#[tokio::test]
async fn moving_back_reuses_an_unchanged_place() {
    for autocrlf in LINE_ENDS {
        let devices = Devices::set(autocrlf);
        let session = devices.worktree("topic");
        write(&session, "here.txt", "here\n");
        let (last, work, there) = there_and_worked(&devices, &session, "topic").await;
        let landed = devices
            .land(&work, &devices.pc, back(&session, &last))
            .await
            .unwrap();
        assert_eq!(landed.folder, session);
        assert_eq!(
            (landed.branch.as_str(), landed.made_branch),
            ("topic", false)
        );
        same_state(&there.folder, &session);

        // The project folder itself, on the branch it was on.
        let devices = Devices::set(autocrlf);
        write(&devices.pc, "here.txt", "here\n");
        let (last, work, there) = there_and_worked(&devices, &devices.pc, "main-from-pc").await;
        let landed = devices
            .land(&work, &devices.pc, back(&devices.pc, &last))
            .await
            .unwrap();
        assert_eq!(landed.folder, devices.pc);
        assert_eq!(landed.branch, "main");
        same_state(&there.folder, &devices.pc);
    }
}

#[tokio::test]
async fn moving_back_to_a_changed_place_is_left_alone() {
    for autocrlf in LINE_ENDS {
        let devices = Devices::set(autocrlf);
        let session = devices.worktree("topic");
        write(&session, "here.txt", "here\n");
        let (last, work, there) = there_and_worked(&devices, &session, "topic").await;
        write(&session, "since.txt", "the owner worked here since\n");
        let before = (
            files(&session),
            status(&session),
            git(&session, &["rev-parse", "HEAD"]),
        );
        let landed = devices
            .land(&work, &devices.pc, back(&session, &last))
            .await
            .unwrap();
        assert_ne!(landed.folder, session);
        assert_eq!(
            (landed.branch.as_str(), landed.made_branch),
            ("topic-2", true)
        );
        same_state(&there.folder, &landed.folder);
        let after = (
            files(&session),
            status(&session),
            git(&session, &["rev-parse", "HEAD"]),
        );
        assert_eq!(before, after);
    }
}

#[tokio::test]
async fn an_ignored_file_in_the_way_is_left_alone() {
    let devices = Devices::with(
        |repo| {
            write(repo, "readme.md", "hello\n");
            write(repo, ".gitignore", "*.env\n");
        },
        "false",
        "false",
    );
    let session = devices.worktree("topic");
    write(&session, "here.txt", "here\n");
    write(&session, "my.env", "the owner's\n");
    let (last, landed) = devices.move_new(&session, "topic").await;
    write(&landed.folder, "my.env", "theirs\n");
    git(&landed.folder, &["add", "-f", "my.env"]);
    let work = devices.send(&landed.folder, &devices.pc).await;
    let home = devices
        .land(&work, &devices.pc, back(&session, &last))
        .await
        .unwrap();
    assert_ne!(home.folder, session);
    assert_eq!(
        std::fs::read(session.join("my.env")).unwrap(),
        b"the owner's\n"
    );
}

#[tokio::test]
async fn a_file_that_became_ignored_there_stays_here() {
    let devices = Devices::with(|repo| write(repo, "my.env", "here\n"), "false", "false");
    let session = devices.worktree("topic");
    let (last, landed) = devices.move_new(&session, "topic").await;
    git(&landed.folder, &["rm", "-q", "--cached", "my.env"]);
    write(&landed.folder, ".gitignore", "*.env\n");
    commit_all(&landed.folder, "ignore it");
    let work = devices.send(&landed.folder, &devices.pc).await;
    let home = devices
        .land(&work, &devices.pc, back(&session, &last))
        .await
        .unwrap();
    assert_eq!(home.folder, session);
    assert_eq!(std::fs::read(session.join("my.env")).unwrap(), b"here\n");
    assert_eq!(status(&session), [""]);
}

#[tokio::test]
async fn undo_restores_a_fast_forwarded_branch_and_an_old_worktree() {
    for autocrlf in LINE_ENDS {
        // A new worktree on a branch the laptop had.
        let devices = Devices::with(starting_files, autocrlf, autocrlf);
        git(&devices.laptop, &["branch", "topic"]);
        let session = devices.worktree("topic");
        every_state(&session);
        let work = devices.send(&session, &devices.laptop).await;
        let before = snapshot(&devices.laptop);
        let landed = devices
            .land(&work, &devices.laptop, new("topic"))
            .await
            .unwrap();
        assert!(!landed.made_branch);
        undo(&saved(&landed.undo)).await.unwrap();
        assert!(before == snapshot(&devices.laptop));
        assert!(
            !devices
                .laptop
                .parent()
                .unwrap()
                .join(".feresa-worktrees")
                .exists()
        );
        undo(&landed.undo).await.unwrap();
        assert!(before == snapshot(&devices.laptop));

        // A new branch goes again.
        let landed = devices
            .land(&work, &devices.laptop, new("fresh"))
            .await
            .unwrap();
        assert!(landed.made_branch);
        undo(&landed.undo).await.unwrap();
        assert!(before == snapshot(&devices.laptop));

        // An old worktree moved back into.
        let landed = devices
            .land(&work, &devices.laptop, new("topic"))
            .await
            .unwrap();
        std::fs::remove_file(landed.folder.join("changed.txt")).unwrap();
        write(&landed.folder, "both.txt", "worked on there\n");
        write(&landed.folder, "extra/there.txt", "there\n");
        git(&landed.folder, &["add", "-A"]);
        git(&landed.folder, &["commit", "-q", "-m", "there"]);
        write(&landed.folder, "loose.txt", "loose\n");
        let home = devices.send(&landed.folder, &devices.pc).await;
        let state = || {
            (
                files(&session),
                status(&session),
                git(&session, &["ls-files", "-s"]),
                git(&devices.pc, &["for-each-ref"]),
            )
        };
        let before = state();
        let landed = devices
            .land(&home, &devices.pc, back(&session, &work))
            .await
            .unwrap();
        assert_eq!(landed.folder, session);
        assert!(before != state());
        undo(&saved(&landed.undo)).await.unwrap();
        assert_eq!(before, state());
        assert!(!session.join("extra").exists());
        assert!(saved_as(&session, &work).await.unwrap());
        undo(&landed.undo).await.unwrap();
        assert_eq!(before, state());
    }
}

/// The undo as it comes back from the file it was kept in.
fn saved(undo: &WorkUndo) -> WorkUndo {
    serde_json::from_str(&serde_json::to_string(undo).unwrap()).unwrap()
}

#[tokio::test]
async fn undo_leaves_a_branch_the_owner_moved() {
    let devices = Devices::new();
    git(&devices.laptop, &["branch", "topic"]);
    let session = devices.worktree("topic");
    write(&session, "a.txt", "a\n");
    commit_all(&session, "more");
    let (_, landed) = devices.move_new(&session, "topic").await;
    git(
        &landed.folder,
        &["commit", "-q", "--allow-empty", "-m", "the owner's"],
    );
    let theirs = git(&devices.laptop, &["rev-parse", "topic"]);
    undo(&landed.undo).await.unwrap();
    assert_eq!(git(&devices.laptop, &["rev-parse", "topic"]), theirs);
}

#[tokio::test]
async fn undo_leaves_a_folder_the_owner_worked_in() {
    for autocrlf in LINE_ENDS {
        let devices = Devices::set(autocrlf);
        let session = devices.worktree("topic");
        write(&session, "here.txt", "here\n");
        let (last, work, landed) = there_and_worked(&devices, &session, "topic").await;
        write(&landed.folder, "owner.txt", "the owner's\n");
        let before = files(&landed.folder);
        let undone = undo(&landed.undo).await.unwrap();
        assert_eq!(
            undone.left,
            [
                the_folder(&landed.folder),
                "the branch topic".into(),
                "the settings Feresa keeps for topic".into(),
            ]
        );
        assert_eq!(files(&landed.folder), before);
        git(&devices.laptop, &["rev-parse", "--verify", "topic"]);

        let home = devices
            .land(&work, &devices.pc, back(&session, &last))
            .await
            .unwrap();
        write(&session, "owner.txt", "the owner's\n");
        let before = files(&session);
        let undone = undo(&home.undo).await.unwrap();
        assert_eq!(
            undone.left,
            [
                the_folder(&session),
                "the branch topic".into(),
                "the settings Feresa keeps for topic".into()
            ]
        );
        assert_eq!(files(&session), before);
        assert_eq!(git(&session, &["rev-parse", "HEAD"]), work.head);
    }
}

fn the_folder(folder: &Path) -> String {
    format!("the folder {}", folder.display())
}

/// The record written before the first change is enough to put everything back, however far the
/// landing came before the core died.
#[tokio::test]
async fn the_first_record_undoes_a_landing_cut_off_at_any_point() {
    let devices = Devices::new();
    let bundle = devices.bundle();
    git(&devices.laptop, &["branch", "topic"]);
    let session = devices.worktree("topic");
    write(&session, "here.txt", "here\n");
    commit_all(&session, "here");
    write(&session, "loose.txt", "loose\n");
    let work = devices.send(&session, &devices.laptop).await;
    let before = snapshot(&devices.laptop);
    let mut record = None;
    let to = Landing {
        repo: devices.laptop.clone(),
        place: new("topic"),
    };
    let landed = install_recording(&bundle, &work, to, |undo| {
        record = Some(undo.clone());
        Ok(())
    })
    .await
    .unwrap();
    assert!(landed.folder.exists());
    undo(&record.unwrap()).await.unwrap();
    assert!(before == snapshot(&devices.laptop));

    // Nothing has changed yet when the record cannot be written.
    let to = Landing {
        repo: devices.laptop.clone(),
        place: new("topic"),
    };
    let refused = install_recording(&bundle, &work, to, |_| anyhow::bail!("disk full"));
    assert!(refused.await.is_err());
    assert!(before == snapshot(&devices.laptop));
}

/// A landing and an undo change the same things in turn, so cut off anywhere they leave the same
/// mixtures of new and old.
#[tokio::test]
async fn a_landing_or_undo_cut_off_in_an_old_place_is_undone() {
    let cuts = [
        "one file",
        "between two files",
        "the files",
        "the files and the branch",
    ];
    for (cut, autocrlf) in cuts
        .into_iter()
        .flat_map(|cut| LINE_ENDS.map(|autocrlf| (cut, autocrlf)))
    {
        let devices = Devices::set(autocrlf);
        let session = devices.worktree("topic");
        write(&session, "here.txt", "here\n");
        write(&session, "staged.txt", "staged\n");
        git(&session, &["add", "staged.txt"]);
        let (last, work, _) = there_and_worked(&devices, &session, "topic").await;
        let index =
            PathBuf::from(git(&session, &["rev-parse", "--absolute-git-dir"])).join("index");
        let before = (files(&session), status(&session));
        let staged = std::fs::read(&index).unwrap();
        let (landed, record) =
            land_recorded(&devices, &work, &devices.pc, back(&session, &last)).await;
        let there = files(&session);
        let git_dir = index.parent().unwrap();
        let mut mark = std::fs::read_to_string(git_dir.join("feresa-landing")).unwrap();
        let id = mark.lines().next().unwrap().to_owned();
        let scratch = format!("feresa-{id}-1");
        if cut == "between two files" {
            mark.push_str("undoing\n");
        }
        for way_back in [&record, &landed.undo] {
            for (path, bytes) in &there {
                write(&session, path, bytes);
            }
            let _ = std::fs::remove_file(session.join("here.txt"));
            let head = if cut == "the files and the branch" {
                &work.head
            } else {
                &last.head
            };
            let message = format!("feresa: move {id}");
            git(
                &devices.pc,
                &["update-ref", "-m", &message, "refs/heads/topic", head],
            );
            std::fs::write(&index, &staged).unwrap();
            if cut == "one file" {
                write(&session, "readme.md", &before.0["readme.md"]);
                write(&session, "here.txt", "here\n");
                std::fs::remove_file(session.join("there.txt")).unwrap();
            }
            if cut == "between two files" {
                let old = std::fs::read(session.join("readme.md")).unwrap();
                write(git_dir, &format!("{scratch}/old"), old);
                std::fs::remove_file(session.join("readme.md")).unwrap();
            }
            write(git_dir, "feresa-landing", &mark);
            assert_eq!(
                undo(way_back).await.unwrap(),
                Undone::default(),
                "{cut}, {autocrlf}"
            );
            assert_eq!(
                (files(&session), status(&session)),
                before,
                "{cut}, {autocrlf}"
            );
            assert!(!git_dir.join(&scratch).exists());
            assert_eq!(git(&session, &["rev-parse", "topic"]), last.head);
        }
    }
}

#[cfg(windows)]
#[tokio::test]
async fn a_file_another_program_holds_is_never_left_half_way() {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    let devices = Devices::new();
    let session = devices.worktree("topic");
    write(&session, "here.txt", "here\n");
    let (last, work, _) = there_and_worked(&devices, &session, "topic").await;
    let before = (files(&session), status(&session));
    let hold = || {
        std::fs::File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(session.join("readme.md"))
            .unwrap()
    };
    let held = hold();
    let refused = devices
        .land(&work, &devices.pc, back(&session, &last))
        .await;
    let said = format!("{:#}", refused.err().unwrap());
    assert!(said.contains("readme.md"), "{said}");
    drop(held);
    assert_eq!((files(&session), status(&session)), before);

    let home = devices
        .land(&work, &devices.pc, back(&session, &last))
        .await
        .unwrap();
    assert_eq!(home.folder, session);
    let held = hold();
    assert!(undo(&home.undo).await.is_err());
    drop(held);
    assert_eq!(undo(&home.undo).await.unwrap(), Undone::default());
    assert_eq!((files(&session), status(&session)), before);
}

/// The owner can be at work in the old place when the session comes back to it.
#[tokio::test]
async fn a_file_changed_while_landing_keeps_the_change() {
    for autocrlf in LINE_ENDS {
        let devices = Devices::set(autocrlf);
        let bundle = devices.bundle();
        let session = devices.worktree("topic");
        write(&session, "here.txt", "here\n");
        let (last, work, _) = there_and_worked(&devices, &session, "topic").await;
        for path in ["readme.md", "there.txt"] {
            let to = Landing {
                repo: devices.pc.clone(),
                place: back(&session, &last),
            };
            let before = files(&session);
            let edit = |_: &WorkUndo| {
                write(&session, path, "the owner's\n");
                Ok(())
            };
            assert!(install_recording(&bundle, &work, to, edit).await.is_err());
            let mut now = files(&session);
            assert_eq!(
                now.insert(path.into(), Vec::new()).unwrap(),
                b"the owner's\n"
            );
            let mut expected = before.clone();
            expected.insert(path.into(), Vec::new());
            assert_eq!(now, expected);
            assert_eq!(git(&session, &["rev-parse", "HEAD"]), last.head);
            match before.get(path) {
                Some(bytes) => write(&session, path, bytes),
                None => std::fs::remove_file(session.join(path)).unwrap(),
            }
            assert!(saved_as(&session, &last).await.unwrap());
        }
    }
}

/// The core can die before a landing's first change, and the undo then come much later.
#[tokio::test]
async fn an_undo_of_a_landing_that_never_began_touches_nothing_made_since() {
    let devices = Devices::new();
    let bundle = devices.bundle();
    let session = devices.worktree("topic");
    write(&session, "here.txt", "here\n");
    let (last, work, _) = there_and_worked(&devices, &session, "topic").await;
    let stopped_before = async |repo: &Path, place: LandingPlace| {
        let mut record = None;
        let to = Landing {
            repo: repo.to_path_buf(),
            place,
        };
        let stop = |undo: &WorkUndo| {
            record = Some(undo.clone());
            anyhow::bail!("stopped")
        };
        assert!(install_recording(&bundle, &work, to, stop).await.is_err());
        record.unwrap()
    };

    let record = stopped_before(&devices.pc, new("fresh")).await;
    let taken = devices.worktree("fresh");
    write(&taken, "mine.txt", "mine\n");
    undo(&record).await.unwrap();
    assert_eq!(files(&taken)["mine.txt"], b"mine\n");
    assert_eq!(status(&taken), ["", "?? mine.txt"]);

    let record = stopped_before(&devices.pc, back(&session, &last)).await;
    write(&session, "readme.md", "the owner's\n");
    git(&session, &["add", "readme.md"]);
    let before = (files(&session), status(&session));
    undo(&record).await.unwrap();
    assert_eq!((files(&session), status(&session)), before);
}

#[tokio::test]
async fn a_failed_landing_leaves_nothing() {
    let devices = Devices::new();
    let session = devices.worktree("topic");
    write(&session, "here.txt", "here\n");
    let mut work = devices.send(&session, &devices.laptop).await;
    let before = snapshot(&devices.laptop);
    work.head = work.staged.clone();
    assert!(
        devices
            .land(&work, &devices.laptop, new("topic"))
            .await
            .is_err()
    );
    assert!(before == snapshot(&devices.laptop));

    // A bundle that needs commits the laptop does not have.
    write(&session, "here.txt", "again\n");
    commit_all(&session, "more");
    let known = tips(&devices.pc).await.unwrap();
    let work = pack(
        &session,
        &SessionId(S1.into()),
        &known,
        false,
        &devices.bundle(),
    )
    .await
    .unwrap();
    assert!(
        devices
            .land(&work, &devices.laptop, new("topic"))
            .await
            .is_err()
    );
    assert!(before == snapshot(&devices.laptop));
}

#[tokio::test]
async fn a_shallow_clone_there_still_gets_everything() {
    let devices = Devices::new();
    let session = devices.worktree("topic");
    write(&devices.pc, "later.txt", "later\n");
    commit_all(&devices.pc, "later");
    write(&session, "a.txt", "a\n");
    let shallow = devices.dir.path().join("shallow/app");
    std::fs::create_dir_all(shallow.parent().unwrap()).unwrap();
    let url = format!(
        "file:///{}",
        devices.pc.to_string_lossy().replace('\\', "/")
    );
    git(
        devices.dir.path(),
        &["clone", "-q", "--depth=1", &url, shallow.to_str().unwrap()],
    );
    settle_config(&shallow, "false");
    assert_eq!(tips(&shallow).await.unwrap(), Vec::<String>::new());
    let work = devices.send(&session, &shallow).await;
    let landed = devices.land(&work, &shallow, new("topic")).await.unwrap();
    same_state(&session, &landed.folder);
}

#[tokio::test]
async fn an_unchanged_folder_is_saved_as() {
    let devices = Devices::with(starting_files, "true", "false");
    let session = devices.worktree("topic");
    every_state(&session);
    let work = devices.send(&session, &devices.laptop).await;
    assert!(saved_as(&session, &work).await.unwrap());
    // Git reading the folder, or a file written again as it was, changes nothing.
    git(&session, &["update-index", "-q", "--refresh"]);
    let new = std::fs::read(session.join("new.txt")).unwrap();
    write(&session, "new.txt", new);
    assert!(saved_as(&session, &work).await.unwrap());
}

async fn changed_since(change: impl Fn(&Path)) {
    let devices = Devices::with(starting_files, "false", "false");
    let session = devices.worktree("topic");
    write(&session, "changed.txt", "unstaged\n");
    let work = devices.send(&session, &devices.laptop).await;
    assert!(saved_as(&session, &work).await.unwrap());
    change(&session);
    assert!(!saved_as(&session, &work).await.unwrap());
}

#[tokio::test]
async fn a_new_commit_is_not_saved_as() {
    changed_since(|folder| {
        git(folder, &["commit", "-q", "--allow-empty", "-m", "new"]);
    })
    .await;
}

#[tokio::test]
async fn a_changed_file_is_not_saved_as() {
    changed_since(|folder| write(folder, "gone.txt", "changed\n")).await;
}

#[tokio::test]
async fn a_new_file_is_not_saved_as() {
    changed_since(|folder| write(folder, "new.txt", "new\n")).await;
}

#[tokio::test]
async fn a_staged_change_is_not_saved_as() {
    changed_since(|folder| {
        git(folder, &["add", "changed.txt"]);
    })
    .await;
}

#[tokio::test]
async fn another_branch_a_merge_and_a_missing_folder_are_not_saved_as() {
    changed_since(|folder| {
        git(folder, &["switch", "-q", "-c", "elsewhere"]);
    })
    .await;
    changed_since(|folder| {
        let git_dir = git(folder, &["rev-parse", "--absolute-git-dir"]);
        let head = git(folder, &["rev-parse", "HEAD"]);
        std::fs::write(Path::new(&git_dir).join("MERGE_HEAD"), head).unwrap();
    })
    .await;
    changed_since(|folder| std::fs::remove_dir_all(folder).unwrap()).await;
}

/// The sentence a folder is refused with, after `spoil`; nothing is refused before it, and
/// packing refuses with the same words.
async fn refused(spoil: impl Fn(&Devices)) -> String {
    let devices = Devices::new();
    assert_eq!(refuse_reason(&devices.pc).await.unwrap(), None);
    spoil(&devices);
    let reason = refuse_reason(&devices.pc).await.unwrap().unwrap();
    let err = pack(
        &devices.pc,
        &SessionId(S1.into()),
        &[],
        false,
        &devices.bundle(),
    )
    .await
    .unwrap_err();
    assert_eq!(err.to_string(), reason);
    reason
}

fn names(reason: &str, words: &[&str]) {
    for word in words {
        assert!(reason.contains(word), "{word:?} is not in {reason:?}");
    }
}

#[tokio::test]
async fn a_submodule_is_refused() {
    let reason = refused(|devices| {
        let other = devices.laptop.to_str().unwrap();
        git(
            &devices.pc,
            &["submodule", "add", "-q", other, "libs/thing"],
        );
        commit_all(&devices.pc, "submodule");
    })
    .await;
    names(&reason, &["submodule", "libs/thing"]);
}

#[tokio::test]
async fn git_lfs_is_refused() {
    let reason = refused(|devices| {
        write(
            &devices.pc,
            "art/.gitattributes",
            "*.psd filter=lfs diff=lfs -text\n",
        );
    })
    .await;
    names(&reason, &["Git LFS"]);
}

#[tokio::test]
async fn a_nested_repository_is_refused() {
    let reason = refused(|devices| {
        let inner = devices.pc.join("tools/inner");
        std::fs::create_dir_all(&inner).unwrap();
        git(&inner, &["init", "-q"]);
    })
    .await;
    names(&reason, &["another repository", "tools/inner"]);

    // One made around files the project already has is easy to miss.
    let reason = refused(|devices| {
        write(&devices.pc, "vendor/a.txt", "a\n");
        commit_all(&devices.pc, "vendor");
        git(&devices.pc.join("vendor"), &["init", "-q"]);
    })
    .await;
    names(&reason, &["another repository", "vendor"]);
}

#[tokio::test]
async fn a_shallow_clone_is_refused() {
    let reason = refused(|devices| {
        write(&devices.pc, "b.txt", "b\n");
        commit_all(&devices.pc, "second");
        let head = git(&devices.pc, &["rev-parse", "HEAD"]);
        std::fs::write(devices.pc.join(".git/shallow"), format!("{head}\n")).unwrap();
    })
    .await;
    names(&reason, &["shallow"]);
}

#[tokio::test]
async fn a_partial_clone_is_refused() {
    let reason = refused(|devices| {
        git(&devices.pc, &["config", "remote.origin.promisor", "true"]);
    })
    .await;
    names(&reason, &["partial"]);
}

#[tokio::test]
async fn a_detached_head_is_refused() {
    let reason = refused(|devices| {
        git(&devices.pc, &["switch", "-q", "--detach"]);
    })
    .await;
    names(&reason, &["not on a branch"]);
}

/// Two branches that change one line.
fn conflicting(repo: &Path) {
    git(repo, &["switch", "-q", "-c", "other"]);
    write(repo, "readme.md", "other\n");
    commit_all(repo, "other");
    git(repo, &["switch", "-q", "main"]);
    write(repo, "readme.md", "main\n");
    commit_all(repo, "main");
}

#[tokio::test]
async fn something_unfinished_is_refused() {
    for (args, name) in [
        (&["merge", "other"][..], "merge"),
        (&["rebase", "other"], "rebase"),
        (&["cherry-pick", "other"], "cherry-pick"),
        (&["revert", "HEAD~1"], "revert"),
        (&["bisect", "start"], "bisect"),
    ] {
        let reason = refused(|devices| {
            conflicting(&devices.pc);
            git_output(&devices.pc, args);
        })
        .await;
        names(&reason, &[name, "not finished"]);
    }
}

#[tokio::test]
async fn unresolved_conflicts_are_refused() {
    let reason = refused(|devices| {
        write(&devices.pc, "readme.md", "stashed\n");
        git(&devices.pc, &["stash", "-q"]);
        write(&devices.pc, "readme.md", "since\n");
        commit_all(&devices.pc, "since");
        git_output(&devices.pc, &["stash", "pop"]);
    })
    .await;
    names(&reason, &["conflict", "readme.md"]);
}

#[tokio::test]
async fn a_repository_without_commits_and_a_plain_folder_are_refused() {
    let dir = feresa_testing::tempdir().unwrap();
    let reason = refuse_reason(dir.path()).await.unwrap().unwrap();
    names(&reason, &["not a git repository"]);
    git(dir.path(), &["init", "-q"]);
    write(dir.path(), "a.txt", "a");
    let reason = refuse_reason(dir.path()).await.unwrap().unwrap();
    names(&reason, &["no commits"]);
}

#[tokio::test]
async fn a_signing_key_git_would_take_is_refused() {
    let reason = refused(|devices| write(&devices.pc, "ios/AuthKey.P8", "secret")).await;
    names(&reason, &["ios/AuthKey.P8", "signing key"]);
    let reason = refused(|devices| {
        write(&devices.pc, "cert.pem", "secret");
        git(&devices.pc, &["add", "cert.pem"]);
    })
    .await;
    names(&reason, &["cert.pem"]);

    // Ignored, or already part of the project's history, it is no reason to refuse.
    let devices = Devices::with(
        |repo| {
            write(repo, "tests/fixture.pem", "public");
            write(repo, ".gitignore", "*.p8\n");
        },
        "false",
        "false",
    );
    write(&devices.pc, "AuthKey.p8", "secret");
    assert_eq!(refuse_reason(&devices.pc).await.unwrap(), None);
}

#[tokio::test]
async fn a_sign_in_file_git_would_take_is_refused() {
    let made_up = "made-up token\n";
    let reason = refused(|devices| write(&devices.pc, "gh/hosts.yml", made_up)).await;
    names(&reason, &["gh/hosts.yml", "sign-in file", ".gitignore"]);
    let reason = refused(|devices| {
        write(&devices.pc, ".codex/auth.json", made_up);
        git(&devices.pc, &["add", ".codex/auth.json"]);
    })
    .await;
    names(&reason, &[".codex/auth.json", "sign-in file"]);

    // Files of those names elsewhere are the project's own, and so is what its history has.
    let devices = Devices::with(|repo| write(repo, ".netrc", "public\n"), "false", "false");
    write(&devices.pc, "ansible/hosts.yml", "all:\n");
    write(&devices.pc, "src/auth.json", "{}\n");
    assert_eq!(refuse_reason(&devices.pc).await.unwrap(), None);
    write(&devices.pc, ".netrc", made_up);
    let reason = refuse_reason(&devices.pc).await.unwrap().unwrap();
    names(&reason, &[".netrc", "sign-in file", "not committed"]);
}

#[cfg(windows)]
#[tokio::test]
async fn a_file_windows_reserves_the_name_of_is_refused() {
    let reason = refused(|devices| {
        // What `> nul` in Git Bash leaves behind.
        let folder = devices.pc.to_string_lossy().replace('/', "\\");
        let path = format!(r"\\?\{folder}\nul");
        std::fs::write(path, "x").unwrap();
    })
    .await;
    names(&reason, &["nul"]);
}

#[cfg(windows)]
#[tokio::test]
async fn a_link_to_a_folder_elsewhere_is_refused() {
    let reason = refused(|devices| {
        write(&devices.laptop, "elsewhere/secret.txt", "secret");
        let made = Command::new("cmd")
            .args(["/C", "mklink", "/J", "linked"])
            .arg(
                devices
                    .laptop
                    .join("elsewhere")
                    .to_string_lossy()
                    .replace('/', "\\"),
            )
            .current_dir(&devices.pc)
            .output()
            .unwrap();
        assert!(made.status.success());
    })
    .await;
    names(&reason, &["linked", "link"]);
}

/// Lands and also hands back the record made before the first change, which is all there is
/// after a core that died half-way.
async fn land_recorded(
    devices: &Devices,
    work: &Work,
    repo: &Path,
    place: LandingPlace,
) -> (Landed, WorkUndo) {
    let mut record = None;
    let to = Landing {
        repo: repo.to_path_buf(),
        place,
    };
    let landed = install_recording(&devices.bundle(), work, to, |undo| {
        record = Some(undo.clone());
        Ok(())
    })
    .await
    .unwrap();
    (landed, record.unwrap())
}

#[tokio::test]
async fn undo_leaves_a_folder_made_where_a_landing_never_began() {
    let devices = Devices::new();
    let bundle = devices.bundle();
    let session = devices.worktree("topic");
    let work = devices.send(&session, &devices.laptop).await;
    let mut record = None;
    let to = Landing {
        repo: devices.laptop.clone(),
        place: new("topic"),
    };
    let stop = |undo: &WorkUndo| {
        record = Some(undo.clone());
        anyhow::bail!("stopped")
    };
    assert!(install_recording(&bundle, &work, to, stop).await.is_err());
    let folder = devices
        .laptop
        .parent()
        .unwrap()
        .join(".feresa-worktrees/app/topic");
    write(&folder, "mine.txt", "mine\n");
    undo(&record.unwrap()).await.unwrap();
    assert_eq!(files(&folder)["mine.txt"], b"mine\n");
}

#[tokio::test]
async fn a_folder_that_appears_while_landing_is_left_alone() {
    let devices = Devices::new();
    let bundle = devices.bundle();
    let session = devices.worktree("topic");
    let work = devices.send(&session, &devices.laptop).await;
    let folder = devices
        .laptop
        .parent()
        .unwrap()
        .join(".feresa-worktrees/app/topic");
    let to = Landing {
        repo: devices.laptop.clone(),
        place: new("topic"),
    };
    let appear = |_: &WorkUndo| {
        write(&folder, "mine.txt", "mine\n");
        Ok(())
    };
    let refused = install_recording(&bundle, &work, to, appear).await;
    let said = format!("{:#}", refused.err().unwrap());
    assert!(said.contains("except for the folder"), "{said}");
    assert_eq!(files(&folder)["mine.txt"], b"mine\n");
    assert_eq!(git(&devices.laptop, &["branch", "--list", "topic"]), "");
}

#[tokio::test]
async fn undo_of_a_cut_off_landing_keeps_what_was_done_in_the_new_worktree() {
    for (path, text) in [("mine.txt", "a new file\n"), ("readme.md", "an edit\n")] {
        let devices = Devices::new();
        let session = devices.worktree("topic");
        let work = devices.send(&session, &devices.laptop).await;
        let (landed, record) = land_recorded(&devices, &work, &devices.laptop, new("topic")).await;
        write(&landed.folder, path, text);
        undo(&record).await.unwrap();
        assert_eq!(files(&landed.folder)[path], text.as_bytes());
        assert_eq!(
            git(&landed.folder, &["symbolic-ref", "--short", "HEAD"]),
            "topic"
        );
    }
}

fn with_env_ignored(repo: &Path) {
    write(repo, "readme.md", "hello\n");
    write(repo, "other.md", "other\n");
    write(repo, ".gitignore", "*.env\n");
}

#[tokio::test]
async fn undo_keeps_an_ignored_file_made_in_the_new_worktree() {
    let devices = Devices::with(with_env_ignored, "false", "false");
    let session = devices.worktree("topic");
    let (_, landed) = devices.move_new(&session, "topic").await;
    write(&landed.folder, "my.env", "the owner's\n");
    undo(&landed.undo).await.unwrap();
    assert_eq!(files(&landed.folder)["my.env"], b"the owner's\n");
}

#[tokio::test]
async fn undo_of_a_cut_off_landing_touches_only_the_landings_files() {
    for autocrlf in LINE_ENDS {
        let devices = Devices::with(with_env_ignored, autocrlf, autocrlf);
        let session = devices.worktree("topic");
        write(&session, "here.txt", "here\n");
        let before = files(&session);
        let (last, work, _) = there_and_worked(&devices, &session, "topic").await;
        let (_, record) = land_recorded(&devices, &work, &devices.pc, back(&session, &last)).await;
        write(&session, "other.md", "the owner's\n");
        write(&session, "mine.txt", "mine\n");
        write(&session, "there-unsaved.txt", "edited since\n");
        let undone = undo(&record).await.unwrap();
        assert_eq!(undone.left.len(), 1);
        assert!(undone.left[0].ends_with("there-unsaved.txt"));
        let now = files(&session);
        assert_eq!(now["other.md"], b"the owner's\n");
        assert_eq!(now["mine.txt"], b"mine\n");
        assert_eq!(now["there-unsaved.txt"], b"edited since\n");
        assert_eq!(now["readme.md"], before["readme.md"]);
        assert_eq!(now["here.txt"], b"here\n");
        assert!(!now.contains_key("there.txt"));
        assert_eq!(git(&session, &["rev-parse", "HEAD"]), last.head);
    }
}

#[tokio::test]
async fn a_second_undo_keeps_what_was_made_since_the_first() {
    let devices = Devices::with(with_env_ignored, "false", "false");
    let session = devices.worktree("topic");
    let (last, landed) = devices.move_new(&session, "topic").await;
    write(&landed.folder, "my.env", "theirs\n");
    git(&landed.folder, &["add", "-f", "my.env"]);
    let work = devices.send(&landed.folder, &devices.pc).await;
    let home = devices
        .land(&work, &devices.pc, back(&session, &last))
        .await
        .unwrap();
    assert_eq!(home.folder, session);
    undo(&home.undo).await.unwrap();
    assert!(!session.join("my.env").exists());
    write(&session, "my.env", "the owner's\n");
    undo(&home.undo).await.unwrap();
    assert_eq!(files(&session)["my.env"], b"the owner's\n");
}

#[tokio::test]
async fn a_second_undo_keeps_a_branch_made_at_the_same_commit() {
    let devices = Devices::new();
    let session = devices.worktree("topic");
    let (last, landed) = devices.move_new(&session, "fresh").await;
    assert_eq!(undo(&landed.undo).await.unwrap(), Undone::default());
    git(&devices.laptop, &["branch", "fresh", &last.head]);
    undo(&landed.undo).await.unwrap();
    assert_eq!(git(&devices.laptop, &["rev-parse", "fresh"]), last.head);
}

#[tokio::test]
async fn undo_keeps_a_new_worktree_the_owner_committed_in() {
    let devices = Devices::new();
    let session = devices.worktree("topic");
    let (_, landed) = devices.move_new(&session, "topic").await;
    git(
        &landed.folder,
        &["commit", "-q", "--allow-empty", "-m", "the owner's"],
    );
    let theirs = git(&landed.folder, &["rev-parse", "HEAD"]);
    undo(&landed.undo).await.unwrap();
    assert!(landed.folder.join("readme.md").exists());
    assert_eq!(git(&landed.folder, &["rev-parse", "HEAD"]), theirs);
}

#[tokio::test]
async fn moving_back_on_another_branch_leaves_the_old_one() {
    let devices = Devices::new();
    let pc = &devices.pc;
    write(pc, "loose.txt", "loose\n");
    let (last, there) = devices.move_new(pc, "main-from-pc").await;
    git(&there.folder, &["switch", "-q", "-c", "feature"]);
    write(&there.folder, "feature.txt", "feature\n");
    git(&there.folder, &["add", "feature.txt"]);
    git(&there.folder, &["commit", "-q", "-m", "feature"]);
    // Gone, so its absence must not pass for a rename.
    git(&there.folder, &["branch", "-q", "-D", "main-from-pc"]);
    let work = devices.send(&there.folder, pc).await;
    let before = (snapshot(pc), git(pc, &["symbolic-ref", "HEAD"]));
    let home = devices.land(&work, pc, back(pc, &last)).await.unwrap();
    assert_eq!(home.folder, *pc);
    assert_eq!((home.branch.as_str(), home.made_branch), ("feature", true));
    assert_eq!(git(pc, &["symbolic-ref", "--short", "HEAD"]), "feature");
    assert_eq!(git(pc, &["rev-parse", "main"]), last.head);
    same_state(&there.folder, pc);
    undo(&home.undo).await.unwrap();
    assert_eq!(git(pc, &["symbolic-ref", "HEAD"]), before.1);
    let after = snapshot(pc);
    assert_eq!(
        (&after.0, &after.1, &after.2),
        (&before.0.0, &before.0.1, &before.0.2)
    );
    assert_eq!(status(pc), ["", "?? loose.txt"]);
}

#[tokio::test]
async fn a_branch_renamed_or_rewritten_there_is_still_the_sessions() {
    let devices = Devices::new();
    let session = devices.worktree("topic");
    write(&session, "a.txt", "a\n");
    commit_all(&session, "a");
    let (last, there) = devices.move_new(&session, "topic").await;
    git(&there.folder, &["branch", "-m", "topic", "better-name"]);
    git(
        &there.folder,
        &["commit", "-q", "--amend", "-m", "rewritten"],
    );
    let work = devices.send(&there.folder, &devices.pc).await;
    assert_ne!(work.head, last.head);
    let before = git(&devices.pc, &["for-each-ref"]);
    let home = devices
        .land(&work, &devices.pc, back(&session, &last))
        .await
        .unwrap();
    assert_eq!(
        (home.folder.as_path(), home.branch.as_str()),
        (session.as_path(), "better-name")
    );
    assert_eq!(git(&devices.pc, &["rev-parse", "better-name"]), work.head);
    let kept = ["for-each-ref", "--format=%(objectname)", "refs/feresa/kept"];
    assert_eq!(git(&devices.pc, &kept), last.head);
    let edited = files(&session)["a.txt"].clone();
    write(&session, "a.txt", "the owner's\n");
    let undone = undo(&home.undo).await.unwrap();
    assert!(undone.left.contains(&the_folder(&session)));
    let names = ["for-each-ref", "--format=%(refname)", "refs/feresa/kept"];
    assert_eq!(undone.kept, [git(&devices.pc, &names)]);
    write(&session, "a.txt", edited);
    assert_eq!(undo(&home.undo).await.unwrap(), Undone::default());
    assert_eq!(git(&devices.pc, &["for-each-ref"]), before);
}

/// An undone landing must not take along what the one before it left there.
#[tokio::test]
async fn an_undone_landing_leaves_the_one_before() {
    let devices = Devices::new();
    let (pc, laptop) = (&devices.pc, &devices.laptop);
    let (first, there) = devices.move_new(pc, "main-from-pc").await;
    let on_laptop = devices.send(&there.folder, pc).await;
    let home = devices
        .land(&on_laptop, pc, back(pc, &first))
        .await
        .unwrap();
    write(pc, "more.txt", "more\n");
    let on_pc = devices.send(pc, laptop).await;
    let again = devices
        .land(&on_pc, laptop, back(&there.folder, &on_laptop))
        .await
        .unwrap();
    assert_eq!(
        (home.folder, again.folder),
        (pc.clone(), there.folder.clone())
    );
    assert_eq!(undo(&again.undo).await.unwrap(), Undone::default());

    let on_laptop = devices.send(&there.folder, pc).await;
    let home = devices
        .land(&on_laptop, pc, back(pc, &on_pc))
        .await
        .unwrap();
    assert_eq!(
        (home.folder.as_path(), home.branch.as_str()),
        (pc.as_path(), "main")
    );
}

#[tokio::test]
async fn a_filter_only_one_device_has_costs_no_content() {
    let devices = Devices::with(
        |repo| {
            write(repo, ".gitattributes", "*.nb filter=strip\n");
            write(repo, "a.nb", "code\n");
        },
        "false",
        "false",
    );
    git(
        &devices.pc,
        &["config", "filter.strip.clean", "sed /OUTPUT/d"],
    );
    write(&devices.pc, "a.nb", "code\nOUTPUT 42\n");
    assert_eq!(git(&devices.pc, &["diff"]), "");
    let (_, landed) = devices.move_new(&devices.pc, "main-from-pc").await;
    assert_eq!(files(&landed.folder)["a.nb"], b"code\nOUTPUT 42\n");
}

#[cfg(windows)]
#[tokio::test]
async fn undo_puts_the_long_paths_setting_back_only_when_nobody_needs_it() {
    let devices = Devices::new();
    let laptop = &devices.laptop;
    let deep = format!("{}/end.txt", ["a-folder-with-a-long-name"; 12].join("/"));
    let (one, two) = (devices.worktree("one"), devices.worktree("two"));
    write(&one, &deep, "one\n");
    write(&two, &deep, "two\n");
    let setting = || {
        let said = git_output(laptop, &["config", "--local", "core.longpaths"]);
        String::from_utf8(said.stdout).unwrap().trim().to_owned()
    };
    git(laptop, &["config", "core.longpaths", "false"]);
    let (_, first) = devices.move_new(&one, "one").await;
    assert_eq!(setting(), "true");
    let (_, second) = devices.move_new(&two, "two").await;
    undo(&first.undo).await.unwrap();
    assert_eq!(
        setting(),
        "true",
        "the second worktree's long file needs it"
    );
    undo(&second.undo).await.unwrap();

    git(laptop, &["config", "core.longpaths", "false"]);
    let (_, landed) = devices.move_new(&one, "one").await;
    undo(&landed.undo).await.unwrap();
    assert_eq!(setting(), "false");
}

#[tokio::test]
async fn a_branch_inside_the_name_of_another_lands_beside_it() {
    let devices = Devices::new();
    git(&devices.laptop, &["branch", "topic"]);
    let session = devices.pc.parent().unwrap().join("nested");
    git(
        &devices.pc,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "topic/a",
            session.to_str().unwrap(),
        ],
    );
    let (_, landed) = devices.move_new(&session, "topic/a").await;
    assert_eq!(
        (landed.branch.as_str(), landed.made_branch),
        ("topic-a", true)
    );
}

#[tokio::test]
async fn a_committed_signing_key_with_changes_is_refused() {
    for stage in [false, true] {
        let devices = Devices::with(|repo| write(repo, "test.pem", "public\n"), "true", "false");
        write(&devices.pc, "test.pem", "public\r\n");
        assert_eq!(refuse_reason(&devices.pc).await.unwrap(), None);
        write(&devices.pc, "test.pem", "secret\n");
        if stage {
            git(&devices.pc, &["add", "test.pem"]);
            write(&devices.pc, "test.pem", "public\n");
        }
        let reason = refuse_reason(&devices.pc).await.unwrap().unwrap();
        names(&reason, &["test.pem", "signing key"]);
    }
}
