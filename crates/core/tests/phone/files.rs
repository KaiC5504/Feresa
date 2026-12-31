//! Files between this PC and a phone, with the app's own library and with bare requests.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_phone::{NewFile, Phone, PhoneError, Surroundings, Transfer, TransferState, new_key};
use feresa_phone_protocol::{Event, FILE_PART, Failure, FileInfo, Reply, Request};
use feresa_protocol::*;
use feresa_testing::until;

use super::lab::{Lab, Link, app, within};
use super::library::NoEars;

const BATCH: &str = "0193a7f0-aaaa-7bbb-8ccc-0123456789ab";

/// The app's library with its folders.
pub struct App {
    phone: Option<Arc<Phone>>,
    key: Vec<u8>,
    pub dir: feresa_testing::TempDir,
}

impl App {
    fn new() -> App {
        let mut app = App {
            phone: None,
            key: new_key(),
            dir: feresa_testing::tempdir().unwrap(),
        };
        app.start();
        app
    }

    pub async fn paired(lab: &mut Lab) -> App {
        let app = App::new();
        let code = lab.code().await.to_text();
        let pairing = app.phone().pair(code, "Test phone".into());
        within("pairing", pairing).await.unwrap();
        app
    }

    fn start(&mut self) {
        let surroundings = Surroundings {
            local: true,
            far: tokio::sync::watch::channel(false).1,
            goodbye: Duration::from_secs(60),
            clock: Arc::new(SystemTime::now),
        };
        let dir = self.dir.path().join("own").to_str().unwrap().to_owned();
        let ears = Arc::new(NoEars);
        let phone = Phone::within(surroundings, dir, self.key.clone(), new_key(), app(), ears);
        let phone = phone.unwrap();
        phone.receive_into(self.received().to_str().unwrap().into());
        self.phone = Some(phone);
    }

    /// As when iOS ends the app and the owner opens it again.
    fn restart(&mut self) {
        self.phone = None;
        self.start();
    }

    pub fn phone(&self) -> &Phone {
        self.phone.as_ref().unwrap()
    }

    fn received(&self) -> std::path::PathBuf {
        self.dir.path().join("received")
    }

    pub fn new_file(&self, name: &str, bytes: &[u8]) -> NewFile {
        // A phone's names may hold what Windows can't.
        let path = self
            .dir
            .path()
            .join(format!("picked {}", name.replace(':', "")));
        fs::write(&path, bytes).unwrap();
        NewFile {
            path: path.to_str().unwrap().into(),
            name: name.into(),
            modified_ms: Some(1_700_000_000_000),
        }
    }

    fn only(&self) -> Option<Transfer> {
        let mut transfers = self.phone().transfers();
        assert!(transfers.len() < 2, "{transfers:?}");
        transfers.pop()
    }

    async fn over(&self) -> Transfer {
        let is_over =
            |it: &Transfer| !matches!(it.state, TransferState::Waiting | TransferState::Moving);
        until("the transfer is over", || {
            self.only().as_ref().is_some_and(is_over)
        })
        .await;
        self.only().unwrap()
    }
}

/// More than a few parts, and different everywhere.
pub fn big() -> Vec<u8> {
    (0..FILE_PART as u32 * 7 / 4 + 99)
        .flat_map(u32::to_le_bytes)
        .collect()
}

fn text_of(folder: &Path) -> String {
    folder.to_str().unwrap().to_owned()
}

