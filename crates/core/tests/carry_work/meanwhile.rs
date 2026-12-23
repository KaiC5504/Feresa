//! What the owner does to branches, commits and settings around a landing, which its files alone
//! do not show.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use super::owner::{git_dir, land_while, on, said};
use super::*;

/// Commits without a branch in a landed worktree, which leaves only its own log to know it.
fn commit_detached(folder: &Path) -> Option<String> {
    let run = |args: &[&str]| {
        // Run from beside it, as Windows cannot move a folder git works in.
        let folder = ["-C", folder.to_str().unwrap()];
        let output = git_output(&std::env::temp_dir(), &[&folder, args].concat());
        let said = String::from_utf8(output.stdout).unwrap();
        output.status.success().then(|| said.trim().to_owned())
    };
    run(&["switch", "-q", "--detach"])?;
    run(&["commit", "-q", "--allow-empty", "-m", "the owner's"])?;
    Some(run(&["rev-parse", "HEAD"]).unwrap())
}

/// Commits as other programs do, without git's lock on the index.
fn commit_past_the_lock(landed: &Landed) -> Option<String> {
    let tree = format!("{}^{{tree}}", landed.branch);
    let repo = landed.folder.join(".git");
    let folder = ["-C", landed.folder.to_str().unwrap()];
    let run = |args: &[&str]| {
        let output = git_output(&std::env::temp_dir(), &[&folder[..], args].concat());
        let said = String::from_utf8(output.stdout).unwrap();
        output.status.success().then(|| said.trim().to_owned())
    };
    repo.exists().then_some(())?;
    let made = run(&[
        "commit-tree",
        "-m",
        "the owner's",
        "-p",
        &landed.branch,
        &tree,
    ])?;
    run(&["update-ref", "--no-deref", "HEAD", &made])?;
    Some(made)
}

fn logged(folder: &Path, commit: &str) -> bool {
    folder.exists() && git(folder, &["log", "-g", "--format=%H"]).contains(commit)
}

pub(super) type Check = Box<dyn FnOnce(&Undone)>;

/// Undoes a landing in a new worktree over and over, with `act` at a later moment each time, until
/// the folder is out of reach by then. What `act` did, it answers with a check of the undo.
pub(super) async fn at_each_moment(
    autocrlf: &str,
    act: impl Fn(&Landed) -> Option<Check> + Clone + 'static,
) {
    let devices = Devices::set(autocrlf);
    let session = devices.worktree("topic");
    for n in 0.. {
        let (_, landed) = devices.move_new(&session, &format!("topic-{n}")).await;
        let landed = Rc::new(landed);
        let came = Rc::new(RefCell::new(None));
        let (mut moment, act, to, slot) = (0, act.clone(), landed.clone(), came.clone());
        let at_nth = move |_| {
            if moment == n {
                slot.replace(to.folder.exists().then(|| act(&to)));
            }
            moment += 1;
        };
        let undone = meanwhile(at_nth, undo(&landed.undo)).await.unwrap();
        let Some(did) = came.take() else {
            assert!(n > 3, "only {n} moments");
            return;
        };
        did.expect("nothing kept it from acting")(&undone);
    }
}

async fn commit_at_each_moment(autocrlf: &str) {
    let commit = |landed: &Landed| {
        let refused = commit_detached(&landed.folder).is_none();
        assert!(refused, "git has no lock on the index");
        let commit = commit_past_the_lock(landed)?;
        let folder = landed.folder.clone();
        Some(Box::new(move |undone: &Undone| {
            assert!(logged(&folder, &commit));
            assert!(undone.left.contains(&the_folder(&folder)));
        }) as Check)
    };
    at_each_moment(autocrlf, commit).await;
}

#[tokio::test]
async fn a_commit_made_while_a_new_worktree_is_undone_is_never_lost() {
    commit_at_each_moment("false").await;
}

#[tokio::test]
async fn a_commit_made_while_a_new_worktree_is_undone_is_never_lost_with_autocrlf() {
    commit_at_each_moment("true").await;
}

#[tokio::test]
async fn a_worktree_with_a_commit_only_its_log_knows_stays() {
    let devices = Devices::new();
    let session = devices.worktree("topic");
    let (_, landed) = devices.move_new(&session, "topic").await;
    let commit = commit_detached(&landed.folder).unwrap();
    git(&landed.folder, &["switch", "-q", "topic"]);
    let undone = undo(&landed.undo).await.unwrap();
    assert!(undone.left.contains(&the_folder(&landed.folder)));
    assert!(logged(&landed.folder, &commit));
}

