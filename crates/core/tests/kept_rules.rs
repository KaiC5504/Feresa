//! Rules a rewrite can drop without another test noticing: an odd answer refuses a move, what a crash
//! left half written is passed over, a draft is free again after a failed post, and pictures are
//! told by their bytes.

mod common;
#[path = "moves/lab.rs"]
#[allow(dead_code, reason = "this file uses a part of it")]
mod lab;
#[path = "common/pair.rs"]
mod pair;
#[path = "common/played.rs"]
mod played;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use feresa_core::claude_home::{ClaudeHome, HomeStatus};
use feresa_core::github::Images;
use feresa_core::store::moves::{self, MoveState};
use feresa_core::{Stop, drafts};
use feresa_link::LINK_VERSION;
use feresa_link::memory::Network;
use feresa_protocol::*;
use futures_util::future::BoxFuture;
use serde_json::json;

use lab::{
    Lab, WORKTREE, add_project, ask, changes, files, make_project, picture, until_clear,
    until_state, write,
};
use pair::Device;
use played::{Played, hello, reply};

struct SignedIn(PathBuf);

impl ClaudeHome for SignedIn {
    fn status(&self) -> BoxFuture<'static, anyhow::Result<HomeStatus>> {
        let status = HomeStatus {
            signed_in: true,
            projects_dir: self.0.clone(),
            version: "2.1.0".into(),
        };
        Box::pin(async { Ok(status) })
    }
}

/// A session of the project in `folder`, which this makes, in the project's own folder.
async fn session_in(device: &mut Device, folder: &Path) -> Session {
    make_project(folder);
    let project_id = add_project(device, folder).await;
    let made = device.client.call::<SessionCreate>(SessionCreateParams {
        project_id,
        title: None,
        worktree: false,
        from: None,
        more_issues: Vec::new(),
    });
    made.await.unwrap()
}

#[tokio::test]
async fn a_move_is_refused_when_the_check_gets_an_answer_of_another_kind() {
    let folders = feresa_testing::tempdir().unwrap();
    let network = Network::new();
    let conversations = folders.path().join("conversations");
    let set_up: pair::Setup = Arc::new(move |config| {
        config.claude_home = Arc::new(SignedIn(conversations.clone()));
    });
    let mut pc = Device::start_with(network.clone(), "PC", set_up).await;
    let session = session_in(&mut pc, &folders.path().join("app")).await;
    let mut laptop = Played::paired(&network, &mut pc, hello("Laptop")).await;
    let device_id = pc.paired_with().await.id;

    let moving = pc.client.call::<SessionMove>(SessionMoveParams {
        session_id: session.id.clone(),
        device_id,
        thread_id: None,
        running: None,
        project_folder: None,
        continue_with: None,
    });
    let answering = async {
        loop {
            let (asked, mut stream) = laptop.asked().await;
            if asked["said"]["ask"]["check"].is_object() {
                let other = json!({"answer": {"room": {"spare": true}}});
                return reply(&mut stream, LINK_VERSION, other).await;
            }
        }
    };
    let (moved, ()) = tokio::join!(moving, answering);
    assert_eq!(
        moved.unwrap_err().message,
        "Laptop gave an answer that makes no sense."
    );
    let moves = pc.client.call::<MoveList>(Empty {}).await.unwrap();
    assert_eq!(moves, []);
    let sessions = pc.client.call::<SessionList>(SessionListParams {
        project_id: Some(session.project_id),
    });
    assert!(sessions.await.unwrap()[0].place.is_here());
    pc.stop(Stop::Quit).await;
}

/// The one entry of a folder whose name begins so.
fn one(folder: &Path, begins: &str) -> PathBuf {
    let inside = std::fs::read_dir(folder).unwrap();
    let mut paths = inside.map(|entry| entry.unwrap().path());
    let begins = |path: &PathBuf| {
        let name = path.file_name().unwrap().to_string_lossy();
        name.starts_with(begins)
    };
    paths.find(begins).unwrap()
}

/// Leaves the first half of a file under another name, as a crash while writing it anew does.
fn half_written(file: &Path, new: &str) {
    let whole = std::fs::read(file).unwrap();
    std::fs::write(file.with_file_name(new), &whole[..whole.len() / 2]).unwrap();
}