pub fn names(folder: &Path) -> Vec<String> {
    let Ok(files) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut names: Vec<String> = files
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn left_over(lab: &Lab) -> usize {
    let phones = lab.dir.path().join("files-from-phones");
    let batches = names(&phones).into_iter();
    batches.map(|phone| names(&phones.join(phone)).len()).sum()
}

impl Lab {
    async fn send_to(&mut self, phone_id: &str, files: &[&Path]) -> Result<PhoneStatus, RpcError> {
        let params = PhoneSendFilesParams {
            phone_id: phone_id.into(),
            files: files.iter().map(|file| text_of(file)).collect(),
        };
        self.window.call::<PhoneSendFiles>(params).await
    }

    async fn files_state(&mut self) -> Option<FilesSentState> {
        let status = self.status().await;
        status.phones[0].files.clone().map(|files| files.state)
    }

    async fn phone_id(&mut self) -> String {
        self.status().await.phones[0].id.clone()
    }

    async fn told(&mut self, wanted: impl Fn(&FilesSentState) -> bool) -> FilesSent {
        let is_it = |status: &PhoneStatus| {
            let files = status.phones.first().and_then(|phone| phone.files.as_ref());
            files.is_some_and(|files| wanted(&files.state))
        };
        let mut status = self.window.event::<OnPhoneChanged>(is_it).await;
        status.phones.remove(0).files.unwrap()
    }
}

#[tokio::test]
async fn files_go_from_the_phone_into_a_folder_and_replace_nothing() {
    let mut lab = Lab::new().await;
    let app = App::paired(&mut lab).await;
    let folder = lab.folders.path().join("from phone");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("IMG_1.HEIC"), "the PC's own").unwrap();
    let files = vec![
        app.new_file("IMG_1.HEIC", &big()),
        app.new_file("empty.txt", b""),
        app.new_file("12:30.txt", b"noon"),
    ];
    // Written with the PC out of reach, it goes once there is a connection.
    let sending = app
        .phone()
        .send_files(None, files, Some(text_of(&folder)), None);
    within("taking them in", sending).await.unwrap();
    assert_eq!(app.only().unwrap().state, TransferState::Waiting);
    assert!(
        names(app.dir.path())
            .iter()
            .all(|name| !name.starts_with("picked"))
    );
    app.phone().connect().await;

    let sent = app.over().await;
    assert_eq!(sent.state, TransferState::Done, "{sent:?}");
    assert_eq!((sent.count, sent.moved), (3, sent.bytes));
    assert_eq!(sent.names, ["IMG_1.HEIC", "empty.txt", "12-30.txt"]);
    assert!(sent.notes[0].contains("IMG_1 (2).HEIC"), "{:?}", sent.notes);
    assert_eq!(
        names(&folder),
        ["12-30.txt", "IMG_1 (2).HEIC", "IMG_1.HEIC", "empty.txt"]
    );
    assert_eq!(
        fs::read(folder.join("IMG_1.HEIC")).unwrap(),
        b"the PC's own"
    );
    assert_eq!(fs::read(folder.join("IMG_1 (2).HEIC")).unwrap(), big());
    let modified = folder
        .join("12-30.txt")
        .metadata()
        .unwrap()
        .modified()
        .unwrap();
    let since = modified.duration_since(SystemTime::UNIX_EPOCH).unwrap();
    assert_eq!(since.as_millis(), 1_700_000_000_000);
    until("nothing is left on the PC", || left_over(&lab) == 0).await;
    let moving = app.dir.path().join("own").join("moving");
    until("nothing is left on the phone", || names(&moving).is_empty()).await;
    app.phone().clear_transfers();
    assert_eq!(app.only(), None);
    assert_eq!(names(&folder).len(), 4, "clearing the list took a file");
    lab.stop().await;
}

#[tokio::test]
async fn a_share_handed_over_again_after_a_restart_is_sent_once() {
    let mut lab = Lab::new().await;
    let mut app = App::paired(&mut lab).await;
    let folder = lab.folders.path().join("from phone");
    fs::create_dir(&folder).unwrap();
    let share = "0193A7F0-AAAA-4BBB-8CCC-0123456789AB";
    for _ in 0..2 {
        let files = vec![app.new_file("shared.txt", b"once")];
        let to = Some(text_of(&folder));
        let sending = app.phone().send_files(None, files, to, Some(share.into()));
        let id = within("taking them in", sending).await.unwrap();
        assert_eq!(id, share.to_lowercase());
        app.restart();
    }
    app.phone().connect().await;
    assert_eq!(app.over().await.state, TransferState::Done);
    assert_eq!(names(&folder), ["shared.txt"]);
    let files = vec![app.new_file("a.txt", b"a")];
    let outside = app
        .phone()
        .send_files(None, files, None, Some("../up".into()));
    assert!(within("refusing it", outside).await.is_err());
    lab.stop().await;
}

