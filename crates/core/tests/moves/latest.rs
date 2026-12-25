//! The default branch of the device a session comes to.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use crate::lab::*;

/// Gives the project an `origin` on each device that has it.
fn add_origin(lab: &Lab) -> PathBuf {
    let origin = lab.root.join("origin.git");
    let text = origin.to_str().unwrap();
    git(&lab.root, &["clone", "-q", "--bare", "pc/app", text]);
    for name in ["pc/app", "laptop/app"] {
        let app = lab.root.join(name);
        if app.exists() {
            git(&app, &["remote", "add", "origin", text]);
            git(&app, &["fetch", "-q", "origin"]);
            git(&app, &["remote", "set-head", "origin", "main"]);
        }
    }
    origin
}

/// Somebody else merges a file into `origin`'s `main`.
fn merge_into(lab: &Lab, file: &str) {
    let other = lab.root.join("other");
    if !other.exists() {
        git(&lab.root, &["clone", "-q", "origin.git", "other"]);
    }
    write(&other, file, "newest\n");
    git(&other, &["add", "-A"]);
    git(&other, &["commit", "-q", "-m", file]);
    git(&other, &["push", "-q", "origin", "main"]);
}

fn main_of(repo: &Path) -> String {
    git(repo, &["rev-parse", "main"])
}

#[tokio::test]
async fn main_is_brought_up_to_date_there_and_back() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let origin = add_origin(&lab);
    merge_into(&lab, "one.txt");
    let (pc, laptop) = (lab.root.join("pc/app"), lab.root.join("laptop/app"));
    let old = main_of(&pc);

    let mut way = lab.there();
    let params = way.params();
    let done = way.go(params).await;
    let said = "main on Laptop is up to date with origin. \
                The session's branch is 1 commit behind the newest main.";
    assert_eq!(done.notes, [said]);
    assert_eq!(main_of(&laptop), main_of(&origin));
    assert_eq!(read(&laptop, "one.txt").trim(), "newest");
    assert_eq!(main_of(&pc), old, "only the device it comes to");
    let there = lab.session_at(&lab.laptop).await.unwrap();
    let there = Path::new(&there.workdir);
    assert_eq!(git(there, &["rev-parse", "HEAD"]), old, "as it was sent");
    ask(&mut lab.laptop, &chat, "more").await;
    let told = lab.told(&lab.laptop, &chat).await;
    let named = format!("\n- Default branch: {said}\n");
    assert!(told[1].contains(&named), "{told:?}");

    merge_into(&lab, "two.txt");
    let mut way = lab.back();
    let params = way.params();
    let done = way.go(params).await;
    let said = "main on PC is up to date with origin. \
                The session's branch is 2 commits behind the newest main.";
    assert_eq!(done.notes, [said]);
    assert_eq!(main_of(&pc), main_of(&origin));
}

#[tokio::test]
async fn a_session_moves_though_origin_cannot_be_reached() {
    let mut lab = Lab::new(WORKTREE).await;
    let origin = add_origin(&lab);
    std::fs::rename(&origin, lab.root.join("gone.git")).unwrap();
    let mut way = lab.there();
    let params = way.params();
    let done = way.go(params).await;
    assert_eq!(
        done.notes,
        ["main on Laptop may be out of date: it could not reach origin."]
    );
    assert_eq!(lab.runs_on().await, ["Laptop"]);
}

#[tokio::test]
async fn a_project_sent_whole_is_up_to_date_too_and_still_goes_when_the_move_fails() {
    let mut lab = Lab::new(Begin {
        on_both: false,
        ..WORKTREE
    })
    .await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let origin = add_origin(&lab);
    merge_into(&lab, "one.txt");
    let folder = lab.root.join("laptop/work/app");

    lab.laptop_agents.after_ms.store(NEVER, Ordering::SeqCst);
    let mut way = lab.there();
    let mut params = way.params();
    params.project_folder = Some(folder.to_str().unwrap().to_owned());
    way.start(params.clone()).await.unwrap();
    way.until_failed().await;
    until_told(&lab.pc).await;
    assert!(!folder.exists(), "the project stayed");

    lab.laptop_agents.after_ms.store(0, Ordering::SeqCst);
    let done = lab.there().go(params).await;
    assert!(
        done.notes[0].starts_with("main on Laptop is up to date with origin."),
        "{done:?}"
    );
    assert_eq!(main_of(&folder), main_of(&origin));
    assert_eq!(read(&folder, "one.txt").trim(), "newest");
}

#[tokio::test]
async fn a_session_on_main_itself_comes_back_to_it_as_it_was() {
    let mut lab = Lab::new(FOLDER).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    add_origin(&lab);
    let pc = lab.root.join("pc/app");
    let old = main_of(&pc);
    let mut way = lab.there();
    let params = way.params();
    way.go(params).await;

    merge_into(&lab, "one.txt");
    let mut way = lab.back();
    let params = way.params();
    let done = way.go(params).await;
    assert_eq!(
        done.notes,
        ["The session works on main itself, which is 1 commit behind origin."]
    );
    let back = lab.session_at(&lab.pc).await.unwrap();
    assert_eq!(Path::new(&back.workdir), pc);
    assert_eq!(main_of(&pc), old);
}
