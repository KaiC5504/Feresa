//! What two paired devices say to each other, and the parts of a move they send.

#[path = "common/pair.rs"]
mod pair;
#[path = "common/played.rs"]
mod played;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feresa_core::Stop;
use feresa_core::moves::wire::{self, Answer, Ask, Part};
use feresa_core::store::moves::{self, MoveRow, MoveState};
use feresa_link::memory::Network;
use feresa_link::{LINK_VERSION, Stream, frame};
use feresa_protocol::*;
use feresa_testing::until;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::{Instant, pause, resume, timeout};

use pair::Device;
use played::{
    Played, TIMEOUT, Tapped, announce, hello, peer, prepare, receiving, reply, two_paired,
    write_file,
};

fn files_in(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).unwrap();
    entries
        .map(|it| it.unwrap().file_name().into_string().unwrap())
        .collect()
}

#[tokio::test]
async fn an_older_link_version_is_named() {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let mut laptop = Played::paired(&network, &mut pc, hello("Laptop")).await;
    let id = pc.paired_with().await.id;

    for (theirs, sentence) in [
        (LINK_VERSION - 1, "Update Feresa on Laptop first."),
        (LINK_VERSION + 1, "Update Feresa on this device first."),
    ] {
        let core = pc.core().clone();
        let to = id.clone();
        let asking =
            tokio::spawn(async move { core.devices.ask(&to, Ask::Epochs(Vec::new())).await });
        let (_, mut stream) = laptop.asked().await;
        reply(&mut stream, theirs, json!({"what": "is this"})).await;
        let answer = asking.await.unwrap().unwrap();
        assert!(
            matches!(&answer, Answer::Refused(why) if why == sentence),
            "{answer:?}"
        );

        let (_dir, path, _) = write_file(10);
        let part = Part::of(MoveId("m".into()), "work", &path).unwrap();
        let core = pc.core().clone();
        let to = id.clone();
        let sending =
            tokio::spawn(async move { core.devices.send_part(&to, part, &path, |_| ()).await });
        let (_, mut stream) = laptop.asked().await;
        reply(&mut stream, theirs, json!({"what": "is this"})).await;
        assert_eq!(sending.await.unwrap().unwrap_err().to_string(), sentence);
    }

    // The other way round, only a Hello is answered.
    let answer = laptop
        .ask(&pc, LINK_VERSION + 1, json!({"ask": {"epochs": []}}))
        .await;
    assert_eq!(answer["version"], LINK_VERSION);
    assert!(answer["said"]["answer"]["refused"].is_string(), "{answer}");
    let greeting =
        json!({"ask": {"hello": {"version": LINK_VERSION + 1, "name": "Laptop", "kind": "watch"}}});
    let answer = laptop.ask(&pc, LINK_VERSION + 1, greeting).await;
    let answer = &answer["said"]["answer"]["hello"];
    assert_eq!(answer["version"], LINK_VERSION);
    assert_eq!(answer["name"], "PC");
}

#[tokio::test]
async fn a_part_arrives_whole() {
    let (_network, mut pc, mut laptop) = two_paired().await;
    let to = pc.paired_with().await.id;
    let from = laptop.paired_with().await.id;
    let (move_id, staging) = receiving(&laptop, &from, "m1").await;

    for bytes in [0, 10, 700_001] {
        let (_dir, path, content) = write_file(bytes);
        let part = Part::of(move_id.clone(), "work", &path).unwrap();
        assert_eq!(part.bytes, bytes as u64);
        announce(&laptop, &part).await;
        let sent = Arc::new(Mutex::new(Vec::new()));
        let told = sent.clone();
        let progress = move |sent| told.lock().unwrap().push(sent);
        let sending = pc.core().devices.send_part(&to, part, &path, progress);
        sending.await.unwrap();
        assert!(std::fs::read(staging.join("work")).unwrap() == content);
        assert_eq!(files_in(&staging), ["work"]);
        let sent = sent.lock().unwrap();
        assert!(sent.is_sorted());
        assert_eq!(sent.last().copied().unwrap_or(0), bytes as u64);
    }
}