#[tokio::test]
async fn a_worktree_the_owner_or_git_locked_stays() {
    for by_owner in [true, false] {
        let devices = Devices::new();
        let session = devices.worktree("topic");
        let (_, landed) = devices.move_new(&session, "topic").await;
        if by_owner {
            let folder = landed.folder.to_str().unwrap();
            git(&devices.laptop, &["worktree", "lock", folder]);
        } else {
            write(&git_dir(&landed.folder), "index.lock", "");
        }
        let undone = undo(&landed.undo).await.unwrap();
        assert!(undone.left.contains(&the_folder(&landed.folder)));
        assert!(landed.folder.join("readme.md").exists());
    }
}

/// A session called `from` on the PC comes home from the laptop as `to`.
async fn home_renamed(devices: &Devices, from: &str, to: &str) -> (PathBuf, Work, Landed) {
    let session = devices.pc.with_file_name("session");
    let folder = session.to_str().unwrap();
    git(&devices.pc, &["worktree", "add", "-q", "-b", from, folder]);
    write(&session, "loose.txt", "loose\n");
    let (last, landed) = devices.move_new(&session, from).await;
    git(&landed.folder, &["branch", "-M", from, to]);
    write(&landed.folder, "a.txt", "a\n");
    commit_all(&landed.folder, "a");
    let work = devices.send(&landed.folder, &devices.pc).await;
    let home = devices
        .land(&work, &devices.pc, back(&session, &last))
        .await
        .unwrap();
    assert_eq!(home.folder, session);
    (session, last, home)
}

#[tokio::test]
async fn undo_does_not_rename_a_branch_another_worktree_uses() {
    let devices = Devices::new();
    let pc = &devices.pc;
    let (session, _, home) = home_renamed(&devices, "topic", "better").await;
    git(pc, &["switch", "-q", "--ignore-other-worktrees", "better"]);
    let before = files(&session);
    let undone = undo(&home.undo).await.unwrap();
    assert!(undone.left.contains(&the_folder(&session)));
    assert_eq!((on(pc), on(&session)), ("better".into(), "better".into()));
    assert_eq!(status(pc), [""]);
    assert_eq!(files(&session), before);
}

#[tokio::test]
async fn a_new_name_may_be_close_to_the_old_one() {
    for (from, to) in [("topic", "Topic"), ("topic", "topic/a"), ("fix/a", "fix")] {
        let devices = Devices::new();
        let pc = &devices.pc;
        let branches = || git(pc, &["branch", "--format=%(refname:short)"]);
        let (session, last, home) = home_renamed(&devices, from, to).await;
        assert_eq!((home.branch.as_str(), on(&session).as_str()), (to, to));
        assert_eq!(branches().lines().count(), 2, "{}", branches());
        assert_eq!(undo(&home.undo).await.unwrap(), Undone::default(), "{to}");
        assert_eq!(on(&session), from);
        assert_eq!(git(&session, &["rev-parse", "HEAD"]), last.head);
        assert_eq!(status(&session), ["", "?? loose.txt"]);
        assert!(branches().lines().any(|it| it == from), "{}", branches());
        assert_eq!(branches().lines().count(), 2, "{}", branches());
    }
}

/// A session with something staged and two loose files, one changed and one deleted there. The
/// changed one has the line ends an editor gives it under the setting.
async fn staged_and_loose(devices: &Devices, commit_there: bool) -> (PathBuf, Work, Work) {
    let session = devices.worktree("topic");
    let windows = git(&session, &["config", "core.autocrlf"]) == "true";
    let end = if windows { "\r\n" } else { "\n" };
    write(&session, "staged.txt", "staged\n");
    git(&session, &["add", "staged.txt"]);
    write(&session, "loose.txt", format!("loose{end}"));
    write(&session, "gone.txt", "gone\n");
    let (last, landed) = devices.move_new(&session, "topic").await;
    write(&landed.folder, "loose.txt", format!("changed there{end}"));
    std::fs::remove_file(landed.folder.join("gone.txt")).unwrap();
    if commit_there {
        git(&landed.folder, &["commit", "-q", "-m", "there"]);
    }
    let work = devices.send(&landed.folder, &devices.pc).await;
    (session, last, work)
}

#[tokio::test]
async fn a_commit_made_as_a_landing_begins_stops_it() {
    for (commit_there, autocrlf) in [(true, "true"), (false, "false")] {
        let devices = Devices::set(autocrlf);
        let (session, last, work) = staged_and_loose(&devices, commit_there).await;
        let written = || session.join("loose.txt").metadata().unwrap().modified();
        let before = (files(&session), written().unwrap());
        let mut commit = None;
        let landed = land_while(&devices, &work, &devices.pc, back(&session, &last), |_| {
            git(&session, &["commit", "-q", "-m", "the owner's"]);
            commit = Some(git(&session, &["rev-parse", "HEAD"]));
        })
        .await;
        assert!(landed.is_err(), "{commit_there}");
        assert_eq!((files(&session), written().unwrap()), before);
        assert_eq!(git(&session, &["rev-parse", "HEAD"]), commit.unwrap());
        assert_eq!(status(&session), ["", "?? gone.txt", "?? loose.txt"]);
    }
}

