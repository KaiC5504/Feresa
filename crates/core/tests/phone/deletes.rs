//! Deleting a session from a phone, which only goes when it is safe to remove.

use std::path::{Path, PathBuf};

use feresa_core::store::landings::{self, Kept, Step};
use feresa_core::store::sessions;
use feresa_phone_protocol::{HomeSession, Mark, Reply, Request};
use feresa_protocol::*;
use feresa_testing::until;

use super::acts::git;
use super::lab::{Lab, Link, Phone};

struct Desk {
    lab: Lab,
    repo: PathBuf,
    _phone: Phone,
    link: Link,
    home: Vec<HomeSession>,
    session: Session,
    chat: Thread,
}

impl Desk {
    /// A session with a worktree of its own, which Home on the phone shows.
    async fn new() -> Desk {
        let mut lab = Lab::new().await;
        let repo = lab.folders.path().join("harbor");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        git(&repo, &["init", "-q"]).await;
        git(&repo, &["add", "-A"]).await;
        git(&repo, &["commit", "-q", "-m", "first"]).await;
        let path = repo.to_str().unwrap().into();
        let project = lab.window.call::<ProjectAdd>(ProjectAddParams { path });
        let project_id = project.await.unwrap().id;
        let session = lab.window.call::<SessionCreate>(SessionCreateParams {
            project_id,
            title: Some("Old logs".into()),
            worktree: true,
            from: None,
            more_issues: Vec::new(),
        });
        let session = session.await.unwrap();
        let chat = lab.window.call::<ThreadCreate>(ThreadCreateParams {
            session_id: session.id.clone(),
            agent: AgentKind::Claude,
        });
        let chat = chat.await.unwrap();
        let (phone, mut link) = lab.phone().await;
        let home = link.watch_home().await;
        Desk {
            lab,
            repo,
            _phone: phone,
            link,
            home,
            session,
            chat,
        }
    }

    /// One that its Claude has finished, so that Home says it is safe to remove.
    async fn finished() -> Desk {
        let mut desk = Desk::new().await;
        desk.finish().await;
        desk
    }

    async fn finish(&mut self) {
        let params = SessionFinishParams {
            thread_id: self.chat.id.clone(),
            scratch_repositories: None,
            card: None,
        };
        let report = self.lab.window.call::<SessionFinish>(params).await.unwrap();
        assert!(report.safe, "{report:?}");
        self.shows(true).await;
    }

    async fn shows(&mut self, safe: bool) {
        let id = self.session.id.0.clone();
        let is_it = |one: &HomeSession| one.session_id == id && one.safe_to_remove == safe;
        let wanted = |home: &[HomeSession]| home.iter().any(is_it);
        self.link.home_until(&mut self.home, wanted).await;
    }

    async fn delete(&mut self) -> Reply {
        let session_id = self.session.id.0.clone();
        self.link.ask(Request::DeleteSession { session_id }).await
    }

    /// It is not deleted, for this reason, and loses nothing.
    async fn is_kept(&mut self, says: &str) {
        let Reply::Failed { message, .. } = self.delete().await else {
            panic!("it was deleted");
        };
        assert_eq!(message, says);
        assert!(self.workdir().join("a.txt").is_file());
        assert!(self.is_listed().await);
        assert!(self.branch_file().is_file());
    }

    async fn is_listed(&mut self) -> bool {
        let params = SessionListParams { project_id: None };
        let listed = self.lab.window.call::<SessionList>(params).await.unwrap();
        listed.iter().any(|one| one.id == self.session.id)
    }

    fn workdir(&self) -> &Path {
        Path::new(&self.session.workdir)
    }

    /// Where git keeps the session's branch.
    fn branch_file(&self) -> PathBuf {
        self.repo.join(".git/refs/heads").join(self.branch())
    }

    fn branch(&self) -> &str {
        &self.session.worktree.as_ref().unwrap().branch
    }
}

#[tokio::test]
async fn a_finished_session_is_deleted_with_its_folder_and_branch() {
    let mut desk = Desk::finished().await;
    assert!(desk.workdir().is_dir() && desk.branch_file().is_file());
    assert_eq!(desk.delete().await, Reply::Deleted { note: None });
    assert!(!desk.is_listed().await);
    assert!(!desk.workdir().exists());
    assert!(!desk.branch_file().exists());
    assert!(desk.repo.join("a.txt").is_file());
    let (link, home) = (&mut desk.link, &mut desk.home);
    link.home_until(home, <[HomeSession]>::is_empty).await;

    // The first answer may not have reached the phone.
    assert_eq!(desk.delete().await, Reply::Deleted { note: None });
    desk.lab.stop().await;
}

