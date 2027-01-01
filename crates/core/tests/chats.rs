//! Chats without a project, and making a project of one.

#[path = "common/lab.rs"]
mod lab;
#[expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]
#[path = "common/tools.rs"]
mod tools;

use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use feresa_agents::driver::HookAnswer;
use feresa_core::store::sessions;
use feresa_protocol::*;
use lab::{Agent, Client, Lab, git};
use serde_json::json;
use tools::Server;

const PLAN: &str = "# Tandem\nA shared list for two.";

/// A chat without a project, with a plan and a note in a folder of its own.
struct Chat {
    lab: Lab,
    client: Client,
    session: Session,
    thread: ThreadId,
    agent: Agent,
}

impl Chat {
    async fn new() -> Chat {
        let mut lab = Lab::new().await;
        let mut client = lab.client().await;
        let session = start(&mut client).await;
        let (thread, agent) = lab.chat(&mut client, &session).await;
        Chat {
            lab,
            client,
            session,
            thread,
            agent,
        }
    }

    async fn planned() -> Chat {
        let chat = Chat::new().await;
        fs::write(chat.folder().join("PLAN.md"), PLAN).unwrap();
        fs::create_dir(chat.folder().join("sketches")).unwrap();
        fs::write(chat.folder().join("sketches").join("home.html"), "<p>").unwrap();
        chat
    }

    fn folder(&self) -> &Path {
        Path::new(&self.session.workdir)
    }

    async fn propose(&mut self, name: &str) -> Result<ProjectProposal, RpcError> {
        let params = ProjectProposeParams {
            thread_id: self.thread.clone(),
            name: name.into(),
            prompt: "Read PLAN.md and begin.".into(),
        };
        self.client.call::<ProjectPropose>(params).await
    }

    async fn create(
        &mut self,
        card: &ProjectProposal,
        name: &str,
        git: bool,
    ) -> Result<ProjectProposal, RpcError> {
        let params = ProjectCreateParams {
            proposal_id: card.id.clone(),
            name: name.into(),
            parent: self.lab.folders.path().to_string_lossy().into_owned(),
            git,
        };
        self.client.call::<ProjectCreate>(params).await
    }

    async fn state(&mut self, card: &ProjectProposal) -> ProjectProposalState {
        let params = ProjectProposalParams {
            proposal_id: card.id.clone(),
        };
        let now = self.client.call::<ProjectProposalGet>(params).await;
        now.unwrap().state
    }

    /// The chat and its files are as they were, and its card can still be used.
    async fn is_untouched(&mut self, card: &ProjectProposal) {
        assert_eq!(self.state(card).await, ProjectProposalState::Open);
        assert_eq!(self.now().await.unwrap().became, None);
        assert_eq!(
            fs::read_to_string(self.folder().join("PLAN.md")).unwrap(),
            PLAN
        );
        assert!(self.folder().join("sketches").join("home.html").is_file());
    }

    async fn now(&mut self) -> Option<Session> {
        let params = SessionListParams { project_id: None };
        let mut all = self.client.call::<SessionList>(params).await.unwrap();
        all.retain(|one| one.id == self.session.id);
        all.pop()
    }

    async fn delete_check(&mut self) -> DeleteCheck {
        let params = SessionDeleteCheckParams {
            session_id: self.session.id.clone(),
        };
        self.client
            .call::<SessionDeleteCheck>(params)
            .await
            .unwrap()
    }

    async fn delete(&mut self, agreed: Option<String>) -> Result<SessionDeleted, RpcError> {
        let params = SessionDeleteParams {
            session_id: self.session.id.clone(),
            delete_branch: false,
            force: false,
            agreed,
        };
        self.client.call::<SessionDelete>(params).await
    }

    async fn finish(&mut self) -> FinishReport {
        let params = SessionFinishParams {
            thread_id: self.thread.clone(),
            scratch_repositories: None,
            card: None,
        };
        self.client.call::<SessionFinish>(params).await.unwrap()
    }
}

async fn start(client: &mut Client) -> Session {
    let chats = client.call::<ProjectChats>(Empty {}).await.unwrap();
    client.session(&chats, false).await
}

