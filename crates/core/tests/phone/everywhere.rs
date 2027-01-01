//! One phone and all of the owner's devices: two cores that are paired, as the PC and the laptop.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use feresa_core::{PhoneNet, Stop};
use feresa_link::memory::Network;
use feresa_phone::{Phone as App, Surroundings, new_key};
use feresa_phone_protocol::{Event, OtherDevice, PairCode, Reply, Request, RowBody};
use feresa_protocol::*;
use feresa_testing::until;

use super::keys;
use super::lab::{Link, Phone, ScriptedDriver, app, item, read_code, within};
use super::library::NoEars;
use super::pair::{Client, Device, pair};

const NOT_PAIRED: u64 = feresa_phone_protocol::CLOSE_NOT_PAIRED as u64;

async fn two() -> (Device, Device) {
    let links = Network::new();
    let start = |name| {
        let setup = |config: &mut feresa_core::CoreConfig| config.phone_net = PhoneNet::Local;
        Device::start_with(links.clone(), name, Arc::new(setup))
    };
    (start("PC").await, start("Laptop").await)
}

async fn two_paired() -> (Device, Device) {
    let (mut pc, mut laptop) = two().await;
    pair(&mut pc, &mut laptop).await;
    (pc, laptop)
}

async fn status(client: &mut Client) -> PhoneStatus {
    client.call::<PhoneStatusGet>(Empty {}).await.unwrap()
}

/// How things stand with phones once it is as `wanted`.
async fn once(client: &mut Client, wanted: impl Fn(&PhoneStatus) -> bool) -> PhoneStatus {
    let now = status(client).await;
    if wanted(&now) {
        return now;
    }
    client.until_event::<OnPhoneChanged>(wanted).await
}

async fn knows(client: &mut Client, phones: usize) -> PhoneStatus {
    once(client, |status| status.phones.len() == phones).await
}

async fn code(client: &mut Client) -> PairCode {
    let status = client.call::<PhonePairStart>(Empty {}).await.unwrap();
    read_code(&status.code.expect("no code shows"))
}

async fn paired_with(client: &mut Client) -> Phone {
    let code = code(client).await;
    let phone = Phone::new(&code).await;
    assert!(phone.pair(&code).await.is_some(), "the phone was refused");
    phone
}

/// The other devices the phone is told of, once there are that many.
async fn others(link: &mut Link, count: usize) -> Vec<OtherDevice> {
    let Reply::Devices { mut devices } = link.ask(Request::WatchDevices {}).await else {
        panic!("the devices were not told");
    };
    while devices.len() != count {
        if let Event::Devices { devices: now } = link.event().await {
            devices = now;
        }
    }
    devices
}

/// The same phone, on its way to that device.
fn towards(phone: &Phone, device: &OtherDevice) -> Phone {
    let code = PairCode {
        pc: device.id.clone(),
        relay: None,
        addrs: device.addrs.clone(),
        secret: String::new(),
    };
    let mut there = Phone {
        endpoint: phone.endpoint.clone(),
        pc: phone.pc.clone(),
    };
    there.moved_to(&code);
    there
}

async fn remove(client: &mut Client, phone: &Phone) {
    let phone_id = phone.id();
    let params = PhoneRemoveParams { phone_id };
    client.call::<PhoneRemove>(params).await.unwrap();
}