#[tokio::test]
async fn a_session_that_is_not_marked_safe_stays() {
    let mut desk = Desk::new().await;
    desk.is_kept("It is not marked as safe to remove any more.")
        .await;

    desk.finish().await;
    desk.lab.window.send(&desk.chat.id, "One more thing").await;
    let agent = desk.lab.agent().await;
    desk.shows(false).await;
    desk.is_kept("It is not marked as safe to remove any more.")
        .await;
    drop(agent);
    desk.lab.stop().await;
}

#[tokio::test]
async fn work_that_turned_up_since_keeps_a_finished_session() {
    let mut desk = Desk::finished().await;
    let (folder, branch) = (desk.workdir().to_owned(), desk.branch().to_owned());
    std::fs::write(folder.join("b.txt"), "late\n").unwrap();
    desk.is_kept("This worktree has changes that are not committed.")
        .await;
    assert!(folder.join("b.txt").is_file());

    git(&folder, &["add", "-A"]).await;
    git(&folder, &["commit", "-q", "-m", "late"]).await;
    let unmerged =
        format!("The branch {branch} is not merged, so deleting it would lose its commits.");
    desk.is_kept(&unmerged).await;
    desk.shows(true).await;
    desk.lab.stop().await;
}

#[tokio::test]
async fn a_merge_still_to_come_keeps_a_finished_session() {
    let mut desk = Desk::finished().await;
    let waits = Kept {
        id: 0,
        project: desk.session.project_id.clone(),
        session: desk.session.id.clone(),
        chat: desk.chat.id.clone(),
        pull: Some(12),
        head: String::new(),
        subject: String::new(),
        body: String::new(),
        step: Step::Checks {
            since_ms: 1,
            done: 0,
            total: 1,
            refused: 0,
        },
        card: None,
    };
    let after = Kept {
        step: Step::merged(1),
        ..waits.clone()
    };
    let core = desk.lab.running.core.clone();
    for (kept, says) in [
        (waits, "Feresa still waits to merge pull request #12."),
        (
            after,
            "What this project runs after a merge has not ended yet.",
        ),
    ] {
        let id = kept.session.clone();
        let put = core.commit(move |db, _| {
            for before in landings::of_session(db, &id)? {
                landings::remove(db, before.id)?;
            }
            landings::add(db, &kept)
        });
        put.await.unwrap();
        desk.is_kept(says).await;
    }
    desk.lab.stop().await;
}

#[tokio::test]
async fn a_session_on_its_way_to_another_device_stays() {
    let mut desk = Desk::finished().await;
    let core = desk.lab.running.core.clone();
    let id = desk.session.id.clone();
    let device = "Laptop".to_owned();
    let place = SessionPlace::Moving { device };
    let put = core.commit(move |db, _| {
        sessions::set_place(db, &id, &place, 0)?;
        sessions::set_safe_to_remove(db, &id, true).map(drop)
    });
    put.await.unwrap();
    desk.is_kept("This session is moving to Laptop.").await;
    desk.lab.stop().await;
}

#[tokio::test]
async fn a_program_in_its_terminal_keeps_a_finished_session() {
    let mut desk = Desk::finished().await;
    let started = desk.link.ask(Request::StartTerminal {
        thread_id: desk.chat.id.0.clone(),
        cols: 80,
        rows: 24,
    });
    let Reply::Terminal { terminal_id } = started.await else {
        panic!("no terminal");
    };
    let typed = desk.link.ask(Request::TerminalInput {
        thread_id: desk.chat.id.0.clone(),
        terminal_id,
        data: "ping -n 600 127.0.0.1\r".into(),
    });
    assert_eq!(typed.await, Reply::Done {});
    let (core, id) = (desk.lab.running.core.clone(), desk.session.id.clone());
    until("the program runs", || !core.terminals.busy(&id).is_empty()).await;
    desk.is_kept("A program is still running in its terminal.")
        .await;
    desk.lab.stop().await;
}

#[tokio::test]
async fn an_agent_at_work_keeps_a_session_marked_safe() {
    let mut desk = Desk::new().await;
    desk.lab.window.send(&desk.chat.id, "go").await;
    let agent = desk.lab.agent().await;
    agent.begins("turn").await;
    // Its turn takes back a mark from before.
    let (link, home) = (&mut desk.link, &mut desk.home);
    let works =
        |one: &HomeSession| one.mark == Mark::Running && one.line.as_deref() != Some("Starting");
    let works = |home: &[HomeSession]| home.iter().any(works);
    link.home_until(home, works).await;
    let id = desk.session.id.clone();
    let marked = desk
        .lab
        .running
        .core
        .commit(move |db, _| sessions::set_safe_to_remove(db, &id, true).map(drop));
    marked.await.unwrap();
    desk.is_kept("Something is still running in it.").await;
    desk.lab.stop().await;
}