async fn projects(client: &mut Client) -> Vec<Project> {
    client
        .call::<ProjectList>(ProjectListParams {})
        .await
        .unwrap()
}

#[tokio::test]
async fn chats_without_a_project_each_work_in_a_folder_of_their_own_also_after_a_restart() {
    let Chat {
        lab,
        mut client,
        session,
        agent,
        ..
    } = Chat::planned().await;
    let other = start(&mut client).await;
    assert_eq!(session.project_id, other.project_id);
    assert_ne!(session.workdir, other.workdir);
    assert!(session.worktree.is_none());
    assert!(Path::new(&other.workdir).is_dir());
    assert_eq!(path(&agent.spec.cwd), path(Path::new(&session.workdir)));

    drop((client, agent));
    let lab = lab.restart().await;
    let mut client = lab.client().await;
    let chats = client.call::<ProjectChats>(Empty {}).await.unwrap();
    assert!(chats.chats);
    assert_eq!(chats.id, session.project_id);
    assert_eq!(projects(&mut client).await, [chats]);
    let params = SessionListParams { project_id: None };
    let all = client.call::<SessionList>(params).await.unwrap();
    assert_eq!(all.len(), 2);
    let plan = Path::new(&session.workdir).join("PLAN.md");
    assert_eq!(fs::read_to_string(plan).unwrap(), PLAN);
    lab.stop().await;
}

fn path(folder: &Path) -> PathBuf {
    fs::canonicalize(folder).unwrap()
}

#[tokio::test]
async fn only_a_chat_without_a_project_is_told_how_to_propose_one() {
    let mut chat = Chat::new().await;
    let flag = feresa_core::mcp::NO_PROJECT.to_owned();
    let of = |agent: &Agent| {
        let args = &agent.spec.mcp.as_ref().unwrap().args;
        let told = agent.spec.rules.as_ref().unwrap().contains("PLAN.md");
        (args.contains(&flag), told)
    };
    assert_eq!(of(&chat.agent), (true, true));
    let project = chat.client.project(&chat.lab.repo()).await;
    let session = chat.client.session(&project, false).await;
    let (thread, agent) = chat.lab.chat(&mut chat.client, &session).await;
    assert_eq!(of(&agent), (false, false));

    fs::write(chat.lab.repo().join("PLAN.md"), PLAN).unwrap();
    let params = ProjectProposeParams {
        thread_id: thread,
        name: "Tandem".into(),
        prompt: "Begin.".into(),
    };
    let refused = chat.client.call::<ProjectPropose>(params).await;
    assert_eq!(refused.unwrap_err().code, ErrorCode::Conflict);
    chat.lab.stop().await;
}

#[tokio::test]
async fn claude_proposes_a_project_once_the_plan_is_written() {
    let mut chat = Chat::new().await;
    let args = [feresa_core::mcp::NO_PROJECT];
    let mut server = Server::start_with(chat.lab.dir.path(), &chat.thread, &args);
    server.initialize().await;
    let asked =
        json!({"name": "propose_project", "arguments": {"name": "Tandem", "prompt": "Begin."}});
    let reply = server.request("tools/call", asked.clone()).await;
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    let said = reply["result"]["content"][0]["text"].as_str().unwrap();
    assert!(said.contains("PLAN.md"), "{said}");

    fs::write(chat.folder().join("PLAN.md"), PLAN).unwrap();
    let reply = server.request("tools/call", asked).await;
    let said = reply["result"]["content"][0]["text"].as_str().unwrap();
    let id = project_proposal_id_in(said).unwrap().to_owned();
    let params = ProjectProposalParams { proposal_id: id };
    let card = chat
        .client
        .call::<ProjectProposalGet>(params)
        .await
        .unwrap();
    assert_eq!((&*card.name, &*card.prompt), ("Tandem", "Begin."));
    assert_eq!(card.files, ["PLAN.md"]);
    assert!(Path::new(&card.parent).is_dir());
    chat.lab.stop().await;
}