#[tokio::test]
async fn a_phone_paired_with_one_reaches_all_and_removed_by_one_is_gone_from_all() {
    let (mut pc, mut laptop) = two_paired().await;
    let phone = paired_with(&mut pc.client).await;
    let there = knows(&mut laptop.client, 1).await;
    assert_eq!(there.phones[0].id, phone.id());
    assert_eq!(there.phones[0].name, "Test phone");

    let mut link = phone.link().await;
    let told = others(&mut link, 1).await.remove(0);
    assert_eq!(told.name, "Laptop");
    let to_laptop = towards(&phone, &told);
    let mut by_itself = to_laptop.link().await;
    let back = others(&mut by_itself, 1).await.remove(0);
    assert_eq!(back.name, "PC");
    assert_eq!(back.id, phone.pc.id.to_string());

    // The link of a device that takes no phone is closed, so another phone keeps it open.
    let _other = paired_with(&mut pc.client).await;
    knows(&mut laptop.client, 2).await;
    remove(&mut laptop.client, &phone).await;
    knows(&mut pc.client, 1).await;
    assert_eq!(phone.turned_away().await, NOT_PAIRED);
    assert_eq!(to_laptop.turned_away().await, NOT_PAIRED);

    // It may pair again, with either.
    let again = code(&mut laptop.client).await;
    let mut phone = phone;
    phone.moved_to(&again);
    assert!(phone.pair(&again).await.is_some());
    knows(&mut pc.client, 2).await;
    pc.stop(Stop::Quit).await;
    laptop.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_device_that_was_off_hears_of_what_it_missed() {
    let (mut pc, mut laptop) = two_paired().await;
    let phone = paired_with(&mut laptop.client).await;
    knows(&mut pc.client, 1).await;

    laptop.stop(Stop::Quit).await;
    pc.client.until_online(false).await;
    remove(&mut pc.client, &phone).await;
    let second = paired_with(&mut pc.client).await;
    laptop.start_again().await;
    let only_second = |status: &PhoneStatus| {
        let ids: Vec<&str> = status.phones.iter().map(|it| it.id.as_str()).collect();
        ids == [second.id()]
    };
    once(&mut laptop.client, only_second).await;
    // From here on the PC has taken in what the laptop said.
    others(&mut second.link().await, 1).await;
    // What the laptop still knew has not brought the first back.
    assert!(only_second(&status(&mut pc.client).await));
    pc.stop(Stop::Quit).await;
    laptop.stop(Stop::Quit).await;
}

#[tokio::test]
async fn devices_share_a_phone_and_the_push_key_from_when_they_pair_until_they_part() {
    let (mut pc, mut laptop) = two().await;
    let phone = paired_with(&mut pc.client).await;
    let folder = feresa_testing::tempdir().unwrap();
    set_key(&mut pc.client, folder.path()).await;
    pair(&mut pc, &mut laptop).await;
    let has_key = |status: &PhoneStatus| status.push_key.is_some() && status.phones.len() == 1;
    let there = once(&mut laptop.client, has_key).await;
    assert_eq!(there.push_key.unwrap().file_name, keys::NAMED);
    let mut link = phone.link().await;
    others(&mut link, 1).await;

    let device_id = pc.paired_with().await.id;
    let params = DeviceUnpairParams { device_id };
    pc.client.call::<DeviceUnpair>(params).await.unwrap();
    let has_neither = |status: &PhoneStatus| status.push_key.is_none() && status.phones.is_empty();
    once(&mut laptop.client, has_neither).await;
    while !matches!(link.event().await, Event::Devices { devices } if devices.is_empty()) {}
    assert!(has_key(&status(&mut pc.client).await));
    pc.stop(Stop::Quit).await;
    laptop.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_device_that_was_off_when_it_was_unpaired_lets_go_once_it_is_back() {
    let (mut pc, mut laptop) = two_paired().await;
    let folder = feresa_testing::tempdir().unwrap();
    set_key(&mut pc.client, folder.path()).await;
    let _from_the_pc = paired_with(&mut pc.client).await;
    let own = paired_with(&mut laptop.client).await;
    let has_all = |status: &PhoneStatus| status.push_key.is_some() && status.phones.len() == 2;
    once(&mut laptop.client, has_all).await;

    laptop.stop(Stop::Quit).await;
    pc.client.until_online(false).await;
    let device_id = pc.paired_with().await.id;
    let params = DeviceUnpairParams { device_id };
    pc.client.call::<DeviceUnpair>(params).await.unwrap();
    laptop.start_again().await;
    let only_its_own = |status: &PhoneStatus| {
        let ids: Vec<&str> = status.phones.iter().map(|it| it.id.as_str()).collect();
        status.push_key.is_none() && ids == [own.id()]
    };
    once(&mut laptop.client, only_its_own).await;

    pair(&mut pc, &mut laptop).await;
    once(&mut laptop.client, has_all).await;
    knows(&mut pc.client, 2).await;
    pc.stop(Stop::Quit).await;
    laptop.stop(Stop::Quit).await;
}

/// Two that know a phone from a third do not keep it for each other once that one is gone.
#[tokio::test]
async fn a_phone_is_taken_only_from_the_device_that_read_its_code() {
    let links = Network::new();
    let start = |name| {
        let setup = |config: &mut feresa_core::CoreConfig| config.phone_net = PhoneNet::Local;
        Device::start_with(links.clone(), name, Arc::new(setup))
    };
    let (mut pc, mut laptop) = (start("PC").await, start("Laptop").await);
    let mut mac = start("Mac").await;
    pair(&mut pc, &mut laptop).await;
    let phone = paired_with(&mut pc.client).await;
    knows(&mut laptop.client, 1).await;
    pair(&mut laptop, &mut mac).await;
    // A phone of the laptop's own shows that the Mac has heard of what the laptop takes.
    let own = paired_with(&mut laptop.client).await;
    let there = once(&mut mac.client, |status| !status.phones.is_empty()).await;
    assert_eq!(there.phones.len(), 1);
    assert_eq!(there.phones[0].id, own.id());
    assert_ne!(phone.id(), own.id());
    for mut device in [pc, laptop, mac] {
        device.stop(Stop::Quit).await;
    }
}

/// The note on a card of a chat there, as the phone is sent it with the chat and with older rows.
async fn notes(link: &mut Link, thread: &ThreadId) -> [String; 2] {
    let page = link.open(thread).await;
    let request = Request::OlderRows {
        thread_id: thread.0.clone(),
        before: page.first_item + page.rows.len() as u32,
        items: 50,
    };
    let Reply::Chat { page: older } = link.ask(request).await else {
        panic!("the older rows did not come");
    };
    [page, older].map(|page| {
        let note = page.rows.into_iter().find_map(|row| match row.body {
            RowBody::Card { card } => Some(card.note),
            _ => None,
        });
        note.expect("no card shows")
    })
}

/// Waits until the chat that is open has a card with that note.
async fn note_until(link: &mut Link, wanted: &str) {
    loop {
        if let Event::Rows { rows, .. } = link.event().await {
            let mut cards = rows.iter().filter_map(|row| match &row.body {
                RowBody::Card { card } => Some(&card.note),
                _ => None,
            });
            if cards.any(|note| note == wanted) {
                return;
            }
        }
    }
}

#[tokio::test]
async fn a_card_names_its_device_once_the_phone_has_several() {
    let links = Network::new();
    let (starts, mut agents) = tokio::sync::mpsc::unbounded_channel();
    let setup = move |config: &mut feresa_core::CoreConfig| {
        config.phone_net = PhoneNet::Local;
        let driver = ScriptedDriver(starts.clone());
        config.drivers.register(Arc::new(driver));
    };
    let mut laptop = Device::start_with(links.clone(), "Laptop", Arc::new(setup)).await;
    let folder = feresa_testing::tempdir().unwrap();
    let path = folder.path().to_str().unwrap().into();
    let client = &mut laptop.client;
    let project = client.call::<ProjectAdd>(ProjectAddParams { path }).await;
    let session = SessionCreateParams {
        project_id: project.unwrap().id,
        title: Some("Clean up".into()),
        worktree: false,
        from: None,
        more_issues: Vec::new(),
    };
    let session_id = client.call::<SessionCreate>(session).await.unwrap().id;
    let thread = ThreadCreateParams {
        session_id,
        agent: AgentKind::Claude,
    };
    let thread = client.call::<ThreadCreate>(thread).await.unwrap().id;
    let message = ThreadSendParams {
        thread_id: thread.clone(),
        text: "go".into(),
        images: vec![],
        mentions: vec![],
        attachments: vec![],
    };
    client.call::<ThreadSend>(message).await.unwrap();
    let agent = within("no agent was started", agents.recv()).await.unwrap();
    let card = ItemBody::DeleteAsk {
        folders: vec!["old".into()],
        status: StepStatus::Done,
    };
    agent.put(item("folders", card)).await;

    let phone = paired_with(&mut laptop.client).await;
    let mut link = phone.link().await;
    while link.open(&thread).await.rows.len() < 2 {
        link.event().await;
    }
    let only = "Only your PC deletes them";
    assert_eq!(notes(&mut link, &thread).await, [only, only]);

    let setup = |config: &mut feresa_core::CoreConfig| config.phone_net = PhoneNet::Local;
    let mut pc = Device::start_with(links, "PC", Arc::new(setup)).await;
    pair(&mut pc, &mut laptop).await;
    let named = "Only Laptop deletes them";
    // The chat was open all along.
    note_until(&mut link, named).await;
    others(&mut link, 1).await;
    assert_eq!(notes(&mut link, &thread).await, [named, named]);

    laptop.client.rename(None, "Travel").await.unwrap();
    note_until(&mut link, "Only Travel deletes them").await;
    let device_id = laptop.paired_with().await.id;
    let params = DeviceUnpairParams { device_id };
    laptop.client.call::<DeviceUnpair>(params).await.unwrap();
    note_until(&mut link, only).await;
    pc.stop(Stop::Quit).await;
    laptop.stop(Stop::Quit).await;
}

async fn set_key(client: &mut Client, folder: &Path) {
    let file = folder.join(keys::NAMED);
    std::fs::write(&file, keys::new_key()).unwrap();
    let params = PhoneSetPushKeyParams {
        path: file.to_str().unwrap().into(),
        key_id: None,
    };
    client.call::<PhoneSetPushKey>(params).await.unwrap();
}

#[tokio::test]
async fn the_app_finds_the_laptop_by_itself_and_unpairs_from_both() {
    let (mut pc, mut laptop) = two_paired().await;
    let dir = feresa_testing::tempdir().unwrap();
    let surroundings = Surroundings {
        local: true,
        far: tokio::sync::watch::channel(false).1,
        goodbye: Duration::from_secs(60),
        clock: Arc::new(SystemTime::now),
    };
    let folder = dir.path().to_str().unwrap().to_owned();
    let ears = Arc::new(NoEars);
    let phone = App::within(surroundings, folder, new_key(), new_key(), app(), ears).unwrap();
    let code = code(&mut pc.client).await.to_text();
    within("pairing", phone.pair(code, "Test phone".into()))
        .await
        .unwrap();
    phone.connect().await;
    until("both are connected", || {
        let devices = phone.devices();
        let names: Vec<&str> = devices.iter().map(|it| it.name.as_str()).collect();
        names == ["PC", "Laptop"] && devices.iter().all(|it| it.current)
    })
    .await;
    assert!(within("unpairing", phone.unpair()).await);
    knows(&mut pc.client, 0).await;
    knows(&mut laptop.client, 0).await;
    pc.stop(Stop::Quit).await;
    laptop.stop(Stop::Quit).await;
}

/// The app keeps its link key when it is unpaired, and makes a new one for pushes. It paired with
/// the laptop first, which is off when that ends.
async fn pairs_again_and_is_listed_once(pc_hears: bool) {
    let (mut pc, mut laptop) = two_paired().await;
    let dir = feresa_testing::tempdir().unwrap();
    let link_key = new_key();
    let app_starts = || {
        let surroundings = Surroundings {
            local: true,
            far: tokio::sync::watch::channel(false).1,
            goodbye: Duration::from_millis(100),
            clock: Arc::new(SystemTime::now),
        };
        let folder = dir.path().to_str().unwrap().to_owned();
        let key = link_key.clone();
        App::within(
            surroundings,
            folder,
            key,
            new_key(),
            app(),
            Arc::new(NoEars),
        )
        .unwrap()
    };
    let phone = app_starts();
    let first = code(&mut laptop.client).await.to_text();
    within("pairing", phone.pair(first, "iPhone".into()))
        .await
        .unwrap();
    let before = knows(&mut pc.client, 1).await.phones.remove(0);

    laptop.stop(Stop::Quit).await;
    if pc_hears {
        let phone_id = before.id.clone();
        let params = PhoneRemoveParams { phone_id };
        pc.client.call::<PhoneRemove>(params).await.unwrap();
        within("unpairing", phone.unpair()).await;
    } else {
        pc.stop(Stop::Quit).await;
        assert!(!within("unpairing", phone.unpair()).await);
        pc.start_again().await;
    }
    drop(phone);
    let phone = app_starts();
    let second = code(&mut pc.client).await.to_text();
    within("pairing again", phone.pair(second, "iPhone".into()))
        .await
        .unwrap();
    let paired_again = |status: &PhoneStatus| {
        let newest = status.phones.iter().map(|it| it.paired_ms).max();
        newest.is_some_and(|newest| newest > before.paired_ms)
    };
    assert_eq!(once(&mut pc.client, paired_again).await.phones.len(), 1);

    laptop.start_again().await;
    let there = once(&mut laptop.client, paired_again).await;
    assert_eq!(there.phones.len(), 1);
    phone.connect().await;
    // From here on the PC has taken in what the laptop said.
    until("the iPhone reaches both", || phone.devices().len() == 2).await;
    assert_eq!(status(&mut pc.client).await.phones.len(), 1);

    // The code it read on the laptop counts no more.
    pc.client.until_online(true).await;
    let device_id = pc.paired_with().await.id;
    let params = DeviceUnpairParams { device_id };
    pc.client.call::<DeviceUnpair>(params).await.unwrap();
    knows(&mut laptop.client, 0).await;
    assert_eq!(status(&mut pc.client).await.phones.len(), 1);
    pc.stop(Stop::Quit).await;
    laptop.stop(Stop::Quit).await;
}

#[tokio::test]
async fn an_iphone_unpaired_with_every_device_off_is_listed_once_when_it_pairs_again() {
    pairs_again_and_is_listed_once(false).await;
}

#[tokio::test]
async fn an_iphone_unpaired_with_one_device_off_is_listed_once_when_it_pairs_again() {
    pairs_again_and_is_listed_once(true).await;
}