#[tokio::test]
async fn half_written_files_of_an_undo_do_not_hide_the_whole_ones() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let folder = lab.session_at(&lab.pc).await.unwrap().workdir;
    write(Path::new(&folder), ".env", "KEY=1\n");
    let before = picture(&lab, &lab.laptop, "laptop").await;

    // The laptop's core ends once all has landed, before the session is its own.
    lab.laptop_agents.after_ms.store(30_000, Ordering::SeqCst);
    let mut way = lab.there();
    let params = way.params();
    way.start(params).await.unwrap();
    let agents = &lab.laptop_agents.count;
    let starting = || agents.load(Ordering::SeqCst) > 0;
    feresa_testing::until("its agent is started", starting).await;
    let (pc, laptop) = lab.peers();
    lab.network.cut(pc, laptop);
    lab.laptop.stop(Stop::Quit).await;

    let staging = one(&lab.laptop.data_dir().join("incoming"), "");
    half_written(&staging.join("undo~.json"), "undo~.tmp");
    // One file is changed since, and what comes after it cannot be undone yet.
    let landed = files(&lab, "laptop").into_keys();
    let mut landed = landed.filter(|name| !before.contains_key(name));
    let env = landed.find(|name| Path::new(name).ends_with(".env"));
    let env = lab.root.join("laptop").join(env.unwrap());
    std::fs::write(&env, "KEY=2\n").unwrap();
    let aside = staging.join("aside~");
    let in_the_way = one(&aside, "conversations-").join("outcome.json");
    std::fs::create_dir(&in_the_way).unwrap();
    let outcome = one(&aside, "ignored-").join("outcome.json");
    lab.laptop.start_again().await;
    feresa_testing::until("the undo says what it left", || outcome.is_file()).await;
    lab.laptop.stop(Stop::Quit).await;

    // Only the outcome still knows of the change.
    half_written(&outcome, "outcome.json.new");
    std::fs::remove_file(&env).unwrap();
    std::fs::remove_dir(&in_the_way).unwrap();
    lab.laptop.start_again().await;
    until_state(&lab.laptop, MoveState::Undone).await;
    until_clear(&lab.laptop).await;
    let id = MoveId(staging.file_name().unwrap().to_str().unwrap().into());
    let store = &lab.laptop.core().store;
    let row = store.call(move |db| moves::get(db, &id)).await.unwrap();
    assert_eq!(
        row.unwrap().plan["notes"],
        json!(["Left on Laptop, as it was changed there meanwhile: .env."])
    );
    let now = picture(&lab, &lab.laptop, "laptop").await;
    assert_eq!(changes(&before, &now), [""; 0]);
    assert_eq!(lab.runs_on().await, ["PC"]);
}

#[tokio::test]
async fn a_draft_whose_post_failed_can_be_edited_and_discarded() {
    let folders = feresa_testing::tempdir().unwrap();
    let mut pc = Device::start(Network::new(), "PC").await;
    let session = session_in(&mut pc, &folders.path().join("app")).await;
    let chat = pc.client.call::<ThreadCreate>(ThreadCreateParams {
        session_id: session.id,
        agent: AgentKind::Claude,
    });
    let thread_id = chat.await.unwrap().id;
    let core = pc.core().clone();
    let made = drafts::create(
        &core,
        DraftCreateParams {
            thread_id,
            title: "Crash on save".into(),
            body: "It crashes.".into(),
            labels: Vec::new(),
            assignees: Vec::new(),
        },
    );
    let draft_id = made.await.unwrap().id;
    let fails = async || {
        let failed = drafts::post(&core, draft_id.clone(), |_, _| async {
            Err(RpcError {
                code: ErrorCode::GithubUnavailable,
                message: "gh is signed out.".into(),
            })
        });
        assert_eq!(failed.await.unwrap_err().message, "gh is signed out.");
    };

    fails().await;
    let edited = drafts::update(
        &core,
        DraftUpdateParams {
            draft_id: draft_id.clone(),
            title: None,
            body: Some("It crashes on every save.".into()),
            labels: None,
            assignees: None,
        },
    );
    assert_eq!(edited.await.unwrap().body, "It crashes on every save.");
    fails().await;
    let discarded = drafts::discard(&core, draft_id.clone()).await.unwrap();
    assert_eq!(discarded.state, DraftState::Discarded);
    pc.stop(Stop::Quit).await;
}

#[tokio::test]
async fn an_avif_and_a_bmp_picture_are_told_by_their_bytes() {
    const URL: &str = "https://github.com/user-attachments/assets/1";
    /// Where that picture is kept, so nothing is fetched.
    const KEPT: &str = "d75a3e1027e2cefe.full";
    for (bytes, media_type) in [
        (&b"\0\0\0\x20ftypavif\0\0\0\0avifmif1"[..], "image/avif"),
        (b"\0\0\0\x20ftypavis\0\0\0\0avismsf1", "image/avif"),
        (b"BM\x3A\0\0\0\0\0\0\0\x36\0\0\0", "image/bmp"),
    ] {
        let cache = feresa_testing::tempdir().unwrap();
        std::fs::write(cache.path().join(KEPT), bytes).unwrap();
        let images = Images::new(cache.path().into());
        for full in [true, false] {
            let image = images.get(URL, full).await.unwrap();
            assert_eq!(image.media_type, media_type);
            assert_eq!(image.data_base64, STANDARD.encode(bytes));
        }
    }
}
