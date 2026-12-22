//! Finishing a session: what keeps it from being safe to remove, and what is refused before.

#[path = "common/lab.rs"]
mod lab;

use std::path::{Path, PathBuf};

use feresa_agents::driver::HookAnswer;
use feresa_protocol::*;
use lab::{Agent, Client, Lab, git};

struct Finishing {
    lab: Lab,
    client: Client,
    project: Project,
    session: Session,
    chat: ThreadId,
    agent: Agent,
}

impl Finishing {
    async fn new(worktree: bool) -> Finishing {
        let mut lab = Lab::new().await;
        let mut client = lab.client().await;
        let project = client.project(&lab.repo()).await;
        let session = client.session(&project, worktree).await;
        let (chat, agent) = lab.chat(&mut client, &session).await;
        Finishing {
            lab,
            client,
            project,
            session,
            chat,
            agent,
        }
    }

    fn workdir(&self) -> &Path {
        Path::new(&self.session.workdir)
    }

    fn temp(&self) -> PathBuf {
        self.agent.spec.temp.clone().unwrap()
    }

    async fn finish(&mut self) -> FinishReport {
        let thread_id = self.chat.clone();
        let params = SessionFinishParams { thread_id };
        self.client.call::<SessionFinish>(params).await.unwrap()
    }

    /// Not safe, for this one reason.
    async fn is_left(&mut self, says: &str) {
        let report = self.finish().await;
        assert!(!report.safe);
        assert_eq!(report.left.len(), 1, "{report:?}");
        assert!(report.left[0].contains(says), "{report:?}");
        assert_eq!(report.facts, [] as [&str; 0]);
        assert!(!self.marked().await);
    }

    async fn marked(&mut self) -> bool {
        let params = SessionListParams { project_id: None };
        let sessions = self.client.call::<SessionList>(params).await.unwrap();
        let session = sessions.into_iter().find(|one| one.id == self.session.id);
        session.unwrap().safe_to_remove
    }

    async fn delete_check(&mut self) -> Option<WorktreeCheck> {
        let session_id = self.session.id.clone();
        let params = SessionDeleteCheckParams { session_id };
        let check = self.client.call::<SessionDeleteCheck>(params).await;
        check.unwrap().worktree
    }

    async fn add_worktree(&mut self, name: &str) -> PathBuf {
        let folder = format!("../{name}");
        let command = format!("git worktree add {folder}");
        let lab = &self.lab;
        self.agent
            .shell(&command, || lab.git(&["worktree", "add", "-q", &folder]))
            .await;
        self.lab.folders.path().join(name)
    }

    fn branch(&self) -> String {
        self.session.worktree.as_ref().unwrap().branch.clone()
    }

    fn commit(&self) {
        std::fs::write(self.workdir().join("a.txt"), "work").unwrap();
        git(self.workdir(), &["add", "."]);
        git(self.workdir(), &["commit", "-q", "-m", "work"]);
    }
}

#[tokio::test]
async fn a_session_with_all_saved_is_cleaned_and_marked() {
    let mut on = Finishing::new(true).await;
    on.commit();
    let branch = on.branch();
    on.lab.git(&["merge", "-q", &branch]);
    let extra = on.add_worktree("x-core").await;
    let other = on.add_worktree("x-shell").await;
    std::fs::write(on.temp().join("notes"), "x").unwrap();

    let report = on.finish().await;
    assert!(report.safe, "{report:?}");
    assert_eq!(report.left, [] as [&str; 0]);
    assert_eq!(report.facts.len(), 4, "{report:?}");
    assert_eq!(
        report.facts[0],
        "All work is committed and merged into main"
    );
    assert!(report.facts[1].starts_with("2 extra worktrees removed, "));
    assert_eq!(report.facts[2], "Temp files removed, 1 KB freed");
    assert_eq!(report.facts[3], "Nothing is still running");
    assert!(!extra.exists() && !other.exists() && !on.temp().join("notes").exists());
    assert!(
        on.workdir().join("a.txt").exists(),
        "its Claude still works there"
    );
    assert!(on.marked().await);
    let check = on.delete_check().await.unwrap();
    assert_eq!(
        (
            check.uncommitted,
            check.unbranched,
            check.unpushed,
            check.merged
        ),
        (0, 0, 0, true)
    );
    on.lab.stop().await;
}

