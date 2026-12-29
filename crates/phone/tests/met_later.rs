//! A device the phone meets later is told all that the app has told the others.

mod common;

use common::{Pc, TestPhone, session, soon, until};
use feresa_phone::{TransferState, new_key};
use feresa_phone_protocol::{Event, FileInfo, Group, LogLevel, OfferedFiles};
use tempfile::tempdir;

#[tokio::test]
async fn it_has_the_log_the_folder_and_the_wish_to_go_on() {
    let (dir, received) = (tempdir().unwrap(), tempdir().unwrap());
    let (pc, laptop) = (Pc::new().await, Pc::new().await);
    laptop.said().name = "Laptop".into();
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    phone.keep_log(true, "1 (7)".into());
    phone.receive_into(received.path().to_str().unwrap().into());
    phone.keep_moving(true);

    let id = pc.said().paired[0];
    laptop.said().paired.push(id);
    pc.tell(Event::Devices {
        devices: vec![laptop.as_other()],
    });
    until("the laptop told its Home", || {
        phone.devices().get(1).is_some_and(|device| device.current)
    })
    .await;

    phone.log(LogLevel::Info, "test".into(), "after it came".into(), None);
    until("the laptop has the line", || {
        let said = laptop.said();
        let line = said.log.iter().find(|line| line.text == "after it came");
        line.is_some_and(|line| line.version == "1 (7)")
    })
    .await;

    // Files are only asked for where there is a folder for them, and this laptop has none to give.
    laptop.tell(Event::Offered {
        files: Some(OfferedFiles {
            batch_id: "0193a7f0-aaaa-7bbb-8ccc-0123456789ab".into(),
            files: vec![FileInfo {
                name: "notes.txt".into(),
                bytes: 3,
                modified_ms: None,
            }],
        }),
    });
    until("the phone asked for the file", || {
        let transfers = phone.transfers();
        matches!(&transfers[..], [one] if matches!(one.state, TransferState::Failed { .. }))
    })
    .await;

    phone.rest();
    laptop.tell(Event::Home {
        changed: vec![session("new", Group::Unread, Vec::new())],
        removed: Vec::new(),
    });
    until("the laptop is still heard", || {
        let sessions = phone.home().sessions;
        sessions.iter().any(|one| one.session_id == "new")
    })
    .await;
}

#[tokio::test]
async fn it_gets_no_log_when_that_is_off() {
    let dir = tempdir().unwrap();
    let (pc, laptop) = (Pc::new().await, Pc::new().await);
    laptop.said().name = "Laptop".into();
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    phone.keep_log(false, "1".into());
    let id = pc.said().paired[0];
    laptop.said().paired.push(id);
    pc.tell(Event::Devices {
        devices: vec![laptop.as_other()],
    });
    until("the laptop told its Home", || {
        phone.devices().get(1).is_some_and(|device| device.current)
    })
    .await;
    phone.log(LogLevel::Info, "test".into(), "not for anyone".into(), None);
    soon(phone.finish_log()).await;
    phone.keep_log(true, "2".into());
    phone.log(LogLevel::Info, "test".into(), "on again".into(), None);
    until("the laptop has the line", || {
        let said = laptop.said();
        said.log.iter().any(|line| line.text == "on again")
    })
    .await;
    let said = laptop.said();
    let from_before = said.log.iter().filter(|line| line.version == "1");
    assert_eq!(from_before.count(), 0);
}
