//! Deleting a session from a phone, which only goes when it is safe to remove.

use std::path::{Path, PathBuf};

use feresa_core::meanwhile::meanwhile;
use feresa_core::store::landings::{self, Kept, Step};
use feresa_core::store::{sessions, threads};
use feresa_phone_protocol::{HomeSession, Mark, Reply, Request};
use feresa_protocol::*;
use feresa_testing::until;

use super::acts::git;
use super::lab::{Agent, Lab, Link, Phone, Window};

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

    /// Marks it safe to remove whatever goes on in it.
    async fn mark(&self) {
        let id = self.session.id.clone();
        let core = &self.lab.running.core;
        let marked = core.commit(move |db, _| sessions::set_safe_to_remove(db, &id, true));
        marked.await.unwrap();
    }

    async fn terminal(&mut self) -> TerminalId {
        let started = self.link.ask(Request::StartTerminal {
            thread_id: self.chat.id.0.clone(),
            cols: 80,
            rows: 24,
        });
        let Reply::Terminal { terminal_id } = started.await else {
            panic!("no terminal");
        };
        TerminalId(terminal_id)
    }

    async fn says(&mut self, text: &str) -> ItemId {
        let said = said(&self.chat.id, text);
        let sent = self.lab.window.call::<ThreadSend>(said).await;
        sent.unwrap().item_id
    }

    /// Its agent is in a turn, and a second message waits for the end of it.
    async fn with_one_queued(&mut self) -> (Agent, ItemId) {
        let first = self.says("go").await;
        let agent = self.lab.agent().await;
        agent.takes(&first.0).await;
        agent.begins("turn").await;
        (agent, self.says("And then this").await)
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

fn said(chat: &ThreadId, text: &str) -> ThreadSendParams {
    ThreadSendParams {
        thread_id: chat.clone(),
        text: text.into(),
        images: vec![],
        mentions: vec![],
        attachments: vec![],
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
    desk.terminal().await;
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
    let terminals = desk.lab.running.core.terminals.list(&desk.session.id);
    assert_eq!(terminals.len(), 1, "a refusal closed its terminal");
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
        step: Step::merged(1, true),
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
    let TerminalId(terminal_id) = desk.terminal().await;
    let ran = desk.lab.folders.path().join("ran.txt");
    let program = format!(
        "cmd /c 'echo on> \"{}\" & ping -n 600 127.0.0.1'\r",
        ran.display()
    );
    let typed = desk.link.ask(Request::TerminalInput {
        thread_id: desk.chat.id.0.clone(),
        terminal_id,
        data: program,
    });
    assert_eq!(typed.await, Reply::Done {});
    until("the program runs", || ran.exists()).await;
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
    desk.mark().await;
    desk.is_kept("Something is still running in it.").await;
    desk.lab.stop().await;
}

/// Sends a message, starts a terminal and types in the one there is at each step git takes while
/// the session is deleted, before its chats and terminals are ended or after.
async fn nothing_starts(after_the_stop: bool) {
    let mut desk = Desk::finished().await;
    let terminal_id = desk.terminal().await;
    let core = desk.lab.running.core.clone();
    let mut window = Window::connect(&desk.lab.running).await;
    let (chat, session_id) = (desk.chat.id.clone(), desk.session.id.clone());
    let (tried, tries) = std::sync::mpsc::channel();
    let act = {
        let core = core.clone();
        move |_| {
            let stopped = core.terminals.list(&session_id).is_empty();
            if stopped != after_the_stop {
                return;
            }
            let all = async {
                let sent = window.call::<ThreadSend>(said(&chat, "One more thing"));
                tried.send(sent.await.map(drop)).unwrap();
                let started = window.call::<TerminalCreate>(TerminalCreateParams {
                    session_id: session_id.clone(),
                    host: None,
                    run: None,
                });
                tried.send(started.await.map(drop)).unwrap();
                if !stopped {
                    let typed =
                        window.call::<feresa_protocol::TerminalInput>(TerminalInputParams {
                            terminal_id: terminal_id.clone(),
                            data: "ping -n 600 127.0.0.1\r".into(),
                        });
                    tried.send(typed.await.map(drop)).unwrap();
                }
            };
            tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(all));
        }
    };
    let deleted = meanwhile(act, core.delete_finished(desk.session.id.clone())).await;
    let tries: Vec<_> = tries.try_iter().collect();
    assert!(!tries.is_empty(), "git took no step there");
    for tried in tries {
        let refused = tried.expect_err("it was let in and is gone with the session");
        assert_eq!(refused.message, "This session is being deleted.");
    }
    deleted.unwrap();
    assert!(!desk.is_listed().await);
    desk.lab.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_starts_in_a_session_while_its_delete_checks_it() {
    nothing_starts(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_starts_in_a_session_once_its_delete_has_ended_its_chats() {
    nothing_starts(true).await;
}

#[tokio::test]
async fn two_deletes_of_a_session_at_once_both_say_it_is_gone() {
    let mut desk = Desk::finished().await;
    let core = desk.lab.running.core.clone();
    let delete = || core.delete_finished(desk.session.id.clone());
    let (one, other) = tokio::join!(delete(), delete());
    assert!(one.is_ok() && other.is_ok(), "{one:?} {other:?}");
    assert!(!desk.is_listed().await);
    desk.lab.stop().await;
}

const NOT_SENT: &str = "A message in it was not sent yet.";

#[tokio::test]
async fn a_message_left_by_an_agent_that_ended_for_good_keeps_a_session() {
    let mut desk = Desk::new().await;
    // Without a conversation to go on with, the agent is not started again.
    drop(desk.with_one_queued().await);
    let (link, home) = (&mut desk.link, &mut desk.home);
    let failed = |home: &[HomeSession]| home.iter().any(|one| one.mark == Mark::Failed);
    link.home_until(home, failed).await;
    desk.mark().await;
    desk.is_kept(NOT_SENT).await;
    desk.lab.stop().await;
}

#[tokio::test]
async fn a_message_open_to_change_keeps_a_session() {
    let mut desk = Desk::new().await;
    let (agent, item_id) = desk.with_one_queued().await;
    let hold = QueueHoldParams {
        thread_id: desk.chat.id.clone(),
        item_id,
        hold: true,
    };
    desk.lab.window.call::<QueueHold>(hold).await.unwrap();
    agent.ends("turn").await;
    let (link, home) = (&mut desk.link, &mut desk.home);
    let rests = |home: &[HomeSession]| home.iter().any(|one| one.mark == Mark::Finished);
    link.home_until(home, rests).await;
    desk.mark().await;
    desk.is_kept(NOT_SENT).await;
    desk.lab.stop().await;
}

#[tokio::test]
async fn a_chat_that_failed_has_no_bin() {
    let mut desk = Desk::finished().await;
    let (id, core) = (desk.chat.id.clone(), desk.lab.running.core.clone());
    let fails = core.commit(move |db, out| {
        let failed = threads::set_status(db, &id, ThreadStatus::Failed)?;
        Ok(failed.map(|change| change.announce(out)))
    });
    fails.await.unwrap();
    desk.shows(false).await;
    assert_eq!(desk.home[0].mark, Mark::Failed);
    desk.lab.stop().await;
}