#[tokio::test]
async fn unsaved_work_is_told_and_nothing_goes() {
    let mut on = Finishing::new(true).await;
    let extra = on.add_worktree("x-core").await;
    std::fs::write(on.temp().join("notes"), "x").unwrap();

    std::fs::write(on.workdir().join("a.txt"), "work").unwrap();
    on.is_left("1 file in").await;
    on.commit();
    on.is_left("has 1 commit that is not pushed").await;
    let bare = on.lab.folders.path().join("origin.git");
    let bare = bare.to_str().unwrap();
    on.lab.git(&["init", "-q", "--bare", bare]);
    on.lab.git(&["remote", "add", "origin", bare]);
    let branch = on.branch();
    git(on.workdir(), &["push", "-q", "origin", &branch]);
    on.is_left("is pushed but not merged into main").await;
    on.lab.git(&["merge", "-q", &branch]);

    std::fs::write(extra.join("new.txt"), "work").unwrap();
    on.is_left("x-core").await;
    std::fs::remove_file(extra.join("new.txt")).unwrap();
    let scratch = on.temp().join("claude/scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    git(&scratch, &["init", "-q"]);
    git(
        &scratch,
        &["commit", "-q", "--allow-empty", "-m", "only here"],
    );
    on.is_left("scratch").await;
    std::fs::rename(scratch.join(".git"), scratch.join("git")).unwrap();

    assert!(extra.exists() && on.temp().join("notes").exists());
    assert!(on.finish().await.safe);
    on.lab.stop().await;
}

#[tokio::test]
async fn branches_that_stay_unmerged_are_named() {
    let mut on = Finishing::new(true).await;
    let extra = on.add_worktree("x-core").await;
    on.add_worktree("x-clean").await;
    git(&extra, &["commit", "-q", "--allow-empty", "-m", "extra"]);
    git(on.workdir(), &["switch", "-q", "-c", "other"]);
    on.commit();
    let report = on.finish().await;
    assert!(report.safe, "{report:?}");
    assert_eq!(report.facts[0], "All work is committed");
    assert_eq!(
        report.facts[1],
        "The branches other and x-core stay, not merged into main"
    );
    on.lab.stop().await;
}

#[tokio::test]
async fn work_still_running_is_told() {
    let mut on = Finishing::new(true).await;
    std::fs::write(on.temp().join("notes"), "x").unwrap();
    let task = |ended| BackgroundTask {
        id: "b1".into(),
        kind: TaskKind::Command,
        name: "npm run dev".into(),
        detail: None,
        by_subagent: false,
        item_id: None,
        started_ms: 1,
        ended,
    };
    let meta = |task| ThreadEvent::Meta {
        meta: ThreadMeta {
            background_tasks: vec![task],
            ..ThreadMeta::default()
        },
    };
    on.agent.emit(meta(task(None))).await;
    on.agent.shell("ls", || {}).await;
    on.is_left("npm run dev").await;
    let ended = TaskEnd {
        outcome: TaskOutcome::Stopped,
        at_ms: 2,
    };
    on.agent.emit(meta(task(Some(ended)))).await;
    on.agent.shell("ls", || {}).await;

    let session = on.session.clone();
    let (_, mut second) = on.lab.chat(&mut on.client, &session).await;
    second.shell("ls", || {}).await;
    on.is_left("is still working").await;
    assert!(on.temp().join("notes").exists());
    second
        .emit(ThreadEvent::TurnEnded {
            turn_id: TurnId("t1".into()),
            outcome: TurnOutcome::Completed,
            usage: None,
        })
        .await;
    second.shell("ls", || {}).await;
    let report = on.finish().await;
    assert!(report.safe, "{report:?}");
    on.lab.stop().await;
}

#[tokio::test]
async fn a_session_in_the_projects_folder_keeps_its_files() {
    let mut on = Finishing::new(false).await;
    std::fs::write(on.workdir().join("a.txt"), "work").unwrap();
    let report = on.finish().await;
    assert!(report.safe, "{report:?}");
    assert!(report.facts[0].contains("whose files all stay"));
    assert!(on.workdir().join("a.txt").exists());
    on.lab.stop().await;
}

#[tokio::test]
async fn the_mark_goes_once_a_chat_of_the_session_works_again() {
    let mut on = Finishing::new(true).await;
    let session = on.session.clone();
    let (other, second) = on.lab.chat(&mut on.client, &session).await;
    let ended = |turn: &str| ThreadEvent::TurnEnded {
        turn_id: TurnId(turn.into()),
        outcome: TurnOutcome::Completed,
        usage: None,
    };
    let mut second = second;
    second.emit(ended("t1")).await;
    second.shell("ls", || {}).await;

    assert!(on.finish().await.safe);
    on.agent.shell("ls", || {}).await;
    on.agent.emit(ended("t1")).await;
    on.agent.shell("ls", || {}).await;
    assert!(on.marked().await, "the turn that asked goes on");

    // Claude Code starts one itself when a background task ends.
    let started = TurnId("t2".into());
    on.agent
        .emit(ThreadEvent::TurnStarted { turn_id: started })
        .await;
    on.agent.shell("ls", || {}).await;
    assert!(!on.marked().await);
    assert!(on.finish().await.safe && on.marked().await);
    let sent = on.client.send(&other).await;
    assert!(!on.marked().await);

    // One sent while the turn went on, which it only takes in once it has asked.
    let chat = on.chat.clone();
    let message = on.client.send(&chat).await;
    second.takes(sent).await;
    second.emit(ended("t3")).await;
    second.shell("ls", || {}).await;
    assert!(on.finish().await.safe && on.marked().await);
    on.agent.takes(message).await;
    on.agent.shell("ls", || {}).await;
    assert!(!on.marked().await);
    on.lab.stop().await;
}

#[tokio::test]
async fn a_file_changed_by_hand_is_told_by_the_delete_check() {
    let mut on = Finishing::new(true).await;
    assert!(on.finish().await.safe);
    std::fs::write(on.workdir().join("a.txt"), "by hand").unwrap();
    assert_eq!(on.delete_check().await.unwrap().uncommitted, 1);
    on.lab.stop().await;
}

#[tokio::test]
async fn a_check_that_finds_something_takes_the_mark_back() {
    let mut on = Finishing::new(true).await;
    assert!(on.finish().await.safe && on.marked().await);
    std::fs::write(on.workdir().join("a.txt"), "one more").unwrap();
    on.is_left("1 file").await;
    on.lab.stop().await;
}

/// Only asks; none of these commands runs.
#[tokio::test]
async fn a_chat_may_not_delete_what_is_not_its_sessions() {
    let mut on = Finishing::new(true).await;
    let project = on.project.clone();
    let theirs = on.client.session(&project, true).await;
    let (_, second) = on.lab.chat(&mut on.client, &theirs).await;
    on.add_worktree("mine").await;
    on.lab.git(&["worktree", "add", "-q", "../owners"]);
    let folder = |path: &Path| path.to_str().unwrap().replace('\\', "/");
    let at = folder(on.lab.folders.path());
    let their_temp = folder(&second.spec.temp.unwrap());
    let their_branch = theirs.worktree.as_ref().unwrap().branch.clone();
    let their_folder = folder(Path::new(&theirs.workdir));
    // Added where Feresa cannot tell, but in a folder that is the session's.
    let in_temp = folder(&on.temp().join("scripted"));
    on.lab.git(&["worktree", "add", "-q", &in_temp]);

    for command in [
        format!("rm -rf '{their_folder}'"),
        format!("rm -f '{their_folder}/a.txt'"),
        format!("rm -rf '{their_temp}'"),
        format!("git branch -D {their_branch}"),
        format!("rm -rf '{at}/app/src'"),
        format!("git worktree remove '{at}/owners'"),
        format!("rm -rf '{at}'"),
        "cd .. && rm -rf *".into(),
        "rm -rf \"$TEMP\"".into(),
    ] {
        let (_, answer) = on.agent.begin(&command).await;
        assert!(matches!(answer, HookAnswer::Refuse(_)), "{command}");
    }
    for command in [
        format!("rm -rf '{at}/mine'"),
        "git worktree remove \"$TEMP/scripted\"".into(),
        format!("rm -f '{at}/app/.git/worktrees/mine/index.lock'"),
        "rm -rf target \"$TEMP/x\"".into(),
        format!("ls '{their_folder}'"),
    ] {
        let (_, answer) = on.agent.begin(&command).await;
        assert_eq!(answer, HookAnswer::Nothing, "{command}");
    }
    on.lab.stop().await;
}
