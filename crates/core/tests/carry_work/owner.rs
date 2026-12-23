//! The owner at work in the same repository while a session lands there or a landing is undone.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;

/// Lands with something happening between the plan and the first change.
pub(super) async fn land_while(
    devices: &Devices,
    work: &Work,
    repo: &Path,
    place: LandingPlace,
    meanwhile: impl FnOnce(&WorkUndo),
) -> anyhow::Result<Landed> {
    let to = Landing {
        repo: repo.to_path_buf(),
        place,
    };
    let record = |undo: &WorkUndo| {
        meanwhile(undo);
        Ok(())
    };
    install_recording(&devices.bundle(), work, to, record).await
}

pub(super) fn git_dir(folder: &Path) -> PathBuf {
    git(folder, &["rev-parse", "--absolute-git-dir"]).into()
}

pub(super) fn id(undo: &WorkUndo) -> String {
    let undo = serde_json::to_value(undo).unwrap();
    undo["id"].as_str().unwrap().to_owned()
}

pub(super) fn said(undone: &Undone) -> String {
    undone.left.join("; ")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_saved_while_a_new_worktree_is_undone_is_never_lost() {
    let mut rounds = tokio::task::JoinSet::new();
    for round in 0..10u64 {
        rounds.spawn(async move {
            let autocrlf = LINE_ENDS[round as usize % 2];
            let devices = Devices::with(
                |repo| {
                    for n in 0..150 {
                        write(repo, &format!("many/{n}.txt"), format!("{n}\n"));
                    }
                },
                autocrlf,
                autocrlf,
            );
            let session = devices.worktree("topic");
            let (_, landed) = devices.move_new(&session, "topic").await;
            let file = landed.folder.join("mine.txt");
            let save = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(150 * (round + 1)));
                std::fs::write(file, "mine\n").is_ok()
            });
            let undone = undo(&landed.undo).await.unwrap();
            if save.join().unwrap() && undone.left.is_empty() {
                assert!(landed.folder.join("mine.txt").exists(), "round {round}");
            }
        });
    }
    rounds.join_all().await;
}

#[tokio::test]
async fn an_undo_cut_off_with_the_folder_set_aside_goes_on() {
    for (owners, back) in [(None, false), (Some("mine.txt"), false), (None, true)] {
        let devices = Devices::new();
        let session = devices.worktree("topic");
        let work = devices.send(&session, &devices.laptop).await;
        let before = snapshot(&devices.laptop);
        let landed = devices
            .land(&work, &devices.laptop, new("topic"))
            .await
            .unwrap();
        let aside = landed
            .folder
            .with_file_name(format!(".feresa-undo-{}", id(&landed.undo)));
        std::fs::rename(&landed.folder, &aside).unwrap();
        if let Some(path) = owners {
            write(&aside, path, "mine\n");
        }
        if back {
            write(&landed.folder, "new.txt", "new\n");
        }
        let undone = undo(&landed.undo).await.unwrap();
        assert!(!aside.exists());
        match (owners, back) {
            (Some(path), _) => {
                assert_eq!(files(&landed.folder)[path], b"mine\n");
                assert!(said(&undone).contains("the folder"));
            }
            (None, true) => {
                assert_eq!(files(&landed.folder).len(), 1);
                assert!(said(&undone).contains("the folder"));
                assert_eq!(git(&devices.laptop, &["branch", "--list", "topic"]), "");
            }
            (None, false) => {
                assert_eq!(undone, Undone::default());
                assert!(before == snapshot(&devices.laptop));
            }
        }
    }

    // Neither can take the other's place.
    let devices = Devices::new();
    let session = devices.worktree("topic");
    let (_, landed) = devices.move_new(&session, "topic").await;
    let aside = landed
        .folder
        .with_file_name(format!(".feresa-undo-{}", id(&landed.undo)));
    std::fs::rename(&landed.folder, &aside).unwrap();
    write(&aside, "mine.txt", "mine\n");
    write(&landed.folder, "new.txt", "new\n");
    let undone = undo(&landed.undo).await.unwrap();
    assert_eq!(files(&aside)["mine.txt"], b"mine\n");
    assert_eq!(files(&landed.folder)["new.txt"], b"new\n");
    assert!(undone.left.contains(&the_folder(&landed.folder)));
    assert!(undone.left.contains(&the_folder(&aside)));
}