#[tokio::test]
async fn a_name_no_folder_can_have_is_refused() {
    let mut chat = Chat::planned().await;
    for name in ["", "../out", "a:b", "nul"] {
        let refused = chat.propose(name).await.unwrap_err();
        assert_eq!(refused.code, ErrorCode::BadRequest, "{name:?}");
    }
    let card = chat.propose("Tandem").await.unwrap();
    let refused = chat.create(&card, r"..\out", false).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::BadRequest);
    chat.is_untouched(&card).await;
    chat.lab.stop().await;
}

#[tokio::test]
async fn a_project_gets_a_copy_of_the_chats_files_and_the_chat_stays() {
    let mut chat = Chat::planned().await;
    let card = chat.propose("Tandem").await.unwrap();
    assert_eq!(card.files, ["PLAN.md", "sketches/"]);
    let made = chat.create(&card, "Tandem 2", false).await.unwrap();
    assert_eq!(made.state, ProjectProposalState::Created);

    let folder = chat.lab.folders.path().join("Tandem 2");
    assert_eq!(fs::read_to_string(folder.join("PLAN.md")).unwrap(), PLAN);
    assert!(folder.join("sketches").join("home.html").is_file());
    assert!(!folder.join(".git").exists());
    let all = projects(&mut chat.client).await;
    let project = all
        .iter()
        .find(|one| Some(&one.id) == made.project_id.as_ref());
    let project = project.unwrap();
    assert_eq!((&*project.name, project.is_git), ("Tandem 2", false));
    assert_eq!(path(Path::new(&project.path)), path(&folder));

    let now = chat.now().await.unwrap();
    assert_eq!(now.became.as_deref(), Some("Tandem 2"));
    assert!(now.safe_to_remove);
    assert!(chat.folder().join("PLAN.md").is_file());
    let again = chat.create(&card, "Other", false).await.unwrap_err();
    assert_eq!(again.code, ErrorCode::Conflict);
    assert!(!chat.lab.folders.path().join("Other").exists());

    let card = chat.propose("Third").await.unwrap();
    let newest = path(chat.lab.folders.path());
    assert_eq!(path(Path::new(&card.parent)), newest);
    chat.lab.stop().await;
}

#[tokio::test]
async fn with_git_the_project_begins_with_a_commit_of_the_files() {
    let mut chat = Chat::planned().await;
    let card = chat.propose("Tandem").await.unwrap();
    chat.create(&card, "Tandem", true).await.unwrap();
    let folder = chat.lab.folders.path().join("Tandem");
    let files = git(&folder, &["ls-tree", "-r", "--name-only", "HEAD"]);
    assert_eq!(
        files.lines().collect::<Vec<_>>(),
        ["PLAN.md", "sketches/home.html"]
    );
    assert_eq!(git(&folder, &["status", "--porcelain"]), "");
    let all = projects(&mut chat.client).await;
    assert!(all.iter().any(|one| one.name == "Tandem" && one.is_git));
    chat.lab.stop().await;
}

#[tokio::test]
async fn a_folder_that_is_there_is_never_written_to() {
    let mut chat = Chat::planned().await;
    let there = chat.lab.folders.path().join("Tandem");
    fs::create_dir(&there).unwrap();
    let card = chat.propose("Tandem").await.unwrap();
    // Also an empty one is someone's.
    let refused = chat.create(&card, "Tandem", true).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Conflict);
    assert_eq!(fs::read_dir(&there).unwrap().count(), 0);
    fs::write(there.join("PLAN.md"), "mine").unwrap();
    chat.create(&card, "Tandem", false).await.unwrap_err();
    assert_eq!(fs::read_to_string(there.join("PLAN.md")).unwrap(), "mine");
    chat.is_untouched(&card).await;
    chat.create(&card, "Tandem B", false).await.unwrap();
    chat.lab.stop().await;
}

