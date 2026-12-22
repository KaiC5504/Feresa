use std::io::ErrorKind;
use std::time::Duration;

use feresa_link::pairing::{Agreed, Side, confirm, exchange};
use feresa_link::{PeerId, Stream, frame};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncWriteExt, DuplexStream, copy, split};
use tokio::time::timeout;

const PC: PeerId = PeerId([1; 32]);
const LAPTOP: PeerId = PeerId([2; 32]);
const RELAY: PeerId = PeerId([3; 32]);

fn stream(pipe: DuplexStream) -> Stream {
    let (recv, send) = split(pipe);
    Stream {
        send: Box::new(send),
        recv: Box::new(recv),
    }
}

fn streams() -> (Stream, Stream) {
    let (near, far) = tokio::io::duplex(1024);
    (stream(near), stream(far))
}

async fn agree(pc: &mut Stream, laptop: &mut Stream) -> (Agreed, Agreed) {
    tokio::try_join!(
        exchange(pc, Side::Asks, PC, LAPTOP, "PC"),
        exchange(laptop, Side::Answers, LAPTOP, PC, "Laptop"),
    )
    .unwrap()
}

/// Plays the asker by hand, revealing `reveal` instead of what it committed to if there is one.
/// The digits a right answerer must show.
async fn ask_by_hand(to: &mut Stream, nonce: [u8; 32], reveal: Option<[u8; 32]>) -> String {
    let mut commit = Sha256::new();
    commit.update(b"feresa pair v1");
    commit.update(nonce);
    let commit: [u8; 32] = commit.finalize().into();
    frame::write(&mut to.send, &(commit, "PC")).await.unwrap();
    let (theirs, name): ([u8; 32], String) = frame::read(&mut to.recv).await.unwrap();
    assert_eq!(name, "Laptop");
    frame::write(&mut to.send, &reveal.unwrap_or(nonce))
        .await
        .unwrap();

    let mut digits = Sha256::new();
    digits.update(b"feresa digits v1");
    digits.update(PC.0);
    digits.update(LAPTOP.0);
    digits.update(nonce);
    digits.update(theirs);
    let digits = digits.finalize();
    let number = u32::from_be_bytes(digits[..4].try_into().unwrap()) % 1_000_000;
    format!("{number:06}")
}

#[tokio::test]
async fn both_sides_see_the_same_digits() {
    let (mut near, mut far) = streams();
    let (pc, laptop) = agree(&mut near, &mut far).await;
    assert_eq!(pc.digits, laptop.digits);
    assert_eq!(pc.name, "Laptop");
    assert_eq!(laptop.name, "PC");

    let both = tokio::join!(confirm(&mut near, true), confirm(&mut far, true));
    assert!(both.0.unwrap() && both.1.unwrap());
}

#[tokio::test]
async fn a_changed_reveal_is_refused() {
    let (mut near, mut far) = streams();
    let (_, answered) = tokio::join!(
        ask_by_hand(&mut near, [7; 32], Some([8; 32])),
        exchange(&mut far, Side::Answers, LAPTOP, PC, "Laptop"),
    );
    assert_eq!(answered.unwrap_err().kind(), ErrorKind::InvalidData);
}

#[tokio::test]
async fn a_key_swapped_in_the_middle_gives_different_digits() {
    let (mut pc, to_pc) = streams();
    let (mut laptop, to_laptop) = streams();
    let (mut to_pc, mut to_laptop) = (to_pc, to_laptop);
    tokio::spawn(async move { copy(&mut to_pc.recv, &mut to_laptop.send).await });
    tokio::spawn(async move { copy(&mut to_laptop.recv, &mut to_pc.send).await });

    let (asked, answered) = tokio::try_join!(
        exchange(&mut pc, Side::Asks, PC, RELAY, "PC"),
        exchange(&mut laptop, Side::Answers, LAPTOP, RELAY, "Laptop"),
    )
    .unwrap();
    assert_ne!(asked.digits, answered.digits);
}

#[tokio::test]
async fn one_no_pairs_nothing() {
    for (pc_says, laptop_says) in [(true, false), (false, true), (false, false)] {
        let (mut near, mut far) = streams();
        agree(&mut near, &mut far).await;
        let both = tokio::join!(confirm(&mut near, pc_says), confirm(&mut far, laptop_says));
        assert!(!both.0.unwrap() && !both.1.unwrap());
    }
}

#[tokio::test]
async fn a_no_from_a_device_that_then_leaves_is_still_a_no() {
    let (mut near, mut far) = streams();
    agree(&mut near, &mut far).await;
    assert!(!confirm(&mut far, false).await.unwrap());
    drop(far);
    assert!(!confirm(&mut near, true).await.unwrap());
}

#[tokio::test]
async fn a_device_that_leaves_without_an_answer_pairs_nothing() {
    let (mut near, mut far) = streams();
    agree(&mut near, &mut far).await;
    drop(far);
    assert!(confirm(&mut near, true).await.is_err());
}

#[tokio::test]
async fn digits_keep_leading_zeros() {
    for round in 0u32.. {
        let mut nonce = [0; 32];
        nonce[..4].copy_from_slice(&round.to_be_bytes());
        let (mut near, mut far) = streams();
        let (expected, answered) = tokio::join!(
            ask_by_hand(&mut near, nonce, None),
            exchange(&mut far, Side::Answers, LAPTOP, PC, "Laptop"),
        );
        let digits = answered.unwrap().digits;
        assert_eq!(digits, expected);
        assert_eq!(digits.len(), 6);
        if digits.starts_with("00") {
            break;
        }
    }
}

#[tokio::test]
async fn a_message_over_a_few_kilobytes_is_refused_before_it_is_read() {
    let (mut near, mut far) = streams();
    near.send.write_u32_le(5000).await.unwrap();
    let answering = exchange(&mut far, Side::Answers, LAPTOP, PC, "Laptop");
    let answered = timeout(Duration::from_secs(5), answering).await;
    let refused = answered.expect("it waited for the message").unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::InvalidData);
}

#[tokio::test]
async fn a_long_name_is_cut_on_both_sides() {
    let long = "\u{1F5A5}".repeat(2000);
    let cut = "\u{1F5A5}".repeat(100);
    let (mut near, mut far) = streams();
    let (asked, answered) = tokio::try_join!(
        exchange(&mut near, Side::Asks, PC, LAPTOP, &long),
        exchange(&mut far, Side::Answers, LAPTOP, PC, &long),
    )
    .unwrap();
    assert_eq!((asked.name, answered.name), (cut.clone(), cut.clone()));

    // A device that does not cut its own.
    let (mut near, mut far) = streams();
    let asking = exchange(&mut near, Side::Asks, PC, LAPTOP, "PC");
    let answering = async {
        let _: ([u8; 32], String) = frame::read(&mut far.recv).await.unwrap();
        let answer = ([0u8; 32], "a".repeat(1000));
        frame::write(&mut far.send, &answer).await.unwrap();
    };
    let (asked, ()) = tokio::join!(asking, answering);
    assert_eq!(asked.unwrap().name, "a".repeat(100));
}