#[cfg(windows)]
#[tokio::test]
async fn a_worktree_a_program_works_in_stays() {
    use std::os::windows::fs::OpenOptionsExt;
    let devices = Devices::new();
    let session = devices.worktree("topic");
    let (_, landed) = devices.move_new(&session, "topic").await;
    let before = files(&landed.folder);
    let held = std::fs::File::options()
        .read(true)
        .share_mode(7)
        .open(landed.folder.join("readme.md"))
        .unwrap();
    let undone = undo(&landed.undo).await.unwrap();
    assert!(undone.left.contains(&the_folder(&landed.folder)));
    drop(held);
    assert_eq!(files(&landed.folder), before);
    assert_eq!(undo(&landed.undo).await.unwrap(), Undone::default());
    assert!(!landed.folder.exists());
}

/// A program holds the file, so the landing keeps trying, and the owner saves in between.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_file_saved_while_a_landing_waits_for_it_is_kept() {
    use std::os::windows::fs::OpenOptionsExt;
    const SHARE_READ_AND_WRITE: u32 = 3;
    for (held, first) in [("readme.md", "here.txt"), ("kept.txt", "here.txt")] {
        let devices = Devices::new();
        let session = devices.worktree("topic");
        write(&session, "here.txt", "here\n");
        write(&session, "kept.txt", "kept\n");
        let (last, landed) = devices.move_new(&session, "topic").await;
        write(&landed.folder, "readme.md", "worked on there\n");
        std::fs::remove_file(landed.folder.join("here.txt")).unwrap();
        if held == "kept.txt" {
            std::fs::remove_file(landed.folder.join("kept.txt")).unwrap();
        }
        let work = devices.send(&landed.folder, &devices.pc).await;
        let holder = std::fs::File::options()
            .read(true)
            .share_mode(SHARE_READ_AND_WRITE)
            .open(session.join(held))
            .unwrap();
        let (gone, file) = (session.join(first), session.join(held));
        let save = std::thread::spawn(move || {
            go_first();
            wait_until("the first change", Duration::from_millis(1), || {
                !gone.exists()
            });
            std::thread::sleep(Duration::from_millis(150));
            std::fs::write(file, "the owner's\n").unwrap();
            drop(holder);
        });
        let refused = devices
            .land(&work, &devices.pc, back(&session, &last))
            .await
            .unwrap_err();
        assert!(save.join().is_ok(), "{refused:#}");
        assert_eq!(files(&session)[held], b"the owner's\n");
        assert_eq!(files(&session)["here.txt"], b"here\n");
    }
}

#[tokio::test]
async fn a_branch_the_owner_made_or_moved_while_landing_stays() {
    // Made at the very commit that lands.
    let devices = Devices::new();
    let laptop = &devices.laptop;
    let session = devices.worktree("topic");
    write(&session, "a.txt", "a\n");
    commit_all(&session, "a");
    let work = devices.send(&session, laptop).await;
    let topic = "refs/heads/topic";
    let refused = land_while(&devices, &work, laptop, new("topic"), |_| {
        git(laptop, &["update-ref", topic, &work.head]);
    })
    .await;
    let said = format!("{:#}", refused.err().unwrap());
    assert!(said.contains("the branch topic"), "{said}");
    assert_eq!(git(laptop, &["rev-parse", topic]), work.head);
    assert_eq!(git(laptop, &["worktree", "list"]).lines().count(), 1);

    // Pulled forward to it.
    git(laptop, &["update-ref", topic, "main"]);
    let refused = land_while(&devices, &work, laptop, new("topic"), |_| {
        git(laptop, &["switch", "-q", "topic"]);
        git(laptop, &["merge", "-q", "--ff-only", &work.head]);
    })
    .await;
    assert!(refused.is_err());
    assert_eq!(git(laptop, &["rev-parse", topic]), work.head);
    assert_eq!(status(laptop), [""]);

    // Only switched to: moving it would turn the owner's folder into a pile of changes.
    git(laptop, &["switch", "-q", "main"]);
    git(laptop, &["update-ref", topic, "main"]);
    let main = git(laptop, &["rev-parse", "main"]);
    let refused = land_while(&devices, &work, laptop, new("topic"), |_| {
        git(laptop, &["switch", "-q", "topic"]);
    })
    .await;
    assert!(refused.is_err());
    assert_eq!(git(laptop, &["rev-parse", topic]), main);
    assert_eq!(status(laptop), [""]);
}

