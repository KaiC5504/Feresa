//! What someone who only knows where the PC is can take from it, and from the phones it knows.

use std::collections::HashSet;
use std::net::Ipv4Addr;
use std::time::Duration;

use feresa_phone_protocol::{Failure, MAX_FRAME, PAIR_ALPN, PHONE_ALPN, Reply};
use feresa_protocol::*;
use iroh::EndpointAddr;
use tokio::net::UdpSocket;

use super::lab::{Lab, Phone, text, within};

const MANY: usize = 40;
const LONG_PAGE: usize = 1_500_000;
const PROMPT: Duration = Duration::from_secs(3);

/// Sends the PC the first packet of `MANY` connections and answers none of what comes back.
async fn knock_and_run(phone: &Phone) -> UdpSocket {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let here = EndpointAddr::new(phone.pc.id).with_ip_addr(socket.local_addr().unwrap());
    let pc = *phone.pc.ip_addrs().next().unwrap();
    let endpoint = phone.endpoint.clone();
    let connecting = tokio::spawn(async move {
        // All at once would be more than the socket holds until it is read.
        let all = (0..MANY).map(async |n| {
            feresa_testing::pause(
                Duration::from_millis(5) * n as u32,
                "spread out, as the socket holds only so many at once",
            )
            .await;
            endpoint.connect(here.clone(), PHONE_ALPN).await
        });
        futures_util::future::join_all(all).await;
    });
    let mut knocked = HashSet::new();
    let mut packet = vec![0; 2048];
    within("no first packets came", async {
        while knocked.len() < MANY {
            let (length, from) = socket.recv_from(&mut packet).await.unwrap();
            // A long header of the first kind, then the version and the connection's own id.
            let is_first = packet[0] & 0xf0 == 0xc0;
            if from != pc && is_first && knocked.insert(packet[6..14].to_vec()) {
                socket.send_to(&packet[..length], pc).await.unwrap();
            }
        }
    })
    .await;
    connecting.abort();
    socket
}

#[tokio::test]
async fn knocking_and_running_keeps_no_phone_out() {
    let mut lab = Lab::new().await;
    let (phone, _link) = lab.phone().await;
    let mut stranger = Phone::new(&lab.code().await).await;
    lab.window.call::<PhonePairStop>(Empty {}).await.unwrap();
    stranger.pc = phone.pc.clone();
    let _socket = knock_and_run(&stranger).await;
    let link = tokio::time::timeout(PROMPT, phone.link()).await;
    link.expect("the phone was kept out").watch_home().await;
    lab.stop().await;
}

#[tokio::test]
async fn idle_pairing_keeps_no_phone_out() {
    let mut lab = Lab::new().await;
    let (phone, _link) = lab.phone().await;
    let stranger = Phone::new(&lab.code().await).await;
    let mut idle = Vec::new();
    for _ in 0..MANY {
        let connecting = stranger.endpoint.connect(stranger.pc.clone(), PAIR_ALPN);
        idle.extend(within("no answer", connecting).await);
    }
    let link = tokio::time::timeout(PROMPT, phone.link()).await;
    link.expect("the phone was kept out").watch_home().await;
    lab.stop().await;
}

#[tokio::test]
async fn a_stranger_gets_one_stream_to_fill() {
    let mut lab = Lab::new().await;
    let code = lab.code().await;
    let stranger = Phone::new(&code).await;
    let connecting = stranger.endpoint.connect(stranger.pc.clone(), PAIR_ALPN);
    let conn = within("no answer", connecting).await.unwrap();
    let _first = conn.open_bi().await.unwrap();
    let wait = Duration::from_millis(200);
    let second = tokio::time::timeout(wait, conn.open_bi()).await;
    assert!(second.is_err(), "a second stream opened");
    let one_way = tokio::time::timeout(wait, conn.open_uni()).await;
    assert!(one_way.is_err(), "a stream opened one way");
    assert_eq!(conn.max_datagram_size(), None);
    lab.stop().await;
}

#[tokio::test]
async fn the_longest_frames_pass_both_ways() {
    let mut lab = Lab::new().await;
    let (thread, agent) = lab.chat("long").await;
    let (_phone, mut link) = lab.phone().await;
    let long = "x".repeat(MAX_FRAME - 4096);
    let ask = serde_json::json!({ "method": "keep", "params": { "text": long } });
    let id = link.fire_raw(ask).await;
    let reply = link.reply(id).await;
    let code = Failure::Unsupported;
    assert!(matches!(reply, Reply::Failed { code: why, .. } if why == code));

    let long = "\u{754c}".repeat(60_000);
    for id in 0..10 {
        agent.put(text(&id.to_string(), &long, false)).await;
    }
    within("the page never came", async {
        while serde_json::to_vec(&link.open(&thread.id).await)
            .unwrap()
            .len()
            < LONG_PAGE
        {}
    })
    .await;
    lab.stop().await;
}

#[tokio::test]
async fn a_refused_phone_leaves_the_pairing_one_alone() {
    for _ in 0..4 {
        let mut lab = Lab::new().await;
        let code = lab.code().await;
        let (one, other) = (Phone::new(&code).await, Phone::new(&code).await);
        let (first, second) = tokio::join!(one.pair(&code), other.pair(&code));
        let told = (first.is_some(), second.is_some());
        assert!(told.0 != told.1, "told {told:?}");
        let paired = if told.0 { one } else { other };
        paired.link().await.watch_home().await;
        lab.stop().await;
    }
}
