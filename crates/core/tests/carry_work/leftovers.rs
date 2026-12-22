//! What a landing or an undo cannot take away again, or finds it cannot tell, is said and not
//! passed over.

use std::path::Path;

use super::owner::{git_dir, id, on, said};
use super::*;

/// A session whose branch comes home as `better`, with work but no new commit.
async fn renamed_without_a_commit(devices: &Devices) -> (PathBuf, Work, Work) {
    let session = devices.worktree("topic");
    write(&session, "loose.txt", "loose\n");
    let (last, landed) = devices.move_new(&session, "topic").await;
    git(&landed.folder, &["branch", "-m", "better"]);
    write(&landed.folder, "loose.txt", "changed there\n");
    let work = devices.send(&landed.folder, &devices.pc).await;
    (session, last, work)
}

/// Lands, and leaves the mark a landing cut off after this step would have left.
async fn cut_off_after(
    devices: &Devices,
    work: &Work,
    folder: &Path,
    last: &Work,
    step: &str,
) -> WorkUndo {
    let (_, record) = land_recorded(devices, work, &devices.pc, back(folder, last)).await;
    write(
        &git_dir(folder),
        "feresa-landing",
        format!("{}\n{step}\n", id(&record)),
    );
    record
}

#[tokio::test]
async fn a_branch_left_renamed_goes_back_unless_somebody_is_on_it() {
    for in_use in [false, true] {
        let devices = Devices::new();
        let pc = &devices.pc;
        let (session, last, work) = renamed_without_a_commit(&devices).await;
        let before = files(&session);
        let record = cut_off_after(&devices, &work, &session, &last, "head").await;
        git(&session, &["switch", "-q", "-c", "other"]);
        if in_use {
            git(pc, &["switch", "-q", "better"]);
        }
        let undone = undo(&record).await.unwrap();
        assert_eq!(files(&session), before);
        assert_eq!(on(&session), "other");
        let branches = git(pc, &["branch", "--format=%(refname:short)"]);
        if in_use {
            assert_eq!(on(pc), "better");
            let left = said(&undone);
            assert!(
                left.contains("the branch better, which was topic"),
                "{left}"
            );
        } else {
            assert_eq!(branches, "main\nother\ntopic");
            assert_eq!(undone, Undone::default());
        }
    }
}

#[tokio::test]
async fn what_stays_is_named_when_the_folder_is_gone() {
    let devices = Devices::new();
    let (session, last, work) = renamed_without_a_commit(&devices).await;
    let place = back(&session, &last);
    let (_, record) = land_recorded(&devices, &work, &devices.pc, place).await;
    std::fs::remove_dir_all(&session).unwrap();
    let left = said(&undo(&record).await.unwrap());
    assert!(
        left.contains("the branch better, which was topic"),
        "{left}"
    );
    assert!(
        left.contains("the settings Feresa keeps for better"),
        "{left}"
    );
}

#[tokio::test]
async fn a_folder_left_on_another_branch_is_named() {
    let devices = Devices::new();
    let pc = &devices.pc;
    let (last, there) = devices.move_new(pc, "main-from-pc").await;
    git(&there.folder, &["switch", "-q", "-c", "feature"]);
    write(&there.folder, "loose.txt", "loose\n");
    git(pc, &["branch", "feature"]);
    let work = devices.send(&there.folder, pc).await;
    let record = cut_off_after(&devices, &work, pc, &last, "head").await;
    let tree = git(pc, &["rev-parse", "main^{tree}"]);
    let theirs = git(pc, &["commit-tree", "-p", "main", "-m", "theirs", &tree]);
    git(pc, &["merge", "-q", "--no-ff", "--no-commit", &theirs]);
    let undone = undo(&record).await.unwrap();
    assert_eq!(on(pc), "feature");
    let left = said(&undone);
    assert!(
        left.contains("on the branch feature instead of main"),
        "{left}"
    );
    assert!(!files(pc).contains_key("loose.txt"));
}

/// A folder in the way of the mark cannot be read as one, whoever runs the test.
#[tokio::test]
async fn a_mark_that_cannot_be_read_is_not_a_landing_that_never_began() {
    let devices = Devices::new();
    let session = devices.worktree("topic");
    write(&session, "here.txt", "here\n");
    let (last, work, _) = there_and_worked(&devices, &session, "topic").await;
    let before = files(&session);
    let home = devices
        .land(&work, &devices.pc, back(&session, &last))
        .await
        .unwrap();
    let (_, there) = devices.move_new(&session, "again").await;
    for (folder, way_back) in [(&session, &home.undo), (&there.folder, &there.undo)] {
        let mark = git_dir(folder).join("feresa-landing");
        let aside = mark.with_file_name("aside");
        std::fs::rename(&mark, &aside).unwrap();
        std::fs::create_dir(&mark).unwrap();
        assert!(undo(way_back).await.is_err());
        std::fs::remove_dir(&mark).unwrap();
        std::fs::rename(&aside, &mark).unwrap();
        assert_eq!(undo(way_back).await.unwrap(), Undone::default());
    }
    assert_eq!(files(&session), before);
    assert!(!there.folder.exists());
}

