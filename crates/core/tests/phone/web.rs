//! A session's web pages on the phone, with the test in place of the window that draws them.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_phone_protocol::{
    Event, FILE_PART, Failure, Look, PageAct, PageAsk, PageAskKind, PageField, PageKey, PageReply,
    Reply, Request, WebPages,
};
use feresa_protocol::*;

use crate::lab::{Lab, Link, Phone, Window, read_code};

fn look(thread: &Thread, page: Option<&str>) -> Request {
    Request::Look {
        at: Some(Look::Page {
            thread_id: thread.id.0.clone(),
            page_id: page.map(Into::into),
            width: 393,
            height: 700,
            scale: 9.0,
        }),
    }
}

fn act(thread: &Thread, page: &str, act: PageAct) -> Request {
    Request::UsePage {
        thread_id: thread.id.0.clone(),
        page_id: page.into(),
        act: Box::new(act),
    }
}

fn page(id: &str) -> LookedPage {
    LookedPage {
        id: id.into(),
        title: format!("Page {id}"),
        url: "https://example.com/".into(),
        loading: false,
        can_back: false,
        can_forward: false,
        claude: None,
        taken: false,
        pointer: None,
        field: None,
        ask: None,
        trouble: None,
    }
}

async fn serves(window: &mut Window) {
    window.call::<BrowserServe>(Empty {}).await.unwrap();
}

async fn tells(window: &mut Window, id: u64, pages: Vec<LookedPage>, shown: Option<&str>) {
    let shown = shown.map(Into::into);
    let looked = BrowserLookedParams { id, pages, shown };
    window.call::<BrowserLooked>(looked).await.unwrap();
}

async fn draws(window: &mut Window, id: u64, page: &str, data: &str) {
    let picture = BrowserPictureParams {
        id,
        page: page.into(),
        width: 393.0,
        height: 700.0,
        data: data.into(),
    };
    window.call::<BrowserPicture>(picture).await.unwrap();
}

async fn answers(window: &mut Window, id: u64, text: &str, failed: bool) {
    let answer = PageAnswer {
        text: text.into(),
        image: None,
        failed,
    };
    let params = BrowserAnswerParams { id, answer };
    window.call::<BrowserAnswer>(params).await.unwrap();
}

async fn pages(link: &mut Link) -> WebPages {
    loop {
        if let Event::WebPages { pages, .. } = link.event().await {
            return pages;
        }
    }
}

async fn picture(link: &mut Link) -> (String, u64, String) {
    loop {
        match link.event().await {
            Event::PagePicture {
                page_id,
                number,
                data,
                ..
            } => return (page_id, number, data),
            Event::WebPages { .. } => panic!("the pages were told again"),
            _ => {}
        }
    }
}

#[tokio::test]
async fn the_pages_come_first_and_then_one_picture_at_a_time() {
    let mut lab = Lab::new().await;
    let thread = lab.window.new_chat(&lab.project.id, "Shop").await;
    let (_phone, mut link) = lab.phone().await;
    serves(&mut lab.window).await;
    assert_eq!(link.ask(look(&thread, None)).await, Reply::Done {});
    let asked = lab.window.event::<OnPageLook>(|_| true).await;
    assert_eq!(asked.session_id, thread.session_id);
    assert_eq!((asked.width, asked.height, asked.scale), (393, 700, 3.0));
    assert_eq!(asked.page, None);

    let id = asked.id;
    let field = LookedPage {
        field: Some(PageFieldKind::Secret),
        ..page("a")
    };
    tells(&mut lab.window, id, vec![field, page("b")], Some("a")).await;
    let told = pages(&mut link).await;
    assert!(told.window);
    assert_eq!(told.tabs[0].field, Some(PageField::Secret));
    assert_eq!((told.tabs.len(), told.shown), (2, Some("a".into())));

    draws(&mut lab.window, id, "a", "first").await;
    let (of, number, data) = picture(&mut link).await;
    assert_eq!((of.as_str(), number, data.as_str()), ("a", 1, "first"));

    // Of those that come before the phone has the first, only the newest goes on.
    draws(&mut lab.window, id, "a", "second").await;
    draws(&mut lab.window, id, "a", "third").await;
    tells(&mut lab.window, id, vec![page("a")], Some("a")).await;
    assert_eq!(pages(&mut link).await.tabs.len(), 1);
    let page_id = of;
    link.ask(Request::PictureSeen { page_id, number }).await;
    let seen = lab.window.event::<OnPageSeen>(|_| true).await;
    assert_eq!((seen.id, seen.page.as_str()), (id, "a"));
    let (_, number, data) = picture(&mut link).await;
    assert_eq!((number, data.as_str()), (2, "third"));

    // The window sends nothing more of a page until it hears of the last picture.
    let page_id = "a".into();
    link.ask(Request::PictureSeen { page_id, number }).await;
    draws(&mut lab.window, id, "b", "not shown").await;
    let over = lab
        .window
        .event::<OnPageSeen>(|seen| seen.page == "b")
        .await;
    assert_eq!(over.id, id);

    link.ask(Request::Look { at: None }).await;
    lab.window
        .event::<OnPageLookOver>(|over| over.id == id)
        .await;
    lab.stop().await;
}