#[tokio::test]
async fn files_the_phone_cannot_list_are_not_taken() {
    let mut lab = Lab::new().await;
    let app = App::paired(&mut lab).await;
    let own = app.dir.path().join("own");
    // Stands where the list is written first.
    fs::create_dir(own.join("files.tmp")).unwrap();
    let files = vec![app.new_file("a.txt", b"a")];
    let taking = app.phone().send_files(None, files, None, None);
    let refused = within("taking them in", taking).await.unwrap_err();
    assert!(refused.to_string().contains("could not save"), "{refused}");
    assert!(app.only().is_none());
    assert!(names(&own.join("moving")).is_empty());
    lab.stop().await;
}

#[tokio::test]
async fn a_key_never_leaves_the_phone() {
    let mut lab = Lab::new().await;
    let app = App::paired(&mut lab).await;
    app.phone().connect().await;
    let folder = lab.folders.path().join("from phone");
    fs::create_dir(&folder).unwrap();
    let files = vec![
        app.new_file("a.txt", b"a"),
        app.new_file("server.key", b"secret"),
    ];
    let sending = app
        .phone()
        .send_files(None, files, Some(text_of(&folder)), None);
    within("taking them in", sending).await.unwrap();
    let TransferState::Failed { why } = app.over().await.state else {
        panic!("a key was sent");
    };
    assert!(why.contains("server.key is a key"), "{why}");
    assert!(names(&folder).is_empty());
    assert_eq!(left_over(&lab), 0);
    lab.stop().await;
}

fn bring(folder: &Path, files: &[(&str, u64)]) -> Request {
    Request::BringFiles {
        batch_id: BATCH.into(),
        folder: Some(text_of(folder)),
        files: files
            .iter()
            .map(|(name, bytes)| FileInfo {
                name: (*name).into(),
                bytes: *bytes,
                modified_ms: None,
            })
            .collect(),
    }
}

fn part(file: u32, at: u64, bytes: &[u8]) -> Request {
    Request::FilePart {
        batch_id: BATCH.into(),
        file,
        at,
        data: BASE64.encode(bytes),
    }
}

fn place() -> Request {
    Request::PlaceFiles {
        batch_id: BATCH.into(),
    }
}