#[tokio::test]
async fn a_part_named_with_dots_and_slashes_is_refused() {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let laptop = Played::paired(&network, &mut pc, hello("Laptop")).await;
    let from = pc.paired_with().await.id;
    let (_, staging) = receiving(&pc, &from, "m1").await;
    let outside = staging.parent().unwrap().to_path_buf();

    let sha256 = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    let part = |name: &str| Part {
        move_id: MoveId("m1".into()),
        name: name.into(),
        bytes: 0,
        sha256: sha256.into(),
    };
    let long = "a".repeat(101);
    for name in [
        "../up", "..\\up", "a/b", "a\\b", "..", ".", "...", "", "C:up", "a b", "up.", "NUL",
        "con.txt", "Lpt1", "naïve", &long,
    ] {
        announce(&pc, &part(name)).await;
        let answer = laptop
            .ask(&pc, LINK_VERSION, json!({"part": part(name)}))
            .await;
        let refused = &answer["said"]["answer"]["refused"];
        assert!(refused.is_string(), "{name}: {answer}");
    }
    assert!(files_in(&staging).is_empty());
    assert_eq!(files_in(&outside), ["m1"]);

    let plain = part("work-1.a_B");
    announce(&pc, &plain).await;
    let answer = laptop.ask(&pc, LINK_VERSION, json!({"part": plain})).await;
    assert_eq!(answer["said"], "received");
    assert_eq!(files_in(&staging), ["work-1.a_B"]);
}

#[test]
fn a_move_named_like_a_path_has_no_staging_folder() {
    let data = Path::new(r"C:\data");
    let id = |id: &str| MoveId(id.into());
    assert_eq!(
        wire::staging(data, &id("0193-ab")),
        Some(data.join("incoming").join("0193-ab"))
    );
    for climbing in ["..", "../x", r"C:\x", "", "nul"] {
        assert_eq!(wire::staging(data, &id(climbing)), None, "{climbing}");
    }
}

#[tokio::test]
async fn a_part_with_a_wrong_hash_is_refused() {
    let (_network, mut pc, mut laptop) = two_paired().await;
    let to = pc.paired_with().await.id;
    let from = laptop.paired_with().await.id;
    let (move_id, staging) = receiving(&laptop, &from, "m1").await;
    let (_dir, path, _) = write_file(300_000);
    let mut part = Part::of(move_id, "work", &path).unwrap();
    part.sha256 = "0".repeat(64);
    announce(&laptop, &part).await;
    let devices = &pc.core().devices;
    let sending = devices.send_part(&to, part.clone(), &path, |_| ());
    let refused = sending.await.unwrap_err().to_string();
    assert_eq!(refused, "What was sent arrived damaged.");
    assert!(files_in(&staging).is_empty());

    // The file is shorter by now than the part says.
    part.bytes += 1;
    announce(&laptop, &part).await;
    let sending = devices.send_part(&to, part, &path, |_| ());
    let unread = sending.await.unwrap_err().to_string();
    assert_eq!(unread, "A file of the move could not be read.");
    until("nothing is staged", || files_in(&staging).is_empty()).await;
}

#[tokio::test]
async fn a_part_of_no_move_from_that_device_is_refused() {
    let (_network, mut pc, mut laptop) = two_paired().await;
    let to = pc.paired_with().await.id;
    let from = laptop.paired_with().await.id;
    let stranger = DeviceId("ab".repeat(32));
    let (others, others_staging) = receiving(&laptop, &stranger, "others").await;
    let (ended, ended_staging) = receiving(&laptop, &from, "ended").await;
    let row = {
        let id = ended.clone();
        let store = &laptop.core().store;
        store.call(move |db| moves::get(db, &id)).await.unwrap()
    };
    let undone = MoveRow {
        state: MoveState::Undone,
        ..row.unwrap()
    };
    let store = &laptop.core().store;
    store
        .call(move |db| moves::save(db, &undone))
        .await
        .unwrap();

    let (_dir, path, _) = write_file(2 << 20);
    for id in [MoveId("unknown".into()), others, ended] {
        let part = Part::of(id, "work", &path).unwrap();
        let sending = pc.core().devices.send_part(&to, part, &path, |_| ());
        let refused = sending.await.unwrap_err().to_string();
        assert_eq!(refused, "The other device knows nothing of this move.");
    }
    assert!(files_in(&others_staging).is_empty());
    assert!(files_in(&ended_staging).is_empty());
    assert!(!laptop.data_dir().join("incoming").join("unknown").exists());
}

