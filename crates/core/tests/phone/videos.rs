//! Videos that go with a message from the phone.

use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_agents::Input;
use feresa_phone::{NewFile, NewVideos, SessionPicks, TransferState};
use feresa_phone_protocol::{Failure, FileInfo, Reply, Request, RowBody};
use feresa_protocol::*;
use feresa_testing::until;

use super::files::{App, big, names};
use super::lab::{Lab, within};

const SEND: &str = "0193a7f0-aaaa-7bbb-8ccc-0123456789ab";

fn kept(lab: &Lab, thread: &str) -> PathBuf {
    lab.dir.path().join("videos").join(thread)
}

fn moving(app: &App) -> Vec<String> {
    names(&app.dir.path().join("own").join("moving"))
}

/// The videos of a message that says "Look", in the order the agent is told of them.
fn paths(given: &Input) -> Vec<PathBuf> {
    let Input::Send { text, .. } = given else {
        panic!("{given:?}");
    };
    let references = text.strip_prefix("Look\n\n@").expect(text);
    let one = |path: &str| PathBuf::from(path.trim_matches('"'));
    references.split(" @").map(one).collect()
}

fn with(files: Vec<NewFile>) -> Option<NewVideos> {
    let send_id = SEND.into();
    Some(NewVideos {
        send_id,
        again: Vec::new(),
        files,
    })
}

async fn delete(lab: &mut Lab, session_id: SessionId) {
    let gone = SessionDeleteParams {
        session_id,
        delete_branch: true,
        force: true,
        agreed: None,
    };
    lab.window.call::<SessionDelete>(gone).await.unwrap();
}

#[tokio::test]
async fn videos_go_before_their_message_and_leave_with_the_session() {
    let mut lab = Lab::new().await;
    let app = App::paired(&mut lab).await;
    let (thread, mut agent) = lab.chat("Queue").await;
    agent.ends("turn").await;
    let id = thread.id.0.clone();
    // Photos can call two of them the same.
    let second = NewFile {
        name: "clip one.mov".into(),
        ..app.new_file("another", b"short")
    };
    let videos = vec![app.new_file("Clip one.MOV", &big()), second];
    let sent = app
        .phone()
        .send(id.clone(), "Look".into(), Vec::new(), with(videos), 60_000);
    within("sending", sent).await.unwrap();

    let there = paths(&agent.answer().await);
    let called = there.iter().map(|path| path.file_name().unwrap());
    assert!(called.eq(["Clip one.MOV", "clip one (2).mov"]), "{there:?}");
    assert!(there[0].is_absolute());
    assert_eq!(fs::read(&there[0]).unwrap(), big());
    assert_eq!(fs::read(&there[1]).unwrap(), b"short");
    until("the phone keeps nothing of them", || {
        app.phone().transfers().is_empty() && moving(&app).is_empty()
    })
    .await;

    let page = within("the chat", app.phone().open_chat(id.clone())).await;
    let shown = page
        .unwrap()
        .rows
        .into_iter()
        .find_map(|row| match row.body {
            RowBody::You { text, files, .. } if !files.is_empty() => Some((text, files.len())),
            _ => None,
        });
    assert_eq!(shown, Some(("Look".into(), 2)));

    drop(agent);
    delete(&mut lab, thread.session_id).await;
    until("they are deleted", || !kept(&lab, &id).exists()).await;
    lab.stop().await;
}

#[tokio::test]
async fn a_session_starts_with_a_video_alone() {
    let mut lab = Lab::new().await;
    let app = App::paired(&mut lab).await;
    app.phone().connect().await;
    let picks = SessionPicks {
        device: None,
        project_id: lab.project.id.0.clone(),
        project: String::new(),
        worktree: false,
        issue: None,
        model: None,
        effort: None,
        mode: None,
    };
    let videos = vec![app.new_file("a.mov", b"video")];
    let started = app
        .phone()
        .start(picks, String::new(), Vec::new(), with(videos));
    let id = within("starting", started).await.unwrap();
    let given = lab.agent().await.answer().await;
    let Input::Send { text, .. } = given else {
        panic!("{given:?}");
    };
    let path = Path::new(text.strip_prefix('@').unwrap());
    assert!(path.starts_with(kept(&lab, &id)), "{text}");
    assert_eq!(fs::read(path).unwrap(), b"video");
    lab.stop().await;
}

