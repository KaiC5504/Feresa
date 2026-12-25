//! A window that shows the screen of another device, over the link between their cores.

#[path = "common/pair.rs"]
mod pair;
#[path = "common/played.rs"]
mod played;

use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feresa_core::ScreenPart;
use feresa_link::memory::Network;
use feresa_link::{PeerId, Stream};
use feresa_protocol::*;
use feresa_screen::seal::{self, Id, Met, Said};
use futures_util::future::BoxFuture;
use ring::signature::{Ed25519KeyPair, KeyPair};
use tokio::io::{duplex, split};
use tokio::sync::{oneshot, watch};
use tokio_tungstenite::tungstenite::Message;

use pair::{Device, pair};
use played::{Played, hello};

/// A screen that repeats each text it is sent and answers it with a picture of one byte.
#[derive(Default)]
struct PlayedScreen {
    /// Whom it lets in; `None` while it is not set up.
    trusted: Mutex<Option<Vec<Id>>>,
    refuses: Option<String>,
    /// Keeps it from saying that it is not set up until this comes.
    held: Mutex<Option<oneshot::Receiver<()>>>,
    asked_for: Mutex<Vec<String>>,
    opened: Mutex<u32>,
    forgotten: watch::Sender<Option<PeerId>>,
}

impl ScreenPart for PlayedScreen {
    fn open(&self) -> BoxFuture<'_, io::Result<Option<Stream>>> {
        *self.opened.lock().unwrap() += 1;
        let Some(trusted) = self.trusted.lock().unwrap().clone() else {
            let held = self.held.lock().unwrap().take();
            return Box::pin(async {
                if let Some(held) = held {
                    held.await.unwrap();
                }
                Ok(None)
            });
        };
        let (here, there) = duplex(1 << 16);
        tokio::spawn(async move {
            let (mut from, mut to) = split(there);
            let answer = seal::answer(&mut from, &mut to, &trusted).await;
            let Ok(Met::In(both)) = answer else {
                return;
            };
            let (mut sealer, mut opener) = *both;
            while let Ok(said) = opener.read(&mut from).await {
                sealer.write(&mut to, &said).await.unwrap();
                let picture = Said::Bytes(vec![SCREEN_PICTURE]);
                sealer.write(&mut to, &picture).await.unwrap();
            }
        });
        let (recv, send) = split(here);
        let way = Stream {
            send: Box::new(send),
            recv: Box::new(recv),
        };
        Box::pin(async { Ok(Some(way)) })
    }

    fn set_up(&self, ids: Vec<String>) -> BoxFuture<'_, Result<(), String>> {
        *self.asked_for.lock().unwrap() = ids;
        let done = self.refuses.clone().map_or(Ok(()), Err);
        Box::pin(async { done })
    }

    fn forget(&self, id: PeerId) -> BoxFuture<'_, io::Result<()>> {
        self.forgotten.send_replace(Some(id));
        Box::pin(async { Ok(()) })
    }
}

async fn two_with(screen: Arc<PlayedScreen>) -> (Device, Device) {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let setup = move |config: &mut feresa_core::CoreConfig| config.screen = Some(screen.clone());
    let mut laptop = Device::start_with(network, "Laptop", Arc::new(setup)).await;
    pair(&mut pc, &mut laptop).await;
    (pc, laptop)
}

/// What the device proves to be itself with.
fn key_of(device: &Device) -> Id {
    let seed = std::fs::read(device.data_dir().join("device.key")).unwrap();
    let key = Ed25519KeyPair::from_seed_unchecked(&seed).unwrap();
    key.public_key().as_ref().try_into().unwrap()
}