#[tokio::test]
async fn a_part_that_was_not_announced_is_refused() {
    let (_network, mut pc, mut laptop) = two_paired().await;
    let to = pc.paired_with().await.id;
    let from = laptop.paired_with().await.id;
    let (move_id, staging) = receiving(&laptop, &from, "m1").await;
    let (_dir, path, _) = write_file(300);
    let part = Part::of(move_id, "work", &path).unwrap();
    let devices = &pc.core().devices;
    let none_yet = devices.send_part(&to, part.clone(), &path, |_| ()).await;
    assert!(none_yet.is_err());
    announce(&laptop, &part).await;

    for other in [
        Part {
            name: "work2".into(),
            ..part.clone()
        },
        Part {
            bytes: 299,
            ..part.clone()
        },
        Part {
            sha256: "0".repeat(64),
            ..part.clone()
        },
    ] {
        let refused = devices.send_part(&to, other, &path, |_| ()).await;
        assert_eq!(
            refused.unwrap_err().to_string(),
            "The other device was not told of this part of the move."
        );
        assert!(files_in(&staging).is_empty());
    }
    devices.send_part(&to, part, &path, |_| ()).await.unwrap();
    assert_eq!(files_in(&staging), ["work"]);
}

#[tokio::test]
async fn a_part_cut_short_leaves_nothing_behind() {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let laptop = Played::paired(&network, &mut pc, hello("Laptop")).await;
    let from = pc.paired_with().await.id;
    let (_, staging) = receiving(&pc, &from, "m1").await;
    let part = |bytes| Part {
        move_id: MoveId("m1".into()),
        name: "work".into(),
        bytes,
        sha256: "0".repeat(64),
    };
    announce(&pc, &part(100)).await;
    let half = json!({"part": part(100)});
    let mut stream = laptop.say(&pc, LINK_VERSION, half.clone()).await;
    stream.send.write_all(&[1; 40]).await.unwrap();
    drop(stream.send);
    let answer: Value = frame::read(&mut stream.recv).await.unwrap();
    assert!(answer["said"]["answer"]["refused"].is_string(), "{answer}");
    assert!(files_in(&staging).is_empty());

    let mut stream = laptop.say(&pc, LINK_VERSION, half).await;
    stream.send.write_all(&[1; 40]).await.unwrap();
    until("a file is staged", || !files_in(&staging).is_empty()).await;
    network.cut(peer(&from), laptop.id_at(&pc));
    until("nothing is staged", || files_in(&staging).is_empty()).await;

    network.heal(peer(&from), laptop.id_at(&pc));
    pc.client.until_online(true).await;
    announce(&pc, &part(1 << 60)).await;
    let answer = laptop
        .ask(&pc, LINK_VERSION, json!({"part": part(1 << 60)}))
        .await;
    assert!(answer["said"]["answer"]["refused"].is_string(), "{answer}");
    assert!(files_in(&staging).is_empty());
}

#[tokio::test]
async fn a_move_is_refused_in_plain_words() {
    let (_network, mut pc, _laptop) = two_paired().await;
    let to = pc.paired_with().await.id;
    let move_id = || MoveId("m".into());
    for ask in [
        Ask::Prepare(Box::new(prepare(&move_id()))),
        Ask::Install { move_id: move_id() },
        Ask::Go { move_id: move_id() },
    ] {
        let answer = pc.core().devices.ask(&to, ask).await.unwrap();
        assert!(
            matches!(&answer, Answer::Refused(why) if why.ends_with('.')),
            "{answer:?}"
        );
    }
    // One it does not know leaves nothing to undo, and nothing to wait for.
    for (ask, wanted) in [
        (
            Ask::Cancel { move_id: move_id() },
            Answer::Cancelled { left: Vec::new() },
        ),
        (
            Ask::WhatOf { move_id: move_id() },
            Answer::MoveIs(MoveState::Cancelled),
        ),
        (
            Ask::Epochs(vec![(SessionId("s".into()), 3)]),
            Answer::Epochs(Vec::new()),
        ),
    ] {
        assert_eq!(pc.core().devices.ask(&to, ask).await.unwrap(), wanted);
    }
}