/// As a landing cut off after its last file leaves the place.
async fn cut_off(devices: &Devices, session: &Path, last: &Work, work: &Work) -> WorkUndo {
    let git_dir = git_dir(session);
    let index = std::fs::read(git_dir.join("index")).unwrap();
    let (_, record) = land_recorded(devices, work, &devices.pc, back(session, last)).await;
    git(&devices.pc, &["update-ref", "refs/heads/topic", &last.head]);
    std::fs::write(git_dir.join("index"), index).unwrap();
    let id = owner::id(&record);
    write(&git_dir, "feresa-landing", format!("{id}\n"));
    record
}

#[tokio::test]
async fn files_go_back_under_a_branch_the_owner_moved() {
    for autocrlf in LINE_ENDS {
        let devices = Devices::set(autocrlf);
        let (session, last, work) = staged_and_loose(&devices, true).await;
        let before = files(&session);
        let record = cut_off(&devices, &session, &last, &work).await;
        git(&session, &["commit", "-q", "-m", "the owner's"]);
        let commit = git(&session, &["rev-parse", "HEAD"]);
        undo(&record).await.unwrap();
        assert_eq!(files(&session), before);
        assert_eq!(git(&session, &["rev-parse", "topic"]), commit);
        assert_eq!(status(&session), ["", "?? gone.txt", "?? loose.txt"]);
    }
}

#[tokio::test]
async fn files_the_owner_committed_since_stay() {
    for autocrlf in LINE_ENDS {
        let devices = Devices::set(autocrlf);
        let (session, last, work) = staged_and_loose(&devices, true).await;
        let record = cut_off(&devices, &session, &last, &work).await;
        commit_all(&session, "the owner's");
        let after = files(&session);
        let undone = undo(&record).await.unwrap();
        assert_eq!(files(&session)["loose.txt"], after["loose.txt"]);
        assert!(said(&undone).contains("loose.txt"));
        let old = format!("{}:loose.txt", undone.kept[0]);
        assert_eq!(git(&devices.pc, &["show", &old]), "loose");
    }
}

#[tokio::test]
async fn what_cannot_go_back_is_kept_where_no_pack_overwrites_it() {
    for autocrlf in LINE_ENDS {
        let devices = Devices::set(autocrlf);
        let (session, last, work) = staged_and_loose(&devices, true).await;
        let record = cut_off(&devices, &session, &last, &work).await;
        write(&session, "loose.txt", "the owner's\n");
        let undone = undo(&record).await.unwrap();
        assert_eq!(files(&session)["loose.txt"], b"the owner's\n");
        assert_eq!(files(&session)["gone.txt"], b"gone\n");
        assert!(said(&undone).contains("loose.txt"));
        devices.send(&session, &devices.laptop).await;
        let old = format!("{}:loose.txt", undone.kept[0]);
        assert_eq!(git(&devices.pc, &["show", &old]), "loose");

        // The same for a whole place that stays.
        let devices = Devices::set(autocrlf);
        let (session, last, work) = staged_and_loose(&devices, true).await;
        let home = devices
            .land(&work, &devices.pc, back(&session, &last))
            .await
            .unwrap();
        write(&session, "mine.txt", "mine\n");
        let undone = undo(&home.undo).await.unwrap();
        devices.send(&session, &devices.laptop).await;
        let old = format!("{}:loose.txt", undone.kept[0]);
        assert_eq!(git(&devices.pc, &["show", &old]), "loose");
    }
}

#[tokio::test]
async fn what_stays_with_a_branch_is_named_without_its_worktree() {
    let (devices, session) = pushed_topic();
    let laptop = &devices.laptop;
    let (_, landed) = devices.move_new(&session, "topic").await;
    git(
        laptop,
        &["switch", "-q", "--ignore-other-worktrees", "topic"],
    );
    let undone = undo(&landed.undo).await.unwrap();
    assert!(!landed.folder.exists());
    let left = &undone.left;
    let has = |what: &str| left.iter().any(|it| it.contains(what));
    assert!(has("the branch topic"), "{left:?}");
    assert!(has("origin/topic as the upstream"), "{left:?}");
    assert!(has("the remote branch origin/topic"), "{left:?}");
}

