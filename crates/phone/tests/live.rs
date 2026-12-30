//! A terminal and a web page that the phone looks at.

mod common;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_phone_protocol::{
    Command, Event, Look, Request, TermLine, TermRun, TerminalPage, WebPages,
};
use feresa_testing::until;

use common::{Pc, TestPhone};

fn terminal(id: Option<&str>) -> Look {
    Look::Terminal {
        thread_id: "chat".into(),
        terminal_id: id.map(Into::into),
    }
}

fn line(text: &str) -> TermLine {
    let run = TermRun {
        text: text.into(),
        ..TermRun::default()
    };
    TermLine { runs: vec![run] }
}

fn looks(pc: &Pc, at: Option<&Look>) -> usize {
    pc.count(|request| matches!(request, Request::Look { at: asked } if asked.as_ref() == at))
}

fn whole(texts: &[&str]) -> Event {
    let command = Command {
        number: 1,
        lines: texts.iter().map(|text| line(text)).collect(),
        ..Command::default()
    };
    let page = TerminalPage {
        terminal_id: "one".into(),
        commands: vec![command],
        ..TerminalPage::default()
    };
    Event::Terminal {
        thread_id: "chat".into(),
        page,
    }
}

fn from(from: u32, text: &str) -> Event {
    Event::CommandLines {
        terminal_id: "one".into(),
        number: 1,
        from,
        lines: vec![line(text)],
    }
}

fn shows(phone: &TestPhone, texts: &[&str]) -> bool {
    let told = phone.ears.terminals.lock().unwrap();
    let shown = told.last().and_then(|view| view.shown.as_ref());
    shown.is_some_and(|page| {
        let lines: Vec<TermLine> = texts.iter().map(|text| line(text)).collect();
        page.commands[0].lines == lines
    })
}

#[tokio::test]
async fn a_terminal_is_followed_on_every_connection_and_asked_again_when_out_of_step() {
    let pc = Pc::new().await;
    let dir = tempfile::tempdir().unwrap();
    let phone = TestPhone::new(dir.path(), &feresa_phone::new_key());
    phone.pair(pc.code(), "Phone".into()).await.unwrap();
    phone.connect().await;
    let look = terminal(None);
    phone.look(Some(look.clone()));
    until("it is asked for", || looks(&pc, Some(&look)) == 1).await;

    pc.tell(whole(&["one", "50 %"]));
    pc.tell(from(1, "100 %"));
    until("the line is replaced", || shows(&phone, &["one", "100 %"])).await;

    pc.tell(from(7, "after a gap"));
    until("it is asked for again", || looks(&pc, Some(&look)) == 2).await;
    assert!(shows(&phone, &["one", "100 %"]));

    phone.rest();
    until("the connection is gone", || pc.said().open_now == 0).await;
    phone.connect().await;
    until("it goes on", || looks(&pc, Some(&look)) == 3).await;

    let before = looks(&pc, None);
    phone.look(None);
    until("the phone turns away", || looks(&pc, None) > before).await;
}

#[tokio::test]
async fn a_picture_is_shown_and_told_as_seen_until_another_page_comes_to_the_front() {
    let pc = Pc::new().await;
    let dir = tempfile::tempdir().unwrap();
    let phone = TestPhone::new(dir.path(), &feresa_phone::new_key());
    phone.pair(pc.code(), "Phone".into()).await.unwrap();
    phone.connect().await;
    let look = Look::Page {
        thread_id: "chat".into(),
        page_id: None,
        width: 390,
        height: 700,
        scale: 2.0,
    };
    phone.look(Some(look.clone()));
    until("it is asked for", || looks(&pc, Some(&look)) == 1).await;
    let front = |page: &str| Event::WebPages {
        thread_id: "chat".into(),
        pages: WebPages {
            window: true,
            shown: Some(page.into()),
            ..WebPages::default()
        },
    };
    pc.tell(front("a"));
    pc.tell(Event::PagePicture {
        page_id: "a".into(),
        number: 4,
        width: 390.0,
        height: 700.0,
        data: BASE64.encode(b"jpeg"),
    });
    let last = || phone.ears.pictures.lock().unwrap().last().cloned();
    until("the picture is there", || {
        last()
            .flatten()
            .is_some_and(|it| it.page_id == "a" && it.data == b"jpeg")
    })
    .await;
    until("the PC may send the next", || {
        pc.count(|it| matches!(it, Request::PictureSeen { number: 4, .. })) == 1
    })
    .await;
    pc.tell(front("b"));
    until("the other page has none yet", || last() == Some(None)).await;
}
