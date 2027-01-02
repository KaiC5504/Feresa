use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Output, Stdio};

use feresa_protocol::SessionPlace;
use feresa_testing::{look_again, until_blocking};

use super::*;
use crate::store::projects::NewProject;
use crate::store::sessions::Place;
use crate::{CoreConfig, Stop, base_router};

/// Only a test that fails waits this long.
const LIMIT: Duration = Duration::from_secs(120);

fn write(path: PathBuf, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn start(command: &mut Command) -> Child {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    feresa_agents::spawn_alone_std(command).unwrap()
}

fn cargo(folder: &Path, args: &[&str]) -> Child {
    let mut command = Command::new("cargo");
    command.args(args).arg("--offline").current_dir(folder);
    command.env("CARGO_TERM_COLOR", "never");
    // It is off in a command that Feresa runs on another device, and the tests count its folders.
    command.env("CARGO_INCREMENTAL", "1");
    start(command.env_remove("CARGO_TARGET_DIR"))
}

/// What Cargo said.
fn succeeded(child: Child) -> String {
    let Output { status, stderr, .. } = child.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&stderr).into_owned();
    assert!(status.success(), "{said}");
    said
}

fn git(folder: &Path, args: &[&str]) {
    let mut command = Command::new("git");
    command
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(["-c", "maintenance.auto=false"])
        .args(args)
        .current_dir(folder);
    succeeded(start(&mut command));
}

/// `app` uses `part`, whose version is part of the hash of both.
fn write_app(folder: &Path, version: u32) {
    write(
        folder.join("Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
         [workspace]\n[dependencies]\npart = { path = \"part\" }\n",
    );
    write(
        folder.join("src").join("lib.rs"),
        "pub fn all() -> u32 { part::one() }\n",
    );
    write(
        folder.join("part").join("Cargo.toml"),
        &format!("[package]\nname = \"part\"\nversion = \"{version}.0.0\"\nedition = \"2024\"\n"),
    );
    write(
        folder.join("part").join("src").join("lib.rs"),
        "pub fn one() -> u32 { 1 }\n",
    );
    write(folder.join("part").join("build.rs"), "fn main() {}\n");
}

/// Clears until nothing is busy, and gives where it all went. A virus scanner or an indexer can have
/// one of the new files open, and the folder then stays for that moment.
fn clear_all_of(app: &Path, target: &Path) -> PathBuf {
    let mut cleared = Outcome::Busy;
    until_blocking("the folder to be no longer in use", || {
        cleared = clear_all(app, target).unwrap();
        cleared != Outcome::Busy
    });
    let Outcome::Done(Some(aside)) = cleared else {
        panic!("nothing was cleared");
    };
    aside
}

fn copies_of(target: &Path, package: &str) -> usize {
    folders(&target.join("debug").join("build").join(package)).len()
}

#[test]
fn old_copies_go_and_the_next_build_has_nothing_to_do() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app");
    let target = app.join("target");
    for version in 1..=3 {
        write_app(&app, version);
        succeeded(cargo(&app, &["build"]));
    }
    // Another output of the same crates, and older than the build after it.
    succeeded(cargo(&app, &["check"]));
    let incremental = || folders(&target.join("debug").join("incremental")).len();
    assert_eq!((copies_of(&target, "app"), incremental()), (4, 11));

    let Outcome::Done(Some(aside)) = clear_old(&app, &target).unwrap() else {
        panic!("nothing was cleared");
    };
    assert_eq!(aside, dir.path().join(".deleting-app"));
    assert_eq!(copies_of(&target, "app"), 2);
    // Both libraries, the build script and its run.
    assert_eq!(copies_of(&target, "part"), 4);
    assert_eq!(incremental(), 5);
    for command in ["build", "check"] {
        let said = succeeded(cargo(&app, &[command]));
        assert!(
            said.contains("Finished") && !said.contains("app v"),
            "{said}"
        );
    }
    assert_eq!(clear_old(&app, &target).unwrap(), Outcome::Done(None));

    // An edit still builds, from what stayed.
    write(
        app.join("src").join("lib.rs"),
        "pub fn all() -> u32 { part::one() + 1 }\n",
    );
    let said = succeeded(cargo(&app, &["build"]));
    assert!(
        said.contains("Compiling app") && !said.contains("part v"),
        "{said}"
    );
}

#[test]
fn an_older_copy_that_a_newest_one_was_built_from_stays() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app");
    let target = app.join("target");
    write_app(&app, 1);
    let base = "base = { path = \"../base\" }\n";
    let part = app.join("part").join("Cargo.toml");
    let text = fs::read_to_string(&part).unwrap();
    write(part, &format!("{text}[dependencies]\n{base}"));
    let manifest = app.join("Cargo.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    let with_feature = "base = { path = \"base\", features = [\"more\"] }\n";
    write(manifest, &format!("{text}{with_feature}"));
    write(
        app.join("base").join("Cargo.toml"),
        "[package]\nname = \"base\"\nversion = \"1.0.0\"\nedition = \"2024\"\n[features]\nmore = []\n",
    );
    write(app.join("base").join("src").join("lib.rs"), "");
    succeeded(cargo(&app, &["build"]));
    // `base` without the feature gives `part` a second, newer copy, which `app` does not use.
    succeeded(cargo(&app, &["build", "-p", "part"]));
    let copies = copies_of(&target, "part");

    clear_old(&app, &target).unwrap();
    assert_eq!(copies_of(&target, "part"), copies);
    let said = succeeded(cargo(&app, &["build"]));
    assert!(!said.contains("Compiling"), "{said}");
}

#[test]
fn a_repository_put_into_cargos_folder_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app");
    let target = app.join("target");
    write_app(&app, 1);
    succeeded(cargo(&app, &["build"]));
    let cloned_by_script = target.join("debug").join("build").join("dep").join("out");
    write(cloned_by_script.join(".git").join("HEAD"), "");
    let compared = target.join("compare").join("base");
    write(compared.join(".git"), "gitdir: elsewhere");
    assert_eq!(clear_all(&app, &target).unwrap(), Outcome::Done(None));
    assert!(target.join("debug").exists() && compared.join(".git").exists());

    fs::remove_dir_all(target.join("compare")).unwrap();
    clear_all_of(&app, &target);
}

#[test]
fn a_running_build_is_left_alone_and_one_that_starts_meanwhile_waits() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app");
    let target = app.join("target");
    write_app(&app, 1);
    write(
        app.join("build.rs"),
        "fn main() {\n    std::fs::write(\"started\", \"\").unwrap();\n    \
         while !std::path::Path::new(\"go\").exists() {\n        \
         std::thread::sleep(std::time::Duration::from_millis(20));\n    }\n}\n",
    );
    let build = cargo(&app, &["build"]);
    until_blocking("the build runs", || app.join("started").exists());
    assert_eq!(clear_old(&app, &target).unwrap(), Outcome::Busy);
    assert_eq!(clear_all(&app, &target).unwrap(), Outcome::Busy);
    write(app.join("go"), "");
    succeeded(build);

    let locks = lock(&profiles(&target)).unwrap().unwrap();
    assert_eq!(locks.len(), LOCKS.len());
    write(
        app.join("src").join("lib.rs"),
        "pub fn all() -> u32 { 2 }\n",
    );
    let mut build = cargo(&app, &["build"]);
    // It says so as soon as it has to wait, and says nothing more until it may go on.
    let mut said = String::new();
    let mut lines = BufReader::new(build.stderr.as_mut().unwrap());
    while !said.contains("Blocking") {
        let read = lines.read_line(&mut said).unwrap();
        assert!(read > 0, "it did not wait: {said}");
    }
    assert!(build.try_wait().unwrap().is_none());
    drop(locks);
    succeeded(build);

    let aside = clear_all_of(&app, &target);
    assert!(!target.exists() && aside.join(TAG).exists());
    succeeded(cargo(&app, &["build"]));
}