#[tokio::test]
async fn a_deletion_the_owner_committed_stays() {
    for autocrlf in LINE_ENDS {
        let devices = Devices::set(autocrlf);
        let session = devices.worktree("topic");
        write(&session, "loose.txt", "loose\n");
        let (last, landed) = devices.move_new(&session, "topic").await;
        std::fs::remove_file(landed.folder.join("readme.md")).unwrap();
        std::fs::remove_file(landed.folder.join("loose.txt")).unwrap();
        let work = devices.send(&landed.folder, &devices.pc).await;
        let record = cut_off_after(&devices, &work, &session, &last, "long paths").await;
        git(&session, &["commit", "-q", "-a", "-m", "the owner's"]);
        let undone = undo(&record).await.unwrap();
        assert_eq!(status(&session), ["", "?? loose.txt"]);
        assert!(said(&undone).contains("readme.md"), "{undone:?}");
        assert!(!said(&undone).contains("loose.txt"), "{undone:?}");
        let old = format!("{}:readme.md", undone.kept[0]);
        assert_eq!(git(&devices.pc, &["show", &old]).trim_end(), "hello");
    }
}

#[tokio::test]
async fn a_worktree_whose_log_cannot_be_read_stays() {
    for in_the_way in [true, false] {
        let devices = Devices::new();
        let session = devices.worktree("topic");
        let (_, landed) = devices.move_new(&session, "topic").await;
        let log = git_dir(&landed.folder).join("logs/HEAD");
        std::fs::remove_file(&log).unwrap();
        if in_the_way {
            std::fs::create_dir(&log).unwrap();
        } else {
            // Git fails when asked for the log instead.
            git(&devices.laptop, &["update-ref", "-d", "refs/heads/topic"]);
        }
        let undone = undo(&landed.undo).await.unwrap();
        assert!(undone.left.contains(&the_folder(&landed.folder)));
        assert!(landed.folder.join("readme.md").exists());
    }
}

#[tokio::test]
async fn rules_that_cannot_be_read_are_not_no_rules() {
    let devices = Devices::with(
        |repo| write(repo, ".gitattributes", "*.psd filter=lfs\n"),
        "false",
        "false",
    );
    let pc = &devices.pc;
    std::fs::remove_file(pc.join(".gitattributes")).unwrap();
    names(&refuse_reason(pc).await.unwrap().unwrap(), &["LFS"]);
    let blob = git(pc, &["rev-parse", ":.gitattributes"]);
    let object = pc.join(".git/objects").join(&blob[..2]).join(&blob[2..]);
    let mut about = object.metadata().unwrap().permissions();
    #[expect(clippy::permissions_set_readonly_false, reason = "a throwaway object")]
    about.set_readonly(false);
    std::fs::set_permissions(&object, about).unwrap();
    std::fs::remove_file(object).unwrap();
    assert!(refuse_reason(pc).await.is_err());
}