#[tokio::test]
async fn a_window_sees_and_uses_the_screen_of_another_device() {
    let screen = Arc::new(PlayedScreen::default());
    let (mut pc, mut laptop) = two_with(screen.clone()).await;
    *screen.trusted.lock().unwrap() = Some(vec![key_of(&pc)]);
    let id = pc.paired_with().await.id;
    let mut window = pc.screen_of(&id, "").await;
    window.say(r#"{"ask":"key_frame"}"#).await;
    let said = window.hear().await;
    assert_eq!(said, Message::text(r#"{"ask":"key_frame"}"#));
    assert_eq!(window.hear().await, Message::binary(vec![SCREEN_PICTURE]));

    // A new core at either device would cut it off.
    for device in [&mut pc, &mut laptop] {
        let work = device.client.call::<CoreAtWork>(Empty {}).await;
        assert_eq!(work.unwrap().screens, 1);
    }
}

#[tokio::test]
async fn why_the_screen_ended_is_told() {
    let screen = Arc::new(PlayedScreen::default());
    let (mut pc, laptop) = two_with(screen.clone()).await;
    *screen.trusted.lock().unwrap() = Some(vec![key_of(&pc)]);
    let id = pc.paired_with().await.id;
    let mut window = pc.screen_of(&id, "").await;
    window.say(r#"{"told":"ended","why":"No picture."}"#).await;
    window.hear().await;
    window.hear().await;
    let mut laptop = laptop;
    laptop.stop(feresa_core::Stop::Quit).await;
    assert_eq!(
        window.until_closed().await,
        (SCREEN_AWAY, "No picture.".into())
    );
}

#[tokio::test]
async fn a_device_without_the_part_gets_it_for_the_devices_it_is_paired_with() {
    let screen = Arc::new(PlayedScreen::default());
    let (mut pc, mut laptop) = two_with(screen.clone()).await;
    let id = pc.paired_with().await.id;
    let (code, why) = pc.screen_of(&id, "").await.until_closed().await;
    assert_eq!(
        (code, why.contains("Laptop")),
        (SCREEN_NOT_SET_UP, true),
        "{why}"
    );
    let (code, _) = pc.screen_of(&id, "/setup").await.until_closed().await;
    assert_eq!(code, SCREEN_SET_UP);
    let asked_for = screen.asked_for.lock().unwrap().clone();
    assert_eq!(asked_for, [laptop.paired_with().await.id.0]);
}

/// The tab begins to talk as soon as it is connected, which nobody reads when it gets no further.
#[tokio::test]
async fn a_window_that_already_talks_hears_why_it_ends() {
    let (answer, held) = oneshot::channel();
    let screen = Arc::new(PlayedScreen {
        held: Mutex::new(Some(held)),
        ..PlayedScreen::default()
    });
    let (mut pc, _laptop) = two_with(screen).await;
    let id = pc.paired_with().await.id;
    let mut window = pc.screen_of(&id, "").await;
    window.say(r#"{"ask":"key_frame"}"#).await;
    answer.send(()).unwrap();
    feresa_testing::pause(
        Duration::from_millis(300),
        "a slow core only answers later, and the reason is still there to read",
    )
    .await;
    assert_eq!(window.until_closed().await.0, SCREEN_NOT_SET_UP);
}

#[tokio::test]
async fn a_no_at_the_device_is_told() {
    let screen = Arc::new(PlayedScreen {
        refuses: Some("It was not allowed there.".into()),
        ..PlayedScreen::default()
    });
    let (mut pc, _laptop) = two_with(screen).await;
    let id = pc.paired_with().await.id;
    let told = pc.screen_of(&id, "/setup").await.until_closed().await;
    assert_eq!(told, (SCREEN_AWAY, "It was not allowed there.".into()));
}

#[tokio::test]
async fn a_part_that_does_not_know_this_device_is_put_in_anew() {
    let screen = Arc::new(PlayedScreen::default());
    let (mut pc, _laptop) = two_with(screen.clone()).await;
    *screen.trusted.lock().unwrap() = Some(vec![[1; 32]]);
    let id = pc.paired_with().await.id;
    let (code, _) = pc.screen_of(&id, "").await.until_closed().await;
    assert_eq!(code, SCREEN_NOT_SET_UP);
}

#[tokio::test]
async fn an_unpaired_device_does_not_reach_the_screen() {
    let screen = Arc::new(PlayedScreen::default());
    let (mut pc, mut laptop) = two_with(screen.clone()).await;
    *screen.trusted.lock().unwrap() = Some(vec![key_of(&pc)]);
    let id = pc.paired_with().await.id;
    let mut window = pc.screen_of(&id, "").await;
    window.say("{}").await;
    window.hear().await;
    assert_eq!(*screen.opened.lock().unwrap(), 1);

    let device_id = laptop.paired_with().await.id;
    let was: PeerId = device_id.0.parse().unwrap();
    let unpair = DeviceUnpairParams { device_id };
    laptop.client.call::<DeviceUnpair>(unpair).await.unwrap();
    assert_eq!(window.until_closed().await.0, SCREEN_AWAY);
    assert_eq!(
        pc.screen_of(&id, "").await.until_closed().await.0,
        SCREEN_AWAY
    );
    assert_eq!(
        pc.screen_of(&id, "/setup").await.until_closed().await.0,
        SCREEN_AWAY
    );
    assert_eq!(*screen.opened.lock().unwrap(), 1);
    assert!(screen.asked_for.lock().unwrap().is_empty());
    let mut forgotten = screen.forgotten.subscribe();
    forgotten.wait_for(|id| *id == Some(was)).await.unwrap();
}

#[tokio::test]
async fn an_older_feresa_has_to_be_updated_first() {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let mut laptop = Played::paired(&network, &mut pc, hello("Laptop")).await;
    let id = pc.paired_with().await.id;
    let mut window = pc.screen_of(&id, "").await;
    let (asked, stream) = laptop.asked().await;
    assert_eq!(asked["said"]["screen"]["set_up"], false, "{asked}");
    drop(stream);
    let told = window.until_closed().await;
    assert_eq!(
        told,
        (SCREEN_UPDATE, "Update Feresa on Laptop first.".into())
    );
}