#[tokio::test]
async fn a_project_that_cannot_be_made_leaves_the_chat_and_no_folder() {
    let mut chat = Chat::planned().await;
    let card = chat.propose("Tandem").await.unwrap();
    // Feresa has a project at this path whose folder is gone, so adding it again fails last.
    let folder = chat.lab.folders.path().join("Tandem");
    fs::create_dir(&folder).unwrap();
    chat.client.project(&folder).await;
    fs::remove_dir(&folder).unwrap();
    let refused = chat.create(&card, "Tandem", true).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Conflict);
    assert!(!folder.exists());
    chat.is_untouched(&card).await;
    chat.lab.stop().await;
}

#[tokio::test]
async fn a_newer_card_replaces_the_one_before_and_one_can_be_dismissed() {
    let mut chat = Chat::planned().await;
    let first = chat.propose("Tandem").await.unwrap();
    let second = chat.propose("Duo").await.unwrap();
    assert_eq!(chat.state(&first).await, ProjectProposalState::Replaced);
    chat.create(&first, "Tandem", false).await.unwrap_err();
    assert!(!chat.lab.folders.path().join("Tandem").exists());

    let params = ProjectProposalParams {
        proposal_id: second.id.clone(),
    };
    chat.client.call::<ProjectDismiss>(params).await.unwrap();
    assert_eq!(chat.state(&second).await, ProjectProposalState::Dismissed);
    chat.create(&second, "Duo", false).await.unwrap_err();
    chat.propose("Trio").await.unwrap();
    chat.lab.stop().await;
}

#[tokio::test]
async fn a_chat_goes_with_its_folder_once_the_owner_knows_what_is_in_it() {
    let mut chat = Chat::planned().await;
    let folder = chat.folder().to_path_buf();
    let mut client = chat.lab.client().await;
    let other = start(&mut client).await;
    let report = chat.finish().await;
    assert!(!report.safe);
    assert!(report.left[0].starts_with("2 files in "), "{report:?}");

    let refused = chat.delete(None).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Conflict);
    let check = chat.delete_check().await;
    let own: Vec<_> = check
        .made
        .iter()
        .filter(|it| it.kind == MadeKind::Chat)
        .collect();
    assert_eq!((own.len(), own[0].uncommitted), (1, 2));
    // What came after the owner was told is not part of what they agreed to.
    fs::write(folder.join("new.txt"), "").unwrap();
    chat.delete(check.id).await.unwrap_err();
    assert!(folder.join("new.txt").is_file());

    let agreed = chat.delete_check().await.id;
    let gone = chat.delete(agreed).await.unwrap();
    assert_eq!(gone.folders_stay, None);
    assert!(!folder.exists());
    assert!(Path::new(&other.workdir).is_dir());
    assert!(chat.now().await.is_none());
    chat.lab.stop().await;
}

#[tokio::test]
async fn a_chat_that_became_a_project_is_told_of_only_for_what_came_after() {
    let mut chat = Chat::planned().await;
    let card = chat.propose("Tandem").await.unwrap();
    chat.create(&card, "Tandem", false).await.unwrap();
    let files = |check: DeleteCheck| {
        let own = check.made.into_iter().find(|it| it.kind == MadeKind::Chat);
        own.map(|own| own.uncommitted)
    };
    assert_eq!(files(chat.delete_check().await), Some(0));
    let report = chat.finish().await;
    assert!(report.safe, "{report:?}");
    assert!(chat.folder().join("PLAN.md").is_file());

    // On a clock that has moved on since the files were copied.
    let id = chat.session.id.clone();
    let copied = chat
        .lab
        .core()
        .store
        .call(move |db| sessions::copied_to(db, &id));
    let (project, copied) = copied.await.unwrap().unwrap();
    let copied = u64::try_from(copied).unwrap();
    let later = std::time::UNIX_EPOCH + std::time::Duration::from_millis(copied + 1000);
    let late = fs::File::create(chat.folder().join("late.md")).unwrap();
    late.set_modified(later).unwrap();
    drop(late);
    assert_eq!(files(chat.delete_check().await), Some(1));
    assert!(!chat.finish().await.safe);

    // With the project gone, the chat has the only copy of all of them.
    fs::remove_dir_all(project).unwrap();
    assert_eq!(files(chat.delete_check().await), Some(3));
    chat.lab.stop().await;
}