#[tokio::test]
async fn a_window_that_goes_and_comes_back_is_told_and_goes_on() {
    let mut lab = Lab::new().await;
    let thread = lab.window.new_chat(&lab.project.id, "Shop").await;
    let (_phone, mut link) = lab.phone().await;
    link.ask(look(&thread, Some("a"))).await;
    let told = pages(&mut link).await;
    assert_eq!((told.window, told.tabs.len()), (false, 0));

    let mut window = Window::connect(&lab.running).await;
    serves(&mut window).await;
    let id = window.event::<OnPageLook>(|_| true).await.id;
    tells(&mut window, id, vec![page("a")], Some("a")).await;
    assert!(pages(&mut link).await.window);
    draws(&mut window, id, "a", "first").await;
    picture(&mut link).await;

    drop(window);
    assert!(!pages(&mut link).await.window);

    serves(&mut lab.window).await;
    let again = lab.window.event::<OnPageLook>(|_| true).await;
    assert_eq!((again.id, again.page.as_deref()), (id, Some("a")));
    tells(&mut lab.window, id, vec![page("a")], Some("a")).await;
    assert!(pages(&mut link).await.window);
    lab.stop().await;
}

#[tokio::test]
async fn what_the_phone_does_reaches_the_window_in_order() {
    let mut lab = Lab::new().await;
    let thread = lab.window.new_chat(&lab.project.id, "Shop").await;
    let (_phone, mut link) = lab.phone().await;
    serves(&mut lab.window).await;
    let text = |at: usize| PageAct::Type {
        text: at.to_string(),
    };
    let mut fired = Vec::new();
    for at in 0..20 {
        fired.push(link.fire(act(&thread, "a", text(at))).await);
    }
    fired.push(
        link.fire(act(
            &thread,
            "a",
            PageAct::Press {
                key: PageKey::Enter,
            },
        ))
        .await,
    );
    for at in 0..=20 {
        let asked = lab.window.event::<OnOwnerAsked>(|_| true).await;
        assert_eq!(asked.session_id, thread.session_id);
        assert_eq!(asked.page.as_deref(), Some("a"));
        let wanted = match at {
            20 => OwnerDeed::Press {
                key: OwnerKey::Enter,
            },
            _ => OwnerDeed::Type {
                text: at.to_string(),
            },
        };
        assert_eq!(asked.deed, wanted);
        answers(&mut lab.window, asked.id, "", false).await;
    }
    for id in fired {
        assert_eq!(link.reply(id).await, Reply::Done {});
    }

    let open = Request::OpenPage {
        thread_id: thread.id.0.clone(),
        url: "example.com".into(),
    };
    let open = link.fire(open).await;
    let asked = lab.window.event::<OnOwnerAsked>(|_| true).await;
    assert_eq!(asked.page, None);
    answers(&mut lab.window, asked.id, "new", false).await;
    let page_id = "new".into();
    assert_eq!(link.reply(open).await, Reply::Page { page_id });
    lab.stop().await;
}