#[tokio::test]
async fn undo_leaves_a_landed_branch_another_worktree_uses() {
    let devices = Devices::new();
    let laptop = &devices.laptop;
    git(laptop, &["branch", "topic"]);
    let session = devices.worktree("topic");
    write(&session, "a.txt", "a\n");
    commit_all(&session, "a");
    let (work, landed) = devices.move_new(&session, "topic").await;
    git(
        laptop,
        &["switch", "-q", "--ignore-other-worktrees", "topic"],
    );
    let undone = undo(&landed.undo).await.unwrap();
    assert!(said(&undone).contains("the branch topic"));
    assert_eq!(git(laptop, &["rev-parse", "topic"]), work.head);
    assert_eq!(status(laptop), [""]);
}

/// Moves a session back to the PC's project folder on another branch than `main`.
async fn home_on_feature(devices: &Devices) -> (Work, Landed) {
    let pc = &devices.pc;
    let (last, there) = devices.move_new(pc, "main-from-pc").await;
    git(&there.folder, &["switch", "-q", "-c", "feature"]);
    write(&there.folder, "feature.txt", "feature\n");
    commit_all(&there.folder, "feature");
    let work = devices.send(&there.folder, pc).await;
    let home = devices.land(&work, pc, back(pc, &last)).await.unwrap();
    assert_eq!(
        (home.folder.as_path(), home.branch.as_str()),
        (&**pc, "feature")
    );
    (last, home)
}

#[tokio::test]
async fn undo_takes_the_settings_off_a_branch_that_did_not_move() {
    let devices = Devices::new();
    let pc = &devices.pc;
    let (last, there) = devices.move_new(pc, "main-from-pc").await;
    git(&there.folder, &["switch", "-q", "-c", "feature"]);
    write(&there.folder, "loose.txt", "loose\n");
    git(pc, &["branch", "feature"]);
    let work = devices.send(&there.folder, pc).await;
    let before = snapshot(pc);
    let home = devices.land(&work, pc, back(pc, &last)).await.unwrap();
    assert_eq!((home.branch.as_str(), home.made_branch), ("feature", false));
    assert_eq!(undo(&home.undo).await.unwrap(), Undone::default());
    let after = snapshot(pc);
    assert_eq!((after.0, after.4), (before.0, before.4));
    assert_eq!(on(pc), "main");
}

#[tokio::test]
async fn undo_does_not_go_back_to_a_branch_in_use_or_moved() {
    for moved in [true, false] {
        let devices = Devices::new();
        let pc = &devices.pc;
        let (_, home) = home_on_feature(&devices).await;
        if moved {
            git(pc, &["update-ref", "refs/heads/main", "feature"]);
        } else {
            let other = pc.with_file_name("other");
            git(
                pc,
                &["worktree", "add", "-q", other.to_str().unwrap(), "main"],
            );
        }
        let before = files(pc);
        let undone = undo(&home.undo).await.unwrap();
        assert!(undone.left.contains(&the_folder(pc)));
        assert_eq!(files(pc), before);
        assert_eq!(git(pc, &["symbolic-ref", "--short", "HEAD"]), "feature");
        assert_eq!(status(pc), [""]);
    }
}

/// A third device, a clone of the PC's project.
fn tablet(devices: &Devices) -> PathBuf {
    let tablet = devices.pc.parent().unwrap().with_file_name("tablet/app");
    std::fs::create_dir_all(tablet.parent().unwrap()).unwrap();
    let to = tablet.to_str().unwrap();
    git(&devices.pc, &["clone", "-q", ".", to]);
    git(&tablet, &["remote", "remove", "origin"]);
    settle_config(&tablet, "false");
    tablet
}

pub(super) fn on(folder: &Path) -> String {
    git(folder, &["symbolic-ref", "--short", "HEAD"])
}