#[tokio::test]
async fn a_message_taken_back_brings_its_video_and_leaves_none_on_the_pc() {
    let mut lab = Lab::new().await;
    let app = App::paired(&mut lab).await;
    app.phone().connect().await;
    let gone = lab.window.new_chat(&lab.project.id, "Gone").await;
    delete(&mut lab, gone.session_id).await;
    let id = gone.id.0;
    let videos = vec![app.new_file("a.mov", b"video")];
    let sent = app
        .phone()
        .send(id.clone(), "Look".into(), Vec::new(), with(videos), 60_000);
    within("sending", sent).await.unwrap_err();
    assert_eq!(names(&kept(&lab, &id)).len(), 1, "it never got there");
    let waiting = app.phone().waiting_messages(id.clone());
    assert!(waiting[0].refused.is_some() && waiting[0].can_change);
    let state = &app.phone().transfers()[0].state;
    assert!(matches!(state, TransferState::Failed { .. }), "{state:?}");

    let back = app.phone().take_back(waiting[0].send_id.clone()).unwrap();
    assert_eq!(back.videos[0].name, "a.mov");
    assert_eq!(fs::read(&back.videos[0].path).unwrap(), b"video");
    fs::remove_file(&back.videos[0].path).unwrap();
    until("nothing is left of it", || {
        names(&kept(&lab, &id)).is_empty()
            && moving(&app).is_empty()
            && app.phone().transfers().is_empty()
    })
    .await;
    lab.stop().await;
}

#[tokio::test]
async fn videos_in_place_outlast_the_core_and_stay_once_their_message_is_in() {
    let mut lab = Lab::new().await;
    let thread = lab.window.new_chat(&lab.project.id, "Chat").await;
    let (mut phone, mut link) = lab.phone().await;
    let id = thread.id.0.clone();
    let bring = |send_id: &str, thread_id: &str| Request::BringVideos {
        send_id: send_id.into(),
        thread_id: thread_id.into(),
        files: vec![FileInfo {
            name: "a.mov".into(),
            bytes: 5,
            modified_ms: None,
        }],
    };
    for (send_id, thread_id) in [("../up", &*id), (SEND, "../up")] {
        let refused = link.fails(bring(send_id, thread_id)).await;
        assert_eq!(refused, Failure::Other);
    }
    // Its size is right, so an answer other than this one would tell that it is there.
    fs::write(lab.dir.path().join("videos.txt"), "12345").unwrap();
    let outside = lab.dir.path().join("videos.txt").display().to_string();
    for name in [&*outside, "../../../videos.txt", "..\\..\\..\\videos.txt"] {
        let mut there = bring(SEND, &id);
        if let Request::BringVideos { files, .. } = &mut there {
            files[0].name = name.into();
        }
        assert_eq!(link.fails(there).await, Failure::Other, "{name}");
    }
    let bytes = async |link: &mut super::lab::Link| match link.ask(bring(SEND, &id)).await {
        Reply::Held { bytes, .. } => bytes,
        other => panic!("{other:?}"),
    };
    assert_eq!(bytes(&mut link).await, [0]);
    let part = Request::FilePart {
        batch_id: SEND.into(),
        file: 0,
        at: 0,
        data: BASE64.encode("video"),
    };
    assert_eq!(link.ask(part).await, Reply::Done {});
    let place = Request::PlaceFiles {
        batch_id: SEND.into(),
    };
    let placed = Reply::Placed {
        placed: 1,
        notes: Vec::new(),
    };
    assert_eq!(link.ask(place.clone()).await, placed);

    let mut lab = lab.restart().await;
    phone.moved_to(&lab.code().await);
    let mut link = phone.link().await;
    assert_eq!(bytes(&mut link).await, [5], "it would be sent twice");
    assert_eq!(link.ask(place).await, placed);
    let send = |name: &str| Request::Send {
        send_id: SEND.into(),
        thread_id: id.clone(),
        text: "Look".into(),
        pictures: Vec::new(),
        videos: vec![name.into()],
    };
    for name in [
        "b.mov".to_owned(),
        format!("../{SEND}/a.mov"),
        format!("{id}/{SEND}/b.mov"),
        format!("{id}/{SEND}/../{SEND}/a.mov"),
        format!("{id}/../{SEND}/a.mov"),
    ] {
        assert_eq!(link.fails(send(&name)).await, Failure::Other, "{name}");
    }
    assert_eq!(link.ask(send("a.mov")).await, Reply::Sent {});
    let there = paths(&lab.agent().await.answer().await);
    // A phone that never heard of it takes the message back.
    let drop = Request::DropFiles {
        batch_id: SEND.into(),
    };
    assert_eq!(link.ask(drop).await, Reply::Done {});
    assert_eq!(fs::read(&there[0]).unwrap(), b"video");
    lab.stop().await;
}
