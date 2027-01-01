//! Finishing a session: what keeps it from being safe to remove, and what is refused before.

#[path = "common/lab.rs"]
mod lab;

use std::path::{Path, PathBuf};

use feresa_agents::driver::HookAnswer;
use feresa_protocol::*;
use lab::{Agent, Client, Lab, git};
use serde_json::json;

fn text(folder: &Path) -> String {
    folder.to_str().unwrap().to_owned()
}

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
        self.finish_giving(None).await
    }

    async fn finish_with(&mut self, code: &str) -> FinishReport {
        self.finish_giving(Some(code.to_owned())).await
    }

    async fn finish_giving(&mut self, scratch_repositories: Option<String>) -> FinishReport {
        let params = SessionFinishParams {
            thread_id: self.chat.clone(),
            scratch_repositories,
            card: None,
        };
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

    fn folders(&self, folders: &[&Path]) -> FoldersParams {
        FoldersParams {
            thread_id: self.chat.clone(),
            folders: folders.iter().map(|one| text(one)).collect(),
        }
    }

    async fn ask(&mut self, folders: &[&Path]) -> FoldersAsked {
        let params = self.folders(folders);
        self.client.call::<FolderAsk>(params).await.unwrap()
    }

    async fn look(&mut self, folder: &Path) -> (String, FolderCheck) {
        let params = self.folders(&[folder]);
        let mut checks = self.client.call::<FolderChecksGet>(params).await.unwrap();
        (checks.id, checks.folders.remove(0))
    }

    async fn click(&mut self, folder: &Path, agreed: Option<String>) -> Result<Empty, RpcError> {
        let params = FolderDeleteParams {
            thread_id: self.chat.clone(),
            folder: text(folder),
            agreed,
        };
        self.client.call::<FolderDelete>(params).await
    }

    async fn is_refused(&mut self, folder: &Path) {
        let command = format!("rm -rf '{}'", text(folder).replace('\\', "/"));
        let (_, answer) = self.agent.begin(&command).await;
        assert!(matches!(answer, HookAnswer::Refuse(_)), "{command}");
    }

    /// A project of its own beside the first, with one commit.
    async fn other_project(&mut self, name: &str) -> (Project, PathBuf) {
        let folder = self.lab.folders.path().join(name);
        std::fs::create_dir(&folder).unwrap();
        git(&folder, &["init", "-q"]);
        git(&folder, &["commit", "-q", "--allow-empty", "-m", "one"]);
        let folder = dunce::canonicalize(folder).unwrap();
        (self.client.project(&folder).await, folder)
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
async fn scratch_repositories_are_told_as_one_and_go_once_their_code_is_given() {
    let mut on = Finishing::new(true).await;
    let temp = dunce::canonicalize(on.temp()).unwrap();
    let made = |name: &str| {
        let folder = temp.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        git(&folder, &["init", "-q"]);
        git(&folder, &["commit", "-q", "--allow-empty", "-m", name]);
        folder
    };
    let tested = made(".tmpA/pc/app");
    std::fs::write(tested.join("new.txt"), "x").unwrap();
    git(&tested, &["worktree", "add", "-q", "--detach", "../of-app"]);
    let origin = temp.join(".tmpB/origin.git");
    let bare = text(&origin);
    git(&temp, &["init", "-q", "--bare", &bare]);
    for (name, remote) in [(".tmpB/near", "../app"), (".tmpB/app", &*bare)] {
        git(&made(name), &["remote", "add", "origin", remote]);
    }
    let in_claudes = made("claude/scratchpad/try");
    // A test's cleanup can get as far as the repository a clone came from.
    std::fs::remove_dir_all(&origin).unwrap();

    let code = |report: &FinishReport| {
        assert_eq!(report.left.len(), 1, "{report:?}");
        report.left[0].split('"').nth(1).unwrap().to_owned()
    };
    on.is_left("4 scratch repositories in").await;
    let first = code(&on.finish().await);
    assert_eq!(first, code(&on.finish_with("4").await));

    // As many as before, but not the ones it was told of; then the same with other work.
    std::fs::rename(temp.join(".tmpB/near"), temp.join(".tmpB/other")).unwrap();
    let second = code(&on.finish_with(&first).await);
    std::fs::write(tested.join("later.txt"), "x").unwrap();
    let third = code(&on.finish_with(&second).await);
    assert!(first != second && second != third);
    assert!(tested.exists() && in_claudes.exists());

    // Neither what came from elsewhere, by itself or over another clone, nor what Claude Code's
    // own files are in.
    let clone = made("clone");
    let url = "https://example.com/x.git";
    git(&clone, &["remote", "add", "origin", url]);
    let of_clone = made("of-clone");
    git(&of_clone, &["remote", "add", "origin", "../clone"]);
    let around = made("claude");
    let report = on.finish_with(&third).await;
    for repo in [&clone, &of_clone, &around] {
        let told = format!("in {} saved nowhere else", text(repo));
        assert!(
            report.left.iter().any(|left| left.contains(&told)),
            "{report:?}"
        );
    }
    let asked = |left: &String| left.contains("scratch repositories");
    assert!(!report.left.iter().any(asked), "{report:?}");
    assert!(tested.exists());
    for repo in [clone, of_clone, around] {
        std::fs::rename(repo.join(".git"), repo.join("git")).unwrap();
    }

    let report = on.finish_with(&third).await;
    assert!(report.safe, "{report:?}");
    let told = "4 scratch repositories deleted";
    assert!(report.facts.iter().any(|fact| fact == told), "{report:?}");
    assert!(!temp.join(".tmpA").exists() && !temp.join(".tmpB").exists());
    assert!(!in_claudes.join(".git").exists() && in_claudes.exists());
    assert!(temp.join("claude/git").exists());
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
        for_good: false,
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
    let other = "mcp__terminator__run_command";
    let delete = format!("rm -rf '{their_folder}'");
    let by_powershell = format!("Remove-Item -Recurse -Force '{their_folder}'");
    let nested = json!({"arguments": {"run": delete, "shell": "bash"}});
    for (input, stops) in [
        (json!({ "run": by_powershell }), true),
        (json!({ "run": delete }), true),
        (
            json!({ "command": "rm", "args": ["-rf", their_folder] }),
            true,
        ),
        (json!({ "steps": [nested] }), true),
        (json!({ "run": format!("ls '{their_folder}'") }), false),
    ] {
        let answer = on.agent.calls_other(other, input.clone()).await;
        assert_eq!(matches!(answer, HookAnswer::Refuse(_)), stops, "{input}");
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

#[tokio::test]
async fn a_page_is_sent_to_feresas_browser_only_while_a_window_has_it() {
    let mut on = Finishing::new(true).await;
    let command = "start docs/sample.html";
    assert_eq!(on.agent.begin(command).await.1, HookAnswer::Nothing);

    on.client.call::<BrowserServe>(Empty {}).await.unwrap();
    let HookAnswer::Refuse(reason) = on.agent.begin(command).await.1 else {
        panic!("{command} ran");
    };
    assert!(reason.contains("browser_open"), "{reason}");
    let named = "powershell -c \"Start-Process chrome docs/sample.html\"";
    assert_eq!(on.agent.begin(named).await.1, HookAnswer::Nothing);
    on.lab.stop().await;
}

#[tokio::test]
async fn a_refused_folder_is_named_and_goes_only_on_the_owners_click() {
    let mut on = Finishing::new(true).await;
    on.lab.git(&["worktree", "add", "-q", "../owners"]);
    let owners = dunce::canonicalize(on.lab.folders.path().join("owners")).unwrap();
    assert_eq!(on.finish().await.still_here, [] as [&str; 0]);
    let unasked = on.click(&owners, None).await.unwrap_err();
    assert_eq!(unasked.code, ErrorCode::NotFound);

    on.is_refused(&owners).await;
    let report = on.finish().await;
    assert!(report.safe, "{report:?}");
    assert_eq!(report.still_here, [text(&owners)]);
    assert!(on.marked().await);

    let (clean, check) = on.look(&owners).await;
    assert_eq!((check.uncommitted, check.stays), (0, None));
    assert_eq!(check.whose, "A worktree of app");
    std::fs::write(owners.join("new.txt"), "work").unwrap();
    for agreed in [None, Some(clean)] {
        let refused = on.click(&owners, agreed).await.unwrap_err();
        assert_eq!(refused.code, ErrorCode::Conflict);
        assert!(owners.join("new.txt").exists());
    }
    let (told, check) = on.look(&owners).await;
    assert_eq!(check.uncommitted, 1);
    let mut shell = std::process::Command::new("cmd");
    shell
        .args(["/c", "echo in & set /p wait="])
        .current_dir(&owners)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    let mut shell = feresa_agents::spawn_alone_std(&mut shell).unwrap();
    std::io::Read::read_exact(shell.stdout.as_mut().unwrap(), &mut [0; 2]).unwrap();
    let refused = on.click(&owners, Some(told.clone())).await.unwrap_err();
    assert!(
        refused.message.contains("A program works in"),
        "{refused:?}"
    );
    assert!(owners.join("new.txt").exists());
    drop(shell.stdin.take());
    shell.wait().unwrap();
    on.click(&owners, Some(told)).await.unwrap();
    assert!(!owners.exists());
    assert!(!on.lab.git_says(&["worktree", "list"]).contains("owners"));
    assert!(on.look(&owners).await.1.gone);
    assert_eq!(on.finish().await.still_here, [] as [&str; 0]);

    // Another one at the same place is not what was asked about.
    on.lab
        .git(&["worktree", "add", "-q", "--detach", "../owners"]);
    assert!(on.look(&owners).await.1.stays.is_some());
    on.click(&owners, None).await.unwrap_err();
    assert!(owners.exists());
    on.lab.stop().await;
}

#[tokio::test]
async fn a_folder_somebody_has_cannot_be_deleted_from_the_card() {
    let mut on = Finishing::new(true).await;
    let project = on.project.clone();
    let theirs = on.client.session(&project, true).await;
    let their_folder = PathBuf::from(&theirs.workdir);
    let (_, mut second) = on.lab.chat(&mut on.client, &theirs).await;
    second
        .shell("git worktree add ../made", || {
            on.lab.git(&["worktree", "add", "-q", "../made"])
        })
        .await;
    let made = dunce::canonicalize(on.lab.folders.path().join("made")).unwrap();
    on.lab.git(&["worktree", "add", "-q", "../locked"]);
    on.lab.git(&["worktree", "lock", "../locked"]);
    let locked = dunce::canonicalize(on.lab.folders.path().join("locked")).unwrap();
    let mine = on.add_worktree("mine").await;
    let plain = on.lab.folders.path().join("plain");
    std::fs::create_dir(&plain).unwrap();
    let own = on.workdir().to_path_buf();
    let repo = on.lab.repo();

    let all = [
        &their_folder,
        &made,
        &locked,
        &mine,
        &plain,
        &own,
        &repo,
        Path::new("owners"),
        &repo.join("no such folder"),
    ];
    let asked = on.ask(&all).await;
    assert_eq!(asked.shown, [] as [&str; 0]);
    assert_eq!(asked.stay.len(), all.len(), "{asked:?}");
    assert!(asked.stay[0].contains("another session works in it"));
    assert!(asked.stay[1].contains("another session made it"));

    on.is_refused(&their_folder).await;
    on.is_refused(&made).await;
    on.is_refused(&locked).await;
    for folder in [&their_folder, &made, &locked] {
        let refused = on.click(folder, None).await.unwrap_err();
        assert_eq!(refused.code, ErrorCode::Conflict);
        assert!(folder.exists());
    }
    assert_eq!(on.finish().await.still_here, [text(&locked)]);
    on.lab.stop().await;
}

#[tokio::test]
async fn a_project_goes_with_its_folder_only_while_it_has_no_session() {
    let mut on = Finishing::new(true).await;
    let (tried, folder) = on.other_project("tried").await;
    let (_, used) = on.other_project("used").await;
    let session = on.client.session(&tried, false).await;
    let asked = on.ask(&[&folder]).await;
    assert!(asked.stay[0].contains("has sessions"), "{asked:?}");

    let params = SessionDeleteParams {
        session_id: session.id,
        delete_branch: false,
        force: false,
        agreed: None,
    };
    on.client.call::<SessionDelete>(params).await.unwrap();
    assert_eq!(on.ask(&[&folder]).await.shown, [text(&folder)]);
    // Git tells nothing of a clone in a folder it ignores.
    std::fs::write(folder.join(".gitignore"), ".env\nvendor/\n").unwrap();
    git(&folder, &["add", "."]);
    git(&folder, &["commit", "-q", "-m", "two"]);
    let clone = folder.join("vendor").join("clone");
    std::fs::create_dir_all(&clone).unwrap();
    git(&clone, &["init", "-q"]);
    for stashed in ["a", "b"] {
        git(&clone, &["commit", "-q", "--allow-empty", "-m", stashed]);
        std::fs::write(clone.join(stashed), "x").unwrap();
        git(&clone, &["stash", "-q", "--include-untracked"]);
    }
    std::fs::write(clone.join("new.txt"), "x").unwrap();
    let (before, check) = on.look(&folder).await;
    // Each stash is three commits: what was staged, what was untracked, and itself.
    assert_eq!(check.unbranched, 2 + 2 + 2 * 3, "no remote has its commits");
    assert_eq!(check.uncommitted, 1);
    assert_eq!(check.ignored, ["vendor/"]);
    assert!(check.whose.contains("The project tried"));
    std::fs::write(folder.join(".env"), "KEY=1").unwrap();
    on.click(&folder, Some(before)).await.unwrap_err();
    on.click(&folder, None).await.unwrap_err();
    let (told, check) = on.look(&folder).await;
    assert_eq!(check.ignored, [".env", "vendor/"]);
    assert!(folder.join(".git").exists());
    on.click(&folder, Some(told)).await.unwrap();
    assert!(!folder.exists() && used.exists());
    let projects = on.client.call::<ProjectList>(ProjectListParams {}).await;
    let mut names: Vec<_> = projects.unwrap().into_iter().map(|one| one.name).collect();
    names.sort();
    assert_eq!(names, ["app", "used"]);

    git(&used, &["worktree", "add", "-q", "../of-used"]);
    let asked = on.ask(&[&used]).await;
    assert!(asked.stay[0].contains("it has worktrees"), "{asked:?}");
    on.lab.stop().await;
}