#[tokio::test]
async fn a_branch_renamed_there_is_renamed_here() {
    for over_a_third in [false, true] {
        let devices = Devices::new();
        let pc = &devices.pc;
        let session = devices.worktree("topic");
        git(&session, &["config", "branch.topic.description", "mine"]);
        // Taken there, so the session has to go by a number.
        git(&devices.laptop, &["switch", "-q", "-c", "topic"]);
        let (last, landed) = devices.move_new(&session, "topic").await;
        assert_eq!(landed.branch, "topic-2");
        git(&landed.folder, &["branch", "-m", "better"]);
        write(&landed.folder, "a.txt", "a\n");
        commit_all(&landed.folder, "a");
        let mut from = landed.folder;
        if over_a_third {
            let tablet = tablet(&devices);
            let work = devices.send(&from, &tablet).await;
            from = devices
                .land(&work, &tablet, new("better"))
                .await
                .unwrap()
                .folder;
        }
        let work = devices.send(&from, pc).await;
        let before = snapshot(pc);
        let home = devices
            .land(&work, pc, back(&session, &last))
            .await
            .unwrap();
        assert_eq!(home.folder, session);
        assert_eq!((home.branch.as_str(), home.made_branch), ("better", false));
        assert_eq!(on(&session), "better");
        assert_eq!(git(pc, &["branch", "--list", "topic"]), "");
        assert_eq!(git(pc, &["config", "branch.better.description"]), "mine");
        assert_eq!(undo(&home.undo).await.unwrap(), Undone::default());
        assert!(before == snapshot(pc));
        assert_eq!(on(&session), "topic");
    }
}

#[tokio::test]
async fn a_name_made_up_there_does_not_come_back() {
    let devices = Devices::new();
    let session = devices.worktree("topic");
    git(&devices.laptop, &["switch", "-q", "-c", "topic"]);
    let (last, landed) = devices.move_new(&session, "topic").await;
    assert_eq!(landed.branch, "topic-2");
    let work = devices.send(&landed.folder, &devices.pc).await;
    let home = devices
        .land(&work, &devices.pc, back(&session, &last))
        .await
        .unwrap();
    assert_eq!(
        (home.branch.as_str(), on(&session).as_str()),
        ("topic", "topic")
    );

    // Nor does the project folder's own branch take another name.
    let pc = &devices.pc;
    let (last, landed) = devices.move_new(pc, "main-from-pc").await;
    git(&landed.folder, &["branch", "-m", "better"]);
    let work = devices.send(&landed.folder, pc).await;
    let home = devices.land(&work, pc, back(pc, &last)).await.unwrap();
    assert_eq!((home.branch.as_str(), on(pc).as_str()), ("main", "main"));
}

#[tokio::test]
async fn a_branch_changed_over_a_third_device_leaves_the_old_one() {
    let devices = Devices::new();
    let pc = &devices.pc;
    let session = devices.worktree("topic");
    write(&session, "a.txt", "a\n");
    commit_all(&session, "a");
    let (last, landed) = devices.move_new(&session, "topic").await;
    git(&landed.folder, &["switch", "-q", "-c", "feature", "main"]);
    write(&landed.folder, "b.txt", "b\n");
    commit_all(&landed.folder, "b");
    let tablet = tablet(&devices);
    let work = devices.send(&landed.folder, &tablet).await;
    let there = devices.land(&work, &tablet, new("feature")).await.unwrap();
    let work = devices.send(&there.folder, pc).await;
    let home = devices
        .land(&work, pc, back(&session, &last))
        .await
        .unwrap();
    assert_eq!(home.folder, session);
    assert_eq!((home.branch.as_str(), home.made_branch), ("feature", true));
    assert_eq!(git(pc, &["rev-parse", "topic"]), last.head);
}

#[tokio::test]
async fn a_copied_branch_is_another_branch() {
    let devices = Devices::new();
    let session = devices.worktree("topic");
    let (last, landed) = devices.move_new(&session, "topic").await;
    git(&landed.folder, &["branch", "-c", "topic", "copy"]);
    git(&landed.folder, &["switch", "-q", "copy"]);
    write(&landed.folder, "a.txt", "a\n");
    commit_all(&landed.folder, "a");
    let work = devices.send(&landed.folder, &devices.pc).await;
    let home = devices
        .land(&work, &devices.pc, back(&session, &last))
        .await
        .unwrap();
    assert_eq!((home.branch.as_str(), home.made_branch), ("copy", true));
    assert_eq!(git(&devices.pc, &["rev-parse", "topic"]), last.head);
}