#[tokio::test]
async fn what_the_window_refuses_is_refused_in_its_words() {
    let mut lab = Lab::new().await;
    let thread = lab.window.new_chat(&lab.project.id, "Shop").await;
    let other = lab.window.new_chat(&lab.project.id, "Another").await;
    let (_phone, mut link) = lab.phone().await;
    serves(&mut lab.window).await;
    let tap = PageAct::Tap { x: 1.0, y: 2.0 };
    let tapped = link.fire(act(&thread, "a", tap.clone())).await;
    let asked = lab.window.event::<OnOwnerAsked>(|_| true).await;
    let why = "Claude is using this page.";
    answers(&mut lab.window, asked.id, why, true).await;
    let Reply::Failed { message, .. } = link.reply(tapped).await else {
        panic!("it was not refused");
    };
    assert_eq!(message, why);

    // The window knows whose page it is by the session the core names.
    link.fire(act(&other, "a", tap.clone())).await;
    let asked = lab.window.event::<OnOwnerAsked>(|_| true).await;
    assert_eq!(asked.session_id, other.session_id);

    let gone = Thread {
        id: ThreadId("gone".into()),
        ..thread
    };
    assert_eq!(link.fails(act(&gone, "a", tap)).await, Failure::NotFound);
    assert_eq!(link.fails(look(&gone, None)).await, Failure::NotFound);
    lab.stop().await;
}

fn part(file_id: &str, name: &str, at: usize, bytes: &[u8]) -> Request {
    Request::PageFilePart {
        file_id: file_id.into(),
        folders: vec![],
        name: name.into(),
        at: at as u64,
        data: BASE64.encode(bytes),
    }
}

fn gives(ask: &str, files: &[&str]) -> PageAct {
    PageAct::Answer {
        ask: ask.into(),
        reply: PageReply::Files {
            files: files.iter().map(|file| (*file).into()).collect(),
        },
    }
}

#[tokio::test]
async fn what_a_page_asks_is_told_and_its_files_reach_the_window_whole() {
    const FILE: &str = "01890a5d-ac96-774b-bcce-b302099a8057";
    let mut lab = Lab::new().await;
    let thread = lab.window.new_chat(&lab.project.id, "Shop").await;
    let (_phone, mut link) = lab.phone().await;
    serves(&mut lab.window).await;
    link.ask(look(&thread, None)).await;
    let id = lab.window.event::<OnPageLook>(|_| true).await.id;
    let asks = LookedPage {
        ask: Some(LookedAsk {
            id: "files-1".into(),
            what: LookedAskKind::Files {
                several: true,
                accepts: vec!["image/*".into()],
                folder: false,
            },
        }),
        ..page("a")
    };
    tells(&mut lab.window, id, vec![asks], Some("a")).await;
    let told = pages(&mut link).await;
    let wanted = PageAsk {
        id: "files-1".into(),
        what: PageAskKind::Files {
            several: true,
            accepts: vec!["image/*".into()],
            folder: false,
        },
    };
    assert_eq!(told.tabs[0].ask, Some(wanted));

    let photo: Vec<u8> = (0..FILE_PART + 9).map(|n| (n % 251) as u8).collect();
    let (first, rest) = photo.split_at(FILE_PART);
    // One that broke off is sent again from its start.
    for (at, bytes) in [(0, &photo[..5]), (0, first), (FILE_PART, rest)] {
        let sent = link.ask(part(FILE, "Summer.jpeg", at, bytes)).await;
        assert_eq!(sent, Reply::Done {});
    }
    let gap = part(FILE, "Summer.jpeg", 3, b"x");
    assert_eq!(link.fails(gap).await, Failure::Unavailable);
    for name in ["../up.txt", "a/b", "nul", ""] {
        link.fails(part(FILE, name, 0, b"x")).await;
    }

    let given = link
        .fire(act(&thread, "a", gives("files-1", &[FILE])))
        .await;
    let asked = lab.window.event::<OnOwnerAsked>(|_| true).await;
    let OwnerDeed::Answer {
        ask,
        reply: OwnerReply::Files { paths },
    } = asked.deed
    else {
        panic!("the window heard {:?}", asked.deed);
    };
    assert_eq!((ask.as_str(), paths.len()), ("files-1", 1));
    assert!(paths[0].ends_with("Summer.jpeg"), "{}", paths[0]);
    assert_eq!(std::fs::read(&paths[0]).unwrap(), photo);
    answers(&mut lab.window, asked.id, "", false).await;
    assert_eq!(link.reply(given).await, Reply::Done {});

    for file in ["01890a5d-ac96-774b-bcce-b302099a8058", "..", ""] {
        let missing = act(&thread, "a", gives("files-1", &[file]));
        assert_eq!(link.fails(missing).await, Failure::NotFound, "{file}");
    }
    lab.stop().await;
}