#[tokio::test]
async fn what_a_device_sent_before_it_was_unpaired_is_dropped() {
    let links = Tapped::new();
    let mut pc = Device::start(links.clone(), "PC").await;
    let _laptop = Played::paired(&links.network, &mut pc, hello("Laptop")).await;
    let id = pc.paired_with().await.id;
    let read_later = links.slip_in(&id).await;
    let device_id = id.clone();
    pc.client
        .call::<DeviceUnpair>(DeviceUnpairParams { device_id })
        .await
        .unwrap();
    let taken_later = links.slip_in(&id).await;
    for mut stream in [read_later, taken_later] {
        let said = json!({"version": LINK_VERSION, "said": {"ask": {"hello": hello("Laptop")}}});
        // Fails when the stream is dropped already.
        let _ = frame::write(&mut stream.send, &said).await;
        let mut answer = Vec::new();
        timeout(TIMEOUT, stream.recv.read_to_end(&mut answer))
            .await
            .expect("the stream stayed open")
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&answer), "");
    }
}

/// A core that is taking in a part of a move, of which half has come.
async fn half_a_part() -> (Arc<Tapped>, Device, Stream, PathBuf) {
    let links = Tapped::new();
    let mut pc = Device::start(links.clone(), "PC").await;
    let _laptop = Played::paired(&links.network, &mut pc, hello("Laptop")).await;
    let id = pc.paired_with().await.id;
    let (move_id, staging) = receiving(&pc, &id, "m1").await;
    let (_dir, path, content) = write_file(100);
    let part = Part::of(move_id, "work", &path).unwrap();
    announce(&pc, &part).await;
    let mut stream = links.slip_in(&id).await;
    let said = json!({"version": LINK_VERSION, "said": {"part": part}});
    frame::write(&mut stream.send, &said).await.unwrap();
    stream.send.write_all(&content[..50]).await.unwrap();
    until("a file is staged", || !files_in(&staging).is_empty()).await;
    (links, pc, stream, staging)
}

#[tokio::test]
async fn a_stop_waits_for_work_for_another_device() {
    let (_links, mut pc, mut stream, staging) = half_a_part().await;
    let (_dir, _, content) = write_file(100);
    let stopped = AtomicBool::new(false);
    let stopping = async {
        pc.stop(Stop::Handover).await;
        stopped.store(true, Ordering::SeqCst);
        assert_eq!(files_in(&staging), ["work"]);
    };
    let finishing = async {
        feresa_testing::pause(
            Duration::from_millis(500),
            "the stop may not end in this time",
        )
        .await;
        assert!(!stopped.load(Ordering::SeqCst), "it did not wait");
        stream.send.write_all(&content[50..]).await.unwrap();
    };
    tokio::join!(stopping, finishing);
}

#[tokio::test]
async fn a_stop_ends_work_for_another_device_that_takes_too_long() {
    let (_links, mut pc, _stream, staging) = half_a_part().await;
    pause();
    let since = Instant::now();
    pc.stop(Stop::Handover).await;
    assert!(since.elapsed() < Duration::from_secs(15));
    resume();
    assert!(files_in(&staging).is_empty(), "the work went on");
}

#[tokio::test]
async fn garbage_from_a_paired_device_changes_nothing() {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let laptop = Played::paired(&network, &mut pc, hello("Laptop")).await;
    for said in [json!(null), json!({"ask": "what"}), json!({"part": {}})] {
        let mut stream = laptop.say(&pc, LINK_VERSION, said).await;
        let mut rest = Vec::new();
        timeout(TIMEOUT, stream.recv.read_to_end(&mut rest))
            .await
            .expect("the stream stayed open")
            .unwrap();
        assert!(rest.is_empty());
    }
    let id = laptop.id_at(&pc);
    let mut stream = laptop.link.open(id).await.unwrap();
    stream.send.write_u32_le(u32::MAX).await.unwrap();
    assert!(stream.recv.read_u8().await.is_err());

    // One that says nothing at all is dropped after ten seconds.
    let mut stream = laptop.link.open(id).await.unwrap();
    pause();
    let since = Instant::now();
    assert!(stream.recv.read_u8().await.is_err());
    assert!(since.elapsed() <= Duration::from_secs(11));
    resume();

    let answer = laptop
        .ask(&pc, LINK_VERSION, json!({"ask": {"epochs": []}}))
        .await;
    assert_eq!(answer["said"]["answer"]["epochs"], json!([]), "{answer}");
}