#[tokio::test]
async fn an_index_lock_is_removed_only_when_the_landing_left_it() {
    for ours in [true, false] {
        let devices = Devices::new();
        let session = devices.worktree("topic");
        write(&session, "here.txt", "here\n");
        let (last, work, _) = there_and_worked(&devices, &session, "topic").await;
        let before = (files(&session), status(&session));
        let (landed, record) =
            land_recorded(&devices, &work, &devices.pc, back(&session, &last)).await;
        let git_dir = git_dir(&session);
        let theirs = b"theirs";
        if ours {
            let ours = format!("feresa {}\n", id(&landed.undo));
            write(&git_dir, "index.lock", ours);
            assert_eq!(undo(&record).await.unwrap(), Undone::default());
            assert_eq!((files(&session), status(&session)), before);
            let left: Vec<_> = std::fs::read_dir(&git_dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .filter(|name| name.contains("feresa") || name.contains("lock"))
                .collect();
            assert_eq!(left, [""; 0]);
        } else {
            write(&git_dir, "index.lock", theirs);
            let after = files(&session);
            assert!(undo(&record).await.is_err());
            assert_eq!(std::fs::read(git_dir.join("index.lock")).unwrap(), theirs);
            assert_eq!(files(&session), after);
        }
    }
}

#[tokio::test]
async fn staging_done_while_landing_is_kept() {
    for autocrlf in LINE_ENDS {
        let devices = Devices::set(autocrlf);
        let session = devices.worktree("topic");
        write(&session, "loose.txt", "loose\n");
        let (last, landed) = devices.move_new(&session, "topic").await;
        write(&landed.folder, "readme.md", "there\n");
        let work = devices.send(&landed.folder, &devices.pc).await;
        let before = files(&session);
        let refused = land_while(&devices, &work, &devices.pc, back(&session, &last), |_| {
            git(&session, &["add", "loose.txt"]);
        })
        .await;
        assert!(refused.is_err());
        assert_eq!(status(&session), ["", "A  loose.txt"]);
        assert_eq!(files(&session), before);
    }
}

#[tokio::test]
async fn a_worktree_git_had_only_begun_is_cleaned_up() {
    let devices = Devices::new();
    let session = devices.worktree("topic");
    let work = devices.send(&session, &devices.laptop).await;
    let (landed, record) = land_recorded(&devices, &work, &devices.laptop, new("topic")).await;
    let admin = git_dir(&landed.folder);
    assert_eq!(undo(&landed.undo).await.unwrap(), Undone::default());
    assert!(!admin.exists());
    write(&admin, "locked", id(&record));
    assert_eq!(undo(&record).await.unwrap(), Undone::default());
    assert!(!admin.exists());
}

#[tokio::test]
async fn another_origin_gives_no_upstream() {
    let (devices, session) = pushed_topic();
    let laptop = &devices.laptop;
    let known = git(laptop, &["remote", "get-url", "origin"]);
    let refs = git(laptop, &["for-each-ref", "refs/remotes"]);
    let fork = known.replace("origin.git", "fork.git");
    git(laptop, &["remote", "set-url", "origin", &fork]);
    let (_, landed) = devices.move_new(&session, "topic").await;
    assert_eq!(standing(&landed.folder), "## topic");
    assert_eq!(git(laptop, &["for-each-ref", "refs/remotes"]), refs);
    undo(&landed.undo).await.unwrap();

    // The same place written another way.
    for (there, here) in [
        (
            "https://me:secret@example.com/acme/app.git",
            "https://example.com/acme/app",
        ),
        ("git@example.com:acme/app", "git@example.com:acme/app.git/"),
    ] {
        git(&session, &["remote", "set-url", "origin", there]);
        git(laptop, &["remote", "set-url", "origin", here]);
        let (work, landed) = devices.move_new(&session, "topic").await;
        assert!(standing(&landed.folder).starts_with("## topic...origin/topic"));
        let notes = git(&session, &["cat-file", "commit", &work.work]);
        assert!(!notes.contains("secret") && !notes.contains("example.com"));
        undo(&landed.undo).await.unwrap();
    }
}

#[tokio::test]
async fn everything_that_stays_with_a_worktree_is_named() {
    let (devices, session) = pushed_topic();
    let deep = format!("{}/end.txt", ["a-folder-with-a-long-name"; 12].join("/"));
    write(&session, &deep, "deep\n");
    let (_, landed) = devices.move_new(&session, "topic").await;
    write(&landed.folder, "mine.txt", "mine\n");
    let left = undo(&landed.undo).await.unwrap().left;
    assert!(left.contains(&the_folder(&landed.folder)));
    let has = |what: &str| left.iter().any(|it| it.contains(what));
    assert!(has("the branch topic"), "{left:?}");
    assert!(has("origin/topic"), "{left:?}");
    assert_eq!(has("core.longpaths"), cfg!(windows), "{left:?}");
}