#[test]
fn a_program_or_a_test_run_of_the_worktree_counts_as_busy() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app");
    let target = app.join("target");
    fs::create_dir_all(target.join("debug")).unwrap();
    let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
    // Runs until its input ends.
    let findstr = windows.join("System32").join("findstr.exe");
    let busy = |program: PathBuf, folder: &Path, argument: &str| {
        fs::copy(&findstr, &program).unwrap();
        let mut command = Command::new(&program);
        command
            .arg(argument)
            .current_dir(folder)
            .stdin(Stdio::piped());
        let mut child = start(&mut command);
        let busy = programs::any_of(&app, &target).unwrap();
        drop(child.stdin.take());
        child.wait().unwrap();
        busy
    };
    let outside = dir.path();
    let builder = outside.join("cargo.exe");
    let about_app = format!("/c:{}", app.display());
    assert!(busy(target.join("debug").join("run.exe"), outside, "x"));
    assert!(busy(builder.clone(), &app, "x"));
    assert!(busy(builder.clone(), outside, &about_app));
    assert!(!busy(builder, outside, "x"));
    assert!(!busy(outside.join("other.exe"), &app, "x"));
    assert!(!programs::any_of(&app, &target).unwrap());
}

#[tokio::test]
async fn only_what_cargo_made_and_git_ignores_is_build_output() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path();
    git(app, &["init", "-q"]);
    let tag = format!("# This file is a {TAGGED_BY_CARGO}.\n");
    for package in ["", "in\\src-tauri", "untagged", "tracked", "shown"] {
        write(app.join(package).join("Cargo.toml"), "");
        let tag = if package == "untagged" { "" } else { &tag };
        write(app.join(package).join("target").join(TAG), tag);
    }
    write(app.join(".gitignore"), "target\n!/shown/target\n");
    write(app.join("tracked").join("target").join("mine"), "");
    git(app, &["add", "."]);
    git(app, &["add", "-f", "tracked/target/mine"]);
    let mut output = Vec::new();
    for target in targets(app).await.unwrap() {
        assert!(!target.starts_with(app.join("untagged")));
        if is_only_output(app, &target).await.unwrap() {
            output.push(target);
        }
    }
    output.sort();
    let nested = app.join("in").join("src-tauri").join("target");
    assert_eq!(output, [nested, app.join("target")]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sessions_worktree_loses_its_build_files_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("app");
    write_app(&repo, 1);
    write(repo.join(".gitignore"), "/target\n.env\n");
    git(&repo, &["-c", "init.defaultBranch=main", "init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    let root = worktrees::worktrees_root(&repo).unwrap();
    let worktree = root.join("one");
    let shown = worktree.to_string_lossy().into_owned();
    git(&repo, &["worktree", "add", "-q", "-b", "one", &shown]);
    write(worktree.join(".env"), "secret");
    write(worktree.join("notes.txt"), "not committed");
    for folder in [&repo, &worktree] {
        succeeded(cargo(folder, &["build"]));
    }

    let config = CoreConfig::new(dir.path().join("data"), true);
    let running = crate::start(config, base_router()).await.unwrap();
    let core = running.core.clone();
    let project = NewProject {
        name: "app".into(),
        path: repo.to_string_lossy().into_owned(),
        path_key: path_key(&repo),
        is_git: true,
        github: None,
    };
    let gone = root.join("moved");
    let moved = gone.to_string_lossy().into_owned();
    git(&repo, &["worktree", "add", "-q", "-b", "moved", &moved]);
    core.store
        .call(move |db| {
            let project = projects::insert(db, project)?.unwrap().id;
            let place = |workdir, branch: &str| Place::Worktree {
                workdir,
                branch: branch.into(),
                base: "main".into(),
                made_branch: true,
            };
            sessions::create(db, &project, None, Place::Folder { branch: None })?;
            sessions::create(db, &project, None, place(shown, "one"))?;
            let moved = sessions::create(db, &project, None, place(moved, "moved"))?.unwrap();
            let away = SessionPlace::Moving {
                device: "Laptop".into(),
            };
            sessions::set_place(db, &moved.id, &away, 1)?;
            Ok(())
        })
        .await
        .unwrap();
    let found = session_worktrees(&core).await.unwrap();
    assert_eq!(found, HashSet::from([worktree.clone()]));

    let mut seen = Seen::default();
    let mut rules = Rules {
        limit: 1 << 30,
        still_quiet_after: Duration::ZERO,
    };
    let mut keep = async |rules: &Rules| {
        keep_worktree_small(&core, &worktree, &mut seen, rules)
            .await
            .unwrap()
    };
    assert!(!keep(&rules).await);
    assert!(worktree.join("target").exists());
    rules.limit = 0;
    let started = Instant::now();
    while keep(&rules).await {
        assert!(started.elapsed() < LIMIT, "it stays busy");
        look_again().await;
    }
    assert!(!worktree.join("target").exists());
    until_blocking("the files are deleted", || {
        worktrees::set_aside_in(&root).is_empty()
    });
    for kept in [".env", "notes.txt", ".git", "src/lib.rs", "Cargo.lock"] {
        assert!(worktree.join(kept).exists(), "{kept}");
    }
    assert!(repo.join("target").join("debug").exists());

    succeeded(cargo(&worktree, &["build"]));
    assert!(!keep(&rules).await);
    assert!(worktree.join("target").exists(), "cleared twice in a day");
    running.stop(Stop::Quit).await;
}

/// A project with a build in each of these folders under `target`, known to a core.
async fn with_builds(dir: &Path, builds: &[&str]) -> (crate::RunningCore, PathBuf) {
    let repo = dir.join("app");
    write_app(&repo, 1);
    let manifest = repo.join("Cargo.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    let keep = "[workspace.metadata.feresa]\nkeep-builds = [\"Next\"]\n";
    write(manifest, &format!("{text}{keep}"));
    write(repo.join(".gitignore"), "/target\n");
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    let target = repo.join("target");
    write(
        target.join(TAG),
        &format!("# This file is a {TAGGED_BY_CARGO}.\n"),
    );
    for build in builds {
        write(target.join(build).join(LOCKS[0]), "");
        write(target.join(build).join("deps").join("app.rlib"), "built");
    }
    let config = CoreConfig::new(dir.join("data"), true);
    let running = crate::start(config, base_router()).await.unwrap();
    let project = NewProject {
        name: "app".into(),
        path: repo.to_string_lossy().into_owned(),
        path_key: path_key(&repo),
        is_git: true,
        github: None,
    };
    let inserted = running.core.store.call(|db| projects::insert(db, project));
    inserted.await.unwrap().unwrap();
    (running, target)
}

/// Clears until only `left` is there, for the reason `clear_all_of` has.
async fn clears_to(target: &Path, left: &[&str], clear: impl AsyncFn()) {
    let started = Instant::now();
    loop {
        clear().await;
        let names = names(target);
        if names == left {
            return;
        }
        assert!(started.elapsed() < LIMIT, "{names:?} instead of {left:?}");
        look_again().await;
    }
}

fn names(target: &Path) -> Vec<String> {
    let mut names: Vec<String> = folders(target)
        .iter()
        .filter(|folder| !worktrees::is_set_aside(folder))
        .map(|folder| folder.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread")]
async fn a_projects_old_builds_go_and_what_is_used_or_kept_stays() {
    let dir = tempfile::tempdir().unwrap();
    let all = ["debug", "next/release", "side/x86_64-pc-windows-msvc/debug"];
    let (running, target) = with_builds(dir.path(), &all).await;
    write(target.join("notes").join("mine.txt"), "no build");
    let tried = target.join("scratch").join("tried");
    write(tried.join("src").join("main.rs"), "fn main() {}");
    write(tried.join("target").join("debug").join(LOCKS[0]), "");
    let made = std::time::SystemTime::now();
    let clear = async |since| crate::unused::clear(&running.core, since).await.unwrap();
    clear(made - Duration::from_secs(3600)).await;
    assert_eq!(
        names(&target),
        ["debug", "next", "notes", "scratch", "side"]
    );

    // Deep in the folder, whose own time stays as it was.
    let used = target.join("debug").join("deps").join("app.rlib");
    let file = File::options().write(true).open(&used).unwrap();
    file.set_modified(made + Duration::from_secs(60)).unwrap();
    drop(file);
    let since = made + Duration::from_secs(30);
    let left = ["debug", "next", "notes", "scratch"];
    clears_to(&target, &left, async || clear(since).await).await;
    let later = made + Duration::from_secs(90);
    clears_to(&target, &left[1..], async || clear(later).await).await;
    until_blocking("the files are deleted", || {
        worktrees::set_aside_in(&target).is_empty()
    });
    assert!(target.join("next/release/deps/app.rlib").exists());
    running.stop(Stop::Quit).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_projects_old_build_stays_while_something_uses_it_or_others_work_is_in_it() {
    let dir = tempfile::tempdir().unwrap();
    let (running, target) = with_builds(dir.path(), &["debug", "release", "side/debug"]).await;
    let repo = target.parent().unwrap().to_path_buf();
    let later = std::time::SystemTime::now() + Duration::from_secs(60);
    let clear = async || crate::unused::clear(&running.core, later).await.unwrap();
    let debug = target.join("debug");

    git(&repo, &["add", "-f", "target/release/deps/app.rlib"]);
    clear().await;
    assert_eq!(names(&target), ["debug", "release", "side"]);
    git(
        &repo,
        &["rm", "-q", "--cached", "target/release/deps/app.rlib"],
    );

    let building = lock(std::slice::from_ref(&debug)).unwrap().unwrap();
    let compared = target.join("side").join("debug").join("compare");
    write(compared.join(".git"), "gitdir: x");
    clears_to(&target, &["debug", "side"], clear).await;
    drop(building);
    clears_to(&target, &["side"], clear).await;

    // What to keep cannot be told.
    fs::remove_dir_all(compared).unwrap();
    let manifest = repo.join("Cargo.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    write(manifest.clone(), &format!("{text}keep-builds = 1\n"));
    clear().await;
    assert_eq!(names(&target), ["side"]);
    write(manifest, &text);
    clears_to(&target, &[], clear).await;
    running.stop(Stop::Quit).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_build_that_was_set_aside_when_the_core_ended_is_deleted_later() {
    let dir = tempfile::tempdir().unwrap();
    let (running, target) = with_builds(dir.path(), &["debug"]).await;
    fs::rename(target.join("debug"), target.join(".deleting-debug")).unwrap();
    write(target.join("debug").join("keep"), "no build");
    let later = std::time::SystemTime::now() + Duration::from_secs(60);
    crate::unused::clear(&running.core, later).await.unwrap();
    assert_eq!(names(&target), ["debug"]);
    until_blocking("the files are deleted", || {
        worktrees::set_aside_in(&target).is_empty()
    });
    running.stop(Stop::Quit).await;
}