#[tokio::test]
async fn a_sleeping_device_is_given_up() {
    let (network, mut pc, mut laptop) = two_paired().await;
    let to = pc.paired_with().await.id;
    let from = laptop.paired_with().await.id;
    let (move_id, _) = receiving(&laptop, &from, "m1").await;
    let (_dir, path, _) = write_file(5 << 20);
    let part = Part::of(move_id, "work", &path).unwrap();
    announce(&laptop, &part).await;
    let devices = &pc.core().devices;

    network.stall(peer(&to), peer(&from));
    pause();
    let since = Instant::now();
    assert!(devices.ask(&to, Ask::Epochs(Vec::new())).await.is_err());
    assert_eq!(since.elapsed().as_secs(), 10);
    resume();
    network.heal(peer(&to), peer(&from));

    // It falls asleep in the middle of a part.
    let stalling = network.clone();
    let (a, b) = (peer(&to), peer(&from));
    let progress = move |sent| {
        if sent > 1 << 20 {
            stalling.stall(a, b);
        }
    };
    pause();
    let since = Instant::now();
    let failed = devices.send_part(&to, part, &path, progress).await;
    assert_eq!(failed.unwrap_err().to_string(), "Laptop stopped answering.");
    assert!((30..32).contains(&since.elapsed().as_secs()));
}

#[tokio::test]
async fn a_device_that_says_it_is_working_is_waited_for() {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let mut laptop = Played::paired(&network, &mut pc, hello("Laptop")).await;
    let id = pc.paired_with().await.id;
    let core = pc.core().clone();
    pause();
    let ask = Ask::Install {
        move_id: MoveId("m".into()),
    };
    let asking = tokio::spawn(async move { core.devices.ask(&id, ask).await });
    let (_, mut stream) = laptop.asked().await;
    for _ in 0..8 {
        feresa_testing::pause(Duration::from_secs(8), "the test's own clock moves on").await;
        reply(&mut stream, LINK_VERSION, json!("working")).await;
    }
    let installed = json!({"answer": {"installed": {"left_out": ["a.p8"]}}});
    reply(&mut stream, LINK_VERSION, installed).await;
    let answer = asking.await.unwrap().unwrap();
    assert!(
        matches!(&answer, Answer::Installed { left_out, .. } if left_out == &["a.p8"]),
        "{answer:?}"
    );

    let (_dir, path, _) = write_file(100);
    let part = Part::of(MoveId("m".into()), "work", &path).unwrap();
    let id = pc.core().devices.by_name("laptop").unwrap().id;
    let core = pc.core().clone();
    let sending =
        tokio::spawn(async move { core.devices.send_part(&id, part, &path, |_| ()).await });
    let (_, mut stream) = laptop.asked().await;
    for _ in 0..3 {
        feresa_testing::pause(Duration::from_secs(25), "the test's own clock moves on").await;
        reply(&mut stream, LINK_VERSION, json!("working")).await;
    }
    reply(&mut stream, LINK_VERSION, json!("received")).await;
    sending.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_slow_part_is_said_to_be_coming() {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let laptop = Played::paired(&network, &mut pc, hello("Laptop")).await;
    let from = pc.paired_with().await.id;
    receiving(&pc, &from, "m1").await;
    let (_dir, path, content) = write_file(1 << 20);
    let part = Part::of(MoveId("m1".into()), "work", &path).unwrap();
    announce(&pc, &part).await;
    pause();
    let mut stream = laptop.say(&pc, LINK_VERSION, json!({"part": part})).await;
    for chunk in content.chunks(100 << 10) {
        feresa_testing::pause(Duration::from_secs(20), "the test's own clock moves on").await;
        stream.send.write_all(chunk).await.unwrap();
    }
    let mut said = Vec::new();
    while said.last() != Some(&json!("received")) {
        let reply: Value = frame::read(&mut stream.recv).await.unwrap();
        said.push(reply["said"].clone());
    }
    assert_eq!(said[..said.len() - 1], vec![json!("working"); 4]);
}