/// Opens the lock as soon as it is there, so that nobody can delete it, until told to let go.
#[cfg(windows)]
fn hold_lock(
    git_dir: &Path,
    share: u32,
    until: impl FnOnce() + Send + 'static,
) -> std::thread::JoinHandle<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
    };
    let lock = git_dir.join("index.lock");
    let (ready, started) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        // The lock is there only for a moment, which a busy machine would let pass.
        // SAFETY: the handle stands for this very thread and needs no closing.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
        ready.send(()).unwrap();
        let held = loop {
            let open = std::fs::File::options()
                .access_mode(0x8000_0000)
                .share_mode(share)
                .open(&lock);
            match open {
                Ok(held) => break held,
                Err(_) => std::thread::sleep(std::time::Duration::from_micros(200)),
            }
        };
        until();
        drop(held);
    });
    started.recv().unwrap();
    holder
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_lock_held_for_a_moment_goes_all_the_same() {
    let devices = Devices::new();
    let session = devices.worktree("topic");
    write(&session, "here.txt", "here\n");
    let (last, work, _) = there_and_worked(&devices, &session, "topic").await;
    let git_dir = git_dir(&session);
    let mark = git_dir.join("feresa-landing");
    let landed = move || {
        while !std::fs::read_to_string(&mark).is_ok_and(|mark| mark.contains("landed")) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        std::thread::sleep(std::time::Duration::from_millis(400));
    };
    let holder = hold_lock(&git_dir, 3, landed);
    let home = devices
        .land(&work, &devices.pc, back(&session, &last))
        .await
        .unwrap();
    holder.join().unwrap();
    assert!(!git_dir.join("index.lock").exists());
    git(&session, &["commit", "-q", "--allow-empty", "-m", "mine"]);
    assert_eq!(home.folder, session);
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_lock_that_will_not_go_is_named_and_cleared_later() {
    // With and without others being able to read it.
    for share in [3, 0] {
        let devices = Devices::new();
        let pc = &devices.pc;
        let session = devices.worktree("topic");
        write(&session, "here.txt", "here\n");
        let (last, work, _) = there_and_worked(&devices, &session, "topic").await;
        let before = files(&session);
        let git_dir = git_dir(&session);
        let lock: PathBuf = git_dir.join("index.lock").components().collect();
        let lock = format!("the lock {}", lock.display());
        let commit = ["commit", "-q", "--allow-empty", "-m", "mine"];

        let hold = || {
            let (let_go, told) = std::sync::mpsc::channel::<()>();
            let (has_it, held) = std::sync::mpsc::channel::<()>();
            let holder = hold_lock(&git_dir, share, move || {
                has_it.send(()).unwrap();
                told.recv().unwrap();
            });
            (let_go, holder, held)
        };
        let (let_go, holder, held) = hold();
        let home = devices.land(&work, pc, back(&session, &last)).await;
        let home = home.unwrap();
        held.try_recv().expect("the lock was held");
        assert_eq!(home.left, [&*lock]);
        assert!(!git_output(&session, &commit).status.success());
        assert_eq!(clear_locks(pc).await.unwrap(), [&*lock]);
        assert!(undo(&home.undo).await.is_err());
        let_go.send(()).unwrap();
        holder.join().unwrap();
        assert_eq!(clear_locks(pc).await.unwrap(), [""; 0]);

        let (let_go, holder, held) = hold();
        let undone = undo(&home.undo).await.unwrap();
        held.try_recv().expect("the lock was held");
        assert_eq!(undone.left, [&*lock]);
        assert_eq!(files(&session), before);
        let_go.send(()).unwrap();
        holder.join().unwrap();
        assert_eq!(clear_locks(pc).await.unwrap(), [""; 0]);
        git(&session, &commit);
    }
}

#[tokio::test]
async fn only_locks_left_behind_are_cleared() {
    let devices = Devices::new();
    let (pc, session) = (&devices.pc, devices.worktree("topic"));
    let lock = git_dir(&session).join("index.lock");
    write(pc, ".git/index.lock", "");
    let ours = "feresa 01997a5e-8c5b-7000-8000-000000000000\n";
    std::fs::write(&lock, ours).unwrap();
    assert_eq!(clear_locks(pc).await.unwrap(), [""; 0]);
    assert!(!lock.exists());
    assert!(pc.join(".git/index.lock").exists());
}

/// Runs the work until this long after it locked the index, then drops it.
async fn cut_short(work: impl Future, lock: &Path, after: u64) {
    let locked = async {
        while !lock.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(after)).await;
    };
    tokio::select! {
        _ = work => {}
        () = locked => {}
    }
}

#[tokio::test]
async fn a_landing_and_an_undo_dropped_half_way_leave_no_lock_and_are_undone() {
    for (round, after) in [0, 250, 700, 1500].into_iter().enumerate() {
        let devices = Devices::set(LINE_ENDS[round % 2]);
        let session = devices.worktree("topic");
        write(&session, "here.txt", "here\n");
        write(&session, "staged.txt", "staged\n");
        git(&session, &["add", "staged.txt"]);
        let (last, work, _) = there_and_worked(&devices, &session, "topic").await;
        let state = || {
            let refs = ["for-each-ref", "refs/heads", "refs/feresa/kept"];
            (files(&session), status(&session), git(&devices.pc, &refs))
        };
        let before = state();
        let git_dir = git_dir(&session);
        let lock = git_dir.join("index.lock");
        let mut record = None;
        let place = back(&session, &last);
        let landing = owner::land_while(&devices, &work, &devices.pc, place, |undo| {
            record = Some(undo.clone());
        });
        cut_short(landing, &lock, after).await;
        assert!(!lock.exists(), "landing, {after}");
        let record = record.unwrap();
        cut_short(undo(&record), &lock, after).await;
        assert!(!lock.exists(), "undo, {after}");
        assert_eq!(undo(&record).await.unwrap(), Undone::default(), "{after}");
        assert_eq!(state(), before, "{after}");
        let ours = std::fs::read_dir(&git_dir).unwrap().flatten();
        let ours = ours.filter(|it| it.file_name().to_string_lossy().contains("feresa"));
        assert_eq!(ours.count(), 0, "{after}");
    }
}