async fn held(link: &mut Link, request: Request) -> Vec<u64> {
    match link.ask(request).await {
        Reply::Held { bytes, .. } => bytes,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_cut_off_transfer_leaves_nothing_and_goes_on_where_it_was() {
    let mut lab = Lab::new().await;
    let (phone, mut link) = lab.phone().await;
    let folder = lab.folders.path().join("from phone");
    fs::create_dir(&folder).unwrap();
    let files = [("a.txt", 6), ("b.txt", 3)];
    assert_eq!(held(&mut link, bring(&folder, &files)).await, [0, 0]);
    let first = link.fire(part(0, 0, b"one")).await;
    let second = link.fire(part(0, 3, b"two")).await;
    assert_eq!(link.reply(first).await, Reply::Done {});
    assert_eq!(link.reply(second).await, Reply::Done {});
    let gap = link.ask(part(1, 1, b"x")).await;
    assert!(
        matches!(
            gap,
            Reply::Failed {
                code: Failure::Unavailable,
                ..
            }
        ),
        "{gap:?}"
    );
    let more = link.ask(part(1, 0, b"four")).await;
    assert!(matches!(more, Reply::Failed { .. }), "{more:?}");
    let early = link.ask(place()).await;
    assert!(matches!(early, Reply::Failed { .. }), "{early:?}");
    link.conn.close(0u32.into(), b"");
    assert!(
        names(&folder).is_empty(),
        "something shows before all is there"
    );

    let mut link = phone.link().await;
    assert_eq!(held(&mut link, bring(&folder, &files)).await, [6, 0]);
    assert_eq!(link.ask(part(1, 0, b"end")).await, Reply::Done {});
    assert!(
        names(&folder).is_empty(),
        "something shows before all is there"
    );
    let placed = Reply::Placed {
        placed: 2,
        notes: Vec::new(),
    };
    assert_eq!(link.ask(place()).await, placed);
    // The reply may have been lost, so the phone asks anew.
    assert_eq!(held(&mut link, bring(&folder, &files)).await, [6, 3]);
    assert_eq!(link.ask(place()).await, placed);
    assert_eq!(names(&folder), ["a.txt", "b.txt"]);
    assert_eq!(fs::read(folder.join("a.txt")).unwrap(), b"onetwo");
    lab.stop().await;
}

#[tokio::test]
async fn a_batch_that_could_do_harm_is_refused() {
    let mut lab = Lab::new().await;
    let (_phone, mut link) = lab.phone().await;
    let folder = lab.folders.path().join("from phone");
    fs::create_dir(&folder).unwrap();
    let own = lab.dir.path().to_owned();
    for (into, name) in [
        (&folder, "../up.txt"),
        (&folder, "sub/a.txt"),
        (&folder, "nul"),
        (&folder, "id_rsa"),
        (&own, "a.txt"),
        (&folder.join("none"), "a.txt"),
    ] {
        let reply = link.ask(bring(into, &[(name, 1)])).await;
        assert!(matches!(reply, Reply::Failed { .. }), "{name}: {reply:?}");
    }
    let unknown = link.ask(part(0, 0, b"x")).await;
    assert!(
        matches!(
            unknown,
            Reply::Failed {
                code: Failure::NotFound,
                ..
            }
        ),
        "{unknown:?}"
    );
    assert_eq!(left_over(&lab), 0);

    held(&mut link, bring(&folder, &[("a.txt", 1)])).await;
    assert_eq!(left_over(&lab), 1);
    let batch_id = BATCH.into();
    assert_eq!(
        link.ask(Request::DropFiles { batch_id }).await,
        Reply::Done {}
    );
    assert_eq!(left_over(&lab), 0);
    lab.stop().await;
}

#[tokio::test]
async fn the_phone_picks_a_folder() {
    let mut lab = Lab::new().await;
    let app = App::paired(&mut lab).await;
    app.phone().connect().await;
    let folder = lab.folders.path().join("pick");
    fs::create_dir_all(folder.join("inside")).unwrap();
    let listed = app.phone().folders(None, Some(text_of(&folder)));
    let listed = within("the folders", listed).await.unwrap();
    assert_eq!(listed.folders, ["inside"]);
    assert!(!listed.drives.is_empty() && !listed.places.is_empty());
    let gone = app
        .phone()
        .folders(None, Some(text_of(&folder.join("none"))));
    assert_eq!(within("the folders", gone).await, Err(PhoneError::NotFound));
    lab.stop().await;
}

#[tokio::test]
async fn files_wait_on_the_pc_until_the_app_is_opened() {
    let mut lab = Lab::new().await;
    let app = App::paired(&mut lab).await;
    let id = lab.phone_id().await;
    let from = lab.folders.path().join("to phone");
    fs::create_dir(&from).unwrap();
    fs::write(from.join("a.zip"), big()).unwrap();
    fs::write(from.join("empty"), "").unwrap();
    fs::write(from.join("b.txt"), "b").unwrap();
    fs::write(from.join("app.pem"), "secret").unwrap();
    fs::create_dir(app.received()).unwrap();
    fs::write(app.received().join("a.zip"), "the phone's own").unwrap();

    let key = lab
        .send_to(&id, &[&from.join("app.pem")])
        .await
        .unwrap_err();
    assert!(key.message.contains("never sent"), "{}", key.message);
    lab.send_to(&id, &[&from.join("a.zip")]).await.unwrap();
    // More of them join those that wait, once.
    let more = [from.join("a.zip"), from.join("empty"), from.join("b.txt")];
    let mut status = lab
        .send_to(&id, &more.each_ref().map(|file| file.as_path()))
        .await
        .unwrap();
    let files = status.phones.remove(0).files.unwrap();
    assert_eq!((files.count, files.state), (3, FilesSentState::Waiting));

    let mut lab = lab.restart().await;
    assert_eq!(lab.files_state().await, Some(FilesSentState::Waiting));
    // The core has moved to another port, which only a new code tells a phone on one PC.
    let code = lab.code().await.to_text();
    let pairing = app.phone().pair(code, "Test phone".into());
    within("pairing", pairing).await.unwrap();
    app.phone().connect().await;
    assert_eq!(app.over().await.state, TransferState::Done);
    let all = ["a (2).zip", "a.zip", "b.txt", "empty"];
    assert_eq!(names(&app.received()), all);
    lab.stop().await;
}

#[tokio::test]
async fn an_app_that_is_ended_goes_on_where_it_was() {
    let mut lab = Lab::new().await;
    let mut app = App::paired(&mut lab).await;
    let id = lab.phone_id().await;
    app.phone().connect().await;
    let bytes = big().repeat(20);
    let folder = lab.folders.path().join("from phone");
    fs::create_dir(&folder).unwrap();
    let begun = |app: &App| app.only().is_some_and(|it| it.moved > 0);

    let files = vec![app.new_file("up.zip", &bytes)];
    let sending = app
        .phone()
        .send_files(None, files, Some(text_of(&folder)), None);
    within("taking them in", sending).await.unwrap();
    until("it goes up", || begun(&app)).await;
    app.restart();
    app.phone().connect().await;
    let sent = app.over().await;
    assert_eq!(sent.state, TransferState::Done);
    assert_eq!(names(&folder), ["up.zip"]);
    assert!(
        fs::read(folder.join("up.zip")).unwrap() == bytes,
        "it arrived damaged"
    );
    app.phone().drop_transfer(sent.id);

    let from = lab.folders.path().join("down.zip");
    fs::write(&from, &bytes).unwrap();
    lab.send_to(&id, &[&from]).await.unwrap();
    until("it comes down", || begun(&app)).await;
    app.restart();
    app.phone().connect().await;
    let came = app.over().await;
    assert_eq!(came.state, TransferState::Done);
    assert_eq!(names(&app.received()), ["down.zip"]);
    assert!(
        fs::read(app.received().join("down.zip")).unwrap() == bytes,
        "it came damaged"
    );
    lab.stop().await;
}

#[tokio::test]
async fn what_a_phone_was_sending_outlives_the_core() {
    let mut lab = Lab::new().await;
    let (mut phone, mut link) = lab.phone().await;
    let folder = lab.folders.path().join("from phone");
    fs::create_dir(&folder).unwrap();
    let files = [("a.txt", 6), ("b.txt", 3)];
    held(&mut link, bring(&folder, &files)).await;
    assert_eq!(link.ask(part(0, 0, b"onetwo")).await, Reply::Done {});
    assert_eq!(link.ask(part(1, 0, b"e")).await, Reply::Done {});

    let mut lab = lab.restart().await;
    phone.moved_to(&lab.code().await);
    let mut link = phone.link().await;
    // The end of the last one may not be on the disk, so it comes again.
    assert_eq!(held(&mut link, bring(&folder, &files)).await, [6, 0]);
    assert_eq!(link.ask(part(1, 0, b"end")).await, Reply::Done {});
    let placed = link.ask(place()).await;
    assert!(
        matches!(placed, Reply::Placed { placed: 2, .. }),
        "{placed:?}"
    );
    assert_eq!(fs::read(folder.join("a.txt")).unwrap(), b"onetwo");
    assert_eq!(fs::read(folder.join("b.txt")).unwrap(), b"end");
    assert_eq!(left_over(&lab), 0);
    lab.stop().await;
}

#[tokio::test]
async fn a_phone_that_has_all_hears_whether_it_was_called_off() {
    let mut lab = Lab::new().await;
    let (_phone, mut link) = lab.phone().await;
    let id = lab.phone_id().await;
    let (one, two) = (
        lab.folders.path().join("a.txt"),
        lab.folders.path().join("b.txt"),
    );
    fs::write(&one, "one").unwrap();
    fs::write(&two, "two").unwrap();
    link.ask(Request::WatchFiles {}).await;
    lab.send_to(&id, &[&one]).await.unwrap();
    let Event::Offered { files: Some(files) } = link.event().await else {
        panic!("nothing is offered");
    };
    let fetched = |files: u32, batch_id: &str| Request::FilesFetched {
        batch_id: batch_id.into(),
        files,
    };
    lab.send_to(&id, &[&two]).await.unwrap();
    let more = link.ask(fetched(1, &files.batch_id)).await;
    let is_more = matches!(
        more,
        Reply::Failed {
            code: Failure::Unavailable,
            ..
        }
    );
    assert!(is_more, "{more:?}");
    lab.window
        .call::<PhoneStopFiles>(PhoneStopFilesParams {
            phone_id: id.clone(),
        })
        .await
        .unwrap();
    let off = link.ask(fetched(2, &files.batch_id)).await;
    assert!(
        matches!(
            off,
            Reply::Failed {
                code: Failure::NotFound,
                ..
            }
        ),
        "{off:?}"
    );
    assert_eq!(lab.files_state().await, Some(FilesSentState::Stopped));

    lab.send_to(&id, &[&one]).await.unwrap();
    let batch_id = loop {
        if let Event::Offered { files: Some(now) } = link.event().await
            && now.batch_id != files.batch_id
        {
            break now.batch_id;
        }
    };
    // The answer may have been lost, so it asks again.
    for _ in 0..2 {
        assert_eq!(link.ask(fetched(1, &batch_id)).await, Reply::Done {});
    }
    lab.stop().await;
}

#[tokio::test]
async fn files_go_to_the_phone_and_replace_nothing() {
    let mut lab = Lab::new().await;
    let mut app = App::paired(&mut lab).await;
    let id = lab.phone_id().await;
    let from = lab.folders.path().join("to phone");
    fs::create_dir(&from).unwrap();
    fs::write(from.join("a.zip"), big()).unwrap();
    fs::write(from.join("empty"), "").unwrap();
    fs::create_dir(app.received()).unwrap();
    fs::write(app.received().join("a.zip"), "the phone's own").unwrap();
    lab.send_to(&id, &[&from.join("a.zip"), &from.join("empty")])
        .await
        .unwrap();
    app.phone().connect().await;
    let came = app.over().await;
    assert_eq!(came.state, TransferState::Done);
    assert!(came.incoming && came.fresh);
    assert_eq!(came.files, ["a (2).zip", "empty"]);
    assert_eq!(names(&app.received()), ["a (2).zip", "a.zip", "empty"]);
    assert_eq!(fs::read(app.received().join("a (2).zip")).unwrap(), big());
    let done = |state: &FilesSentState| matches!(state, FilesSentState::Done { placed: 2, .. });
    lab.told(done).await;
    app.phone().took_in(came.id);

    app.restart();
    let kept = app.only().unwrap();
    assert!(kept.state == TransferState::Done && !kept.fresh);
    app.phone().connect().await;
    lab.send_to(&id, &[&from.join("empty")]).await.unwrap();
    until("the next batch came", || {
        app.phone()
            .transfers()
            .first()
            .is_some_and(|it| it.files == ["empty (2)"])
    })
    .await;
    assert_eq!(names(&app.received()).len(), 4, "the first came twice");
    lab.stop().await;
}

#[tokio::test]
async fn either_side_can_call_off_what_goes_to_the_phone() {
    let mut lab = Lab::new().await;
    let (_phone, mut link) = lab.phone().await;
    let id = lab.phone_id().await;
    let file = lab.folders.path().join("a.txt");
    fs::write(&file, "text").unwrap();
    let watching = link.ask(Request::WatchFiles {}).await;
    assert_eq!(watching, Reply::Offered { files: None });

    let offered = async |lab: &mut Lab, link: &mut Link| {
        lab.send_to(&id, &[&file]).await.unwrap();
        match link.event().await {
            Event::Offered { files: Some(files) } => files.batch_id,
            other => panic!("{other:?}"),
        }
    };
    let batch_id = offered(&mut lab, &mut link).await;
    let fetch = |batch_id: &str| Request::FetchPart {
        batch_id: batch_id.into(),
        file: 0,
        at: 0,
    };
    let part = link.ask(fetch(&batch_id)).await;
    assert_eq!(
        part,
        Reply::FilePart {
            data: BASE64.encode("text")
        }
    );
    let sending = |state: &FilesSentState| matches!(state, FilesSentState::Sending { sent: 4, .. });
    lab.told(sending).await;
    let params = PhoneStopFilesParams {
        phone_id: id.clone(),
    };
    lab.window.call::<PhoneStopFiles>(params).await.unwrap();
    assert_eq!(link.event().await, Event::Offered { files: None });
    let gone = link.ask(fetch(&batch_id)).await;
    assert!(
        matches!(
            gone,
            Reply::Failed {
                code: Failure::NotFound,
                ..
            }
        ),
        "{gone:?}"
    );
    assert_eq!(lab.files_state().await, Some(FilesSentState::Stopped));

    let batch_id = offered(&mut lab, &mut link).await;
    let dropped = link.ask(Request::DropFiles { batch_id }).await;
    assert_eq!(dropped, Reply::Done {});
    assert_eq!(link.event().await, Event::Offered { files: None });
    let state = lab.files_state().await;
    assert!(
        matches!(state, Some(FilesSentState::Failed { .. })),
        "{state:?}"
    );

    let batch_id = offered(&mut lab, &mut link).await;
    fs::write(&file, "changed since").unwrap();
    let changed = link.ask(fetch(&batch_id)).await;
    assert!(
        matches!(
            changed,
            Reply::Failed {
                code: Failure::Other,
                ..
            }
        ),
        "{changed:?}"
    );
    let Some(FilesSentState::Failed { why }) = lab.files_state().await else {
        panic!("it goes on");
    };
    assert!(why.contains("changed while"), "{why}");
    lab.stop().await;
}

#[tokio::test]
async fn a_removed_phone_leaves_no_files() {
    let mut lab = Lab::new().await;
    let (mut phone, mut link) = lab.phone().await;
    let file = lab.folders.path().join("a.txt");
    fs::write(&file, "text").unwrap();
    held(&mut link, bring(lab.folders.path(), &[("b.txt", 1)])).await;
    lab.send_to(&phone.id(), &[&file]).await.unwrap();
    assert_eq!(left_over(&lab), 1);
    let phone_id = phone.id();
    let removed = PhoneRemoveParams { phone_id };
    lab.window.call::<PhoneRemove>(removed).await.unwrap();
    until("nothing is left", || left_over(&lab) == 0).await;
    let gone = lab.send_to(&phone.id(), &[&file]).await.unwrap_err();
    assert_eq!(gone.code, ErrorCode::NotFound);

    // The same phone again starts with nothing.
    let code = lab.code().await;
    phone.moved_to(&code);
    phone.pair(&code).await.expect("the phone was refused");
    assert_eq!(lab.files_state().await, None);
    lab.stop().await;
}

/// The other half of `scripts/mac.py sim --pc-files`, which gets the code and the folder this prints.
#[tokio::test]
#[ignore = "waits for the app in the simulator on the Mac"]
async fn a_picture_goes_to_the_app_and_comes_back() {
    let mut lab = Lab::with(|config| config.phone_net = feresa_core::PhoneNet::Internet).await;
    let folder = lab.folders.path().join("from phone");
    fs::create_dir_all(folder.join("inside")).unwrap();
    let picture = lab.folders.path().join("Harbor.png");
    let own = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../ios/App/Assets.xcassets/AppIcon.appiconset/icon.png");
    // Written anew, not copied with its time: Photos lists the newest first.
    fs::write(&picture, fs::read(own).unwrap()).unwrap();
    println!("CODE {}", lab.code().await.to_text());
    println!("FOLDER {}", folder.display());
    let there_and_back = async {
        while lab.status().await.phones.is_empty() {
            feresa_testing::look_again().await;
        }
        let id = lab.phone_id().await;
        lab.send_to(&id, &[&picture]).await.unwrap();
        while !matches!(lab.files_state().await, Some(FilesSentState::Done { .. })) {
            feresa_testing::look_again().await;
        }
        println!("IT WENT");
        while names(&folder).len() < 2 {
            feresa_testing::look_again().await;
        }
    };
    let ten_minutes = std::time::Duration::from_secs(600);
    tokio::time::timeout(ten_minutes, there_and_back)
        .await
        .expect("the app did not do it");
    let came = names(&folder);
    println!("IT CAME BACK {came:?}");
    assert!(fs::read(folder.join(&came[0])).unwrap() == fs::read(&picture).unwrap());
    // The app hears that it is there.
    feresa_testing::pause(
        std::time::Duration::from_secs(20),
        "the app shows it meanwhile",
    )
    .await;
    lab.stop().await;
}