#[tokio::test]
async fn a_folder_for_a_page_reaches_the_window_as_one() {
    const TRIP: &str = "01890a5d-ac96-774b-bcce-b302099a8059";
    let mut lab = Lab::new().await;
    let thread = lab.window.new_chat(&lab.project.id, "Shop").await;
    let (_phone, mut link) = lab.phone().await;
    serves(&mut lab.window).await;
    link.ask(look(&thread, None)).await;
    let id = lab.window.event::<OnPageLook>(|_| true).await.id;
    tells(&mut lab.window, id, vec![page("a")], Some("a")).await;
    pages(&mut link).await;

    let of_trip = |folders: &[&str], name: &str, at: usize, bytes: &[u8]| {
        let Request::PageFilePart { data, .. } = part(TRIP, name, at, bytes) else {
            unreachable!()
        };
        Request::PageFilePart {
            file_id: TRIP.into(),
            folders: folders.iter().map(|one| (*one).into()).collect(),
            name: name.into(),
            at: at as u64,
            data,
        }
    };
    for request in [
        of_trip(&["Trip"], "plan.txt", 0, b"one"),
        of_trip(&["Trip"], "plan.txt", 3, b"two"),
        of_trip(&["Trip", "Day 1"], "plan.txt", 0, b"broke off"),
        of_trip(&["Trip", "Day 1"], "plan.txt", 0, b"three"),
    ] {
        assert_eq!(link.ask(request).await, Reply::Done {});
    }
    for folders in [["Trip", ".."], ["..", "Trip"], ["Trip", "a/b"], ["C:", "x"]] {
        link.fails(of_trip(&folders, "x", 0, b"x")).await;
    }

    let given = link
        .fire(act(&thread, "a", gives("files-1", &[TRIP])))
        .await;
    let asked = lab.window.event::<OnOwnerAsked>(|_| true).await;
    let OwnerDeed::Answer {
        reply: OwnerReply::Files { paths },
        ..
    } = asked.deed
    else {
        panic!("the window heard {:?}", asked.deed);
    };
    let [trip] = &paths[..] else {
        panic!("{paths:?}")
    };
    let trip = std::path::Path::new(trip);
    assert!(trip.ends_with("Trip"), "{}", trip.display());
    let read = |name: &str| std::fs::read_to_string(trip.join(name)).unwrap();
    assert_eq!(
        (read("plan.txt"), read("Day 1/plan.txt")),
        ("onetwo".into(), "three".into())
    );
    answers(&mut lab.window, asked.id, "", false).await;
    assert_eq!(link.reply(given).await, Reply::Done {});
    lab.stop().await;
}

/// `tools/electron/checks/phone-pages.mjs` plays the phone's owner over this one's pipes: requests
/// come in a line each, replies and events go out the same way.
#[tokio::test]
#[ignore = "is started by a check, against a window that runs"]
async fn a_phone_worked_from_outside() {
    let code = std::env::var("FERESA_TRIAL_CODE").unwrap();
    let code = read_code(&serde_json::from_str(&code).unwrap());
    let phone = Phone::new(&code).await;
    assert!(phone.pair(&code).await.is_some(), "the phone was refused");
    let link = phone.link().await;
    let (line, lines) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for text in std::io::stdin().lines().map_while(Result::ok) {
            let _ = line.send(serde_json::from_str(&text).unwrap());
        }
    });
    println!("\nphone null");
    link.worked_by(lines, |frame| {
        println!("phone {}", serde_json::to_string(&frame).unwrap());
    })
    .await;
}