#[tokio::test]
async fn a_branch_in_use_by_another_spelling_is_in_use() {
    let devices = Devices::new();
    let laptop = &devices.laptop;
    if git(laptop, &["config", "core.ignorecase"]) != "true" {
        return;
    }
    let session = devices.worktree("topic");
    write(&session, "a.txt", "a\n");
    commit_all(&session, "a");
    git(laptop, &["branch", "topic"]);
    let main = git(laptop, &["rev-parse", "main"]);
    let work = devices.send(&session, laptop).await;
    let landed = land_while(&devices, &work, laptop, new("topic"), |_| {
        git(laptop, &["switch", "-q", "TOPIC"]);
    })
    .await;
    assert!(landed.is_err());
    assert_eq!(git(laptop, &["rev-parse", "topic"]), main);
    assert_eq!(status(laptop), [""]);

    let (_, landed) = devices.move_new(&session, "topic").await;
    assert_eq!(landed.branch, "topic-2");
    assert_eq!(git(laptop, &["rev-parse", "topic"]), main);
}

#[tokio::test]
async fn a_folder_on_another_spelling_of_its_branch_is_sent() {
    let devices = Devices::new();
    let pc = &devices.pc;
    if git(pc, &["config", "core.ignorecase"]) != "true" {
        return;
    }
    git(pc, &["branch", "topic"]);
    git(pc, &["switch", "-q", "TOPIC"]);
    write(pc, "new.txt", "new\n");
    let (work, landed) = devices.move_new(pc, "topic").await;
    assert_eq!(work.branch, "TOPIC");
    assert!(saved_as(pc, &work).await.unwrap());
    same_state(pc, &landed.folder);
}

/// Node opens files so that they can be deleted under it.
#[cfg(windows)]
#[tokio::test]
async fn a_file_a_program_can_still_write_to_is_given_back() {
    use std::io::Write;
    use std::os::windows::fs::OpenOptionsExt;
    const SHARE_ALL: u32 = 7;
    let devices = Devices::new();
    let session = devices.worktree("topic");
    write(&session, "here.txt", "here\n");
    let (last, work, _) = there_and_worked(&devices, &session, "topic").await;
    let before = files(&session);
    for path in ["readme.md", "here.txt"] {
        let mut held = std::fs::File::options()
            .append(true)
            .share_mode(SHARE_ALL)
            .open(session.join(path))
            .unwrap();
        let refused = devices
            .land(&work, &devices.pc, back(&session, &last))
            .await;
        assert!(refused.is_err(), "{path}");
        assert_eq!(files(&session), before, "{path}");
        held.write_all(b"the owner's\n").unwrap();
        drop(held);
        assert!(files(&session)[path].ends_with(b"the owner's\n"), "{path}");
        write(&session, path, &before[path]);
    }
}

#[tokio::test]
async fn a_git_that_fails_does_not_make_the_place_a_changed_one() {
    let devices = Devices::new();
    let session = devices.worktree("topic");
    let (last, landed) = devices.move_new(&session, "topic").await;
    let work = devices.send(&landed.folder, &devices.pc).await;
    let index = git_dir(&session).join("index");
    let good = std::fs::read(&index).unwrap();
    std::fs::write(&index, "not an index").unwrap();
    let refused = devices
        .land(&work, &devices.pc, back(&session, &last))
        .await;
    let said = format!("{:#}", refused.err().unwrap());
    assert!(said.contains("index"), "{said}");
    std::fs::write(&index, good).unwrap();
    assert_eq!(git(&devices.pc, &["worktree", "list"]).lines().count(), 2);
}

#[tokio::test]
async fn the_project_folders_branch_keeps_its_upstream() {
    let (devices, _) = pushed_topic();
    let pc = &devices.pc;
    for follows in [None, Some("origin/topic")] {
        if let Some(upstream) = follows {
            let upstream = format!("--set-upstream-to={upstream}");
            git(pc, &["branch", "-q", &upstream]);
        }
        let config = || {
            let said = git_output(
                pc,
                &["config", "--get-regexp", r"^branch\.main\.(remote|merge)"],
            );
            String::from_utf8(said.stdout).unwrap()
        };
        let before = config();
        let name = format!("main-from-pc-{}", before.len());
        let (last, landed) = devices.move_new(pc, &name).await;
        git(&landed.folder, &["push", "-q", "-u", "origin", &name]);
        let work = devices.send(&landed.folder, pc).await;
        let home = devices.land(&work, pc, back(pc, &last)).await.unwrap();
        assert_eq!((home.branch.as_str(), &*home.folder), ("main", &**pc));
        assert_eq!(config(), before);
    }
}