#[tokio::test]
async fn its_claude_can_change_what_is_in_the_folder_but_not_delete_the_folder() {
    let mut chat = Chat::planned().await;
    let folder = chat.session.workdir.replace('\\', "/");
    let other = start(&mut chat.client).await.workdir.replace('\\', "/");
    for gone in [&folder, &other] {
        let (_, answer) = chat.agent.begin(&format!("rm -rf \"{gone}\"")).await;
        assert!(matches!(answer, HookAnswer::Refuse(_)), "{answer:?}");
    }
    let (_, answer) = chat.agent.begin("rm -rf sketches").await;
    assert!(matches!(answer, HookAnswer::Nothing), "{answer:?}");
    chat.lab.stop().await;
}

#[tokio::test]
async fn a_card_not_decided_on_is_found_again() {
    let mut chat = Chat::planned().await;
    let card = chat.propose("Tandem").await.unwrap();
    let body = ItemBody::ProjectCard {
        proposal_id: Some(card.id.clone()),
        name: "Tandem".into(),
        status: StepStatus::Done,
    };
    let item = Item {
        id: ItemId("card".into()),
        turn_id: Some(TurnId("t1".into())),
        parent_id: None,
        at_ms: 1,
        body,
    };
    chat.agent.emit(ThreadEvent::Upsert { item }).await;
    let thread = &chat.thread;
    let client = &mut chat.client;
    let cards = async |client: &mut Client| {
        let thread_id = thread.clone();
        let asked = client.call::<ThreadCards>(ThreadCardsParams { thread_id });
        asked.await.unwrap().len()
    };
    while cards(client).await == 0 {
        feresa_testing::look_again().await;
    }
    let proposal_id = card.id;
    let params = ProjectProposalParams { proposal_id };
    client.call::<ProjectDismiss>(params).await.unwrap();
    assert_eq!(cards(client).await, 0);
    chat.lab.stop().await;
}

#[tokio::test]
async fn a_folder_a_program_holds_goes_once_it_is_let_go() {
    let mut chat = Chat::planned().await;
    let folder = chat.folder().to_path_buf();
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(folder.join("PLAN.md"))
        .unwrap();
    let agreed = chat.delete_check().await.id;
    chat.delete(agreed).await.unwrap();
    assert!(chat.now().await.is_none());
    assert!(folder.join("PLAN.md").is_file());
    drop(held);
    // The core also looks for what is left as it starts.
    let lab = chat.lab.restart().await;
    feresa_testing::until("the folder goes", || !folder.exists()).await;
    lab.stop().await;
}

#[tokio::test]
async fn an_empty_chat_goes_without_a_word() {
    let mut chat = Chat::new().await;
    let folder = chat.folder().to_path_buf();
    let check = chat.delete_check().await;
    assert!(check.made.iter().all(|it| it.kind != MadeKind::Chat));
    let report = chat.finish().await;
    assert!(report.safe, "{report:?}");
    assert!(folder.is_dir());
    chat.delete(None).await.unwrap();
    assert!(!folder.exists());
    chat.lab.stop().await;
}

#[tokio::test]
async fn what_needs_a_project_is_refused() {
    let mut chat = Chat::new().await;
    let project_id = chat.session.project_id.clone();
    let params = SessionCreateParams {
        project_id: project_id.clone(),
        title: None,
        worktree: true,
        from: None,
        more_issues: Vec::new(),
    };
    let refused = chat.client.call::<SessionCreate>(params).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::BadRequest);
    let params = DraftCreateParams {
        thread_id: chat.thread.clone(),
        title: "[BUG] It breaks".into(),
        body: "It does.".into(),
        labels: vec!["priority: low".into()],
        assignees: Vec::new(),
    };
    let refused = chat.client.call::<DraftCreate>(params).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Conflict);
    let params = ProjectRemoveParams {
        project_id,
        agreed: None,
    };
    let refused = chat.client.call::<ProjectRemove>(params).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Conflict);
    assert!(chat.now().await.is_some());
    chat.lab.stop().await;
}
