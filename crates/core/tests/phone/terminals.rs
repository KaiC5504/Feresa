//! The PC's own terminals from a phone, with the real shell.

use std::path::Path;

use feresa_core::store::sessions;
use feresa_phone_protocol::{
    Command, Event, Failure, Look, Reply, Request, TerminalPage, TerminalTab,
};
use feresa_protocol::*;

use super::lab::{Lab, Link};

/// What the phone has of the terminal it looks at, put together as its app does.
#[derive(Default, Debug)]
struct Shown {
    tabs: Option<Vec<TerminalTab>>,
    page: TerminalPage,
    /// How many times it was told all of it.
    whole: usize,
}

impl Shown {
    fn take(&mut self, event: Event) {
        match event {
            Event::Terminals { terminals, .. } => self.tabs = Some(terminals),
            Event::Terminal { page, .. } => {
                assert!(self.tabs.is_some(), "the list did not come first");
                self.page = page;
                self.whole += 1;
            }
            Event::Commands {
                terminal_id,
                after,
                commands,
                folder,
            } => {
                assert_eq!(terminal_id, self.page.terminal_id);
                self.page.take_commands(after, commands);
                self.page.folder = folder.or(self.page.folder.take());
            }
            Event::CommandLines {
                terminal_id,
                number,
                from,
                lines,
            } => {
                assert_eq!(terminal_id, self.page.terminal_id);
                assert!(self.page.take_lines(number, from, lines), "out of step");
            }
            Event::TerminalScreen { screen, .. } => self.page.screen = screen,
            _ => {}
        }
    }

    async fn until(&mut self, link: &mut Link, wanted: impl Fn(&Shown) -> bool) {
        while !wanted(self) {
            self.take(link.event().await);
        }
    }

    /// The last command of this text, once it is as `wanted`.
    async fn command(
        &mut self,
        link: &mut Link,
        text: &str,
        wanted: impl Fn(&Command) -> bool,
    ) -> Command {
        let find = |shown: &Shown| {
            let mut commands = shown.page.commands.iter().rev();
            commands.find(|it| it.text == text && wanted(it)).cloned()
        };
        self.until(link, |shown| find(shown).is_some()).await;
        find(self).unwrap()
    }
}

fn said(command: &Command) -> Vec<String> {
    let text = |line: &feresa_phone_protocol::TermLine| {
        let runs = line.runs.iter();
        runs.map(|run| run.text.as_str()).collect()
    };
    command.lines.iter().map(text).collect()
}

fn look(thread: &Thread, terminal: Option<&str>) -> Request {
    Request::Look {
        at: Some(Look::Terminal {
            thread_id: thread.id.0.clone(),
            terminal_id: terminal.map(Into::into),
        }),
    }
}

fn typing(thread: &Thread, terminal: &str, data: &str) -> Request {
    Request::TerminalInput {
        thread_id: thread.id.0.clone(),
        terminal_id: terminal.into(),
        data: data.into(),
    }
}

async fn start(link: &mut Link, thread: &Thread) -> String {
    let request = Request::StartTerminal {
        thread_id: thread.id.0.clone(),
        cols: 100,
        rows: 30,
    };
    match link.ask(request).await {
        Reply::Terminal { terminal_id } => terminal_id,
        other => panic!("expected a terminal, got {other:?}"),
    }
}

async fn does(link: &mut Link, request: Request) {
    let reply = link.ask(request).await;
    assert_eq!(reply, Reply::Done {});
}

fn ended(command: &Command) -> bool {
    command.ended_ms.is_some()
}

#[tokio::test]
async fn commands_typed_on_the_phone_run_on_the_pc() {
    let mut lab = Lab::new().await;
    let chat = lab.window.new_chat(&lab.project.id, "Mine").await;
    let other = lab.window.new_chat(&lab.project.id, "Other").await;
    let (_phone, mut link) = lab.phone().await;
    let mut shown = Shown::default();
    does(&mut link, look(&chat, None)).await;
    shown.until(&mut link, |it| it.tabs.is_some()).await;
    assert_eq!(shown.tabs.as_deref(), Some(&[][..]));

    let id = start(&mut link, &chat).await;
    shown.until(&mut link, |it| it.page.terminal_id == id).await;
    let tab = &shown.tabs.as_ref().unwrap()[0];
    assert_eq!((tab.id.as_str(), tab.ended), (id.as_str(), false));

    // One key at a time, without waiting for the PC, as somebody types.
    for key in "echo one-two-three\r".chars() {
        link.fire(typing(&chat, &id, &key.to_string())).await;
    }
    let echo = shown.command(&mut link, "echo one-two-three", ended).await;
    assert_eq!(
        (echo.exit_code, said(&echo)),
        (Some(0), vec!["one-two-three".into()])
    );
    let folder = lab.folders.path().join("app");
    let is_there = |it: &Shown| {
        let told = it.page.folder.as_deref().map(Path::new);
        told.is_some_and(|told| told.canonicalize().unwrap() == folder.canonicalize().unwrap())
    };
    shown.until(&mut link, is_there).await;
    assert_eq!(shown.page.screen, None);

    does(&mut link, typing(&chat, &id, "cmd /c exit 3\r")).await;
    let failed = shown.command(&mut link, "cmd /c exit 3", ended).await;
    assert_eq!((failed.exit_code, said(&failed)), (Some(3), vec![]));

    let waits = "Write-Host -NoNewline '10 %'; while (!(Test-Path go)) { Start-Sleep -m 20 }; \
                 Write-Host \"`r100 %\"; 'http://localhost:4321/'";
    does(&mut link, typing(&chat, &id, &format!("{waits}\r"))).await;
    let runs = shown
        .command(&mut link, waits, |it| !it.lines.is_empty())
        .await;
    assert_eq!((said(&runs), ended(&runs)), (vec!["10 %".into()], false));
    std::fs::write(folder.join("go"), "").unwrap();
    let done = shown.command(&mut link, waits, ended).await;
    assert_eq!(said(&done), ["100 %", "http://localhost:4321/"]);
    assert_eq!(done.page.as_deref(), Some("http://localhost:4321/"));
    assert_eq!(done.number, runs.number);

    let flood = "1..20000 | % { \"line $_\" }";
    does(&mut link, typing(&chat, &id, &format!("{flood}\r"))).await;
    let flooded = shown.command(&mut link, flood, ended).await;
    assert_eq!((flooded.cut, flooded.lines.len()), (19_500, 500));
    assert_eq!(said(&flooded)[499], "line 20000");

    let endless = "while (1) { Start-Sleep -m 20 }";
    does(&mut link, typing(&chat, &id, &format!("{endless}\r"))).await;
    shown.command(&mut link, endless, |it| !ended(it)).await;
    does(&mut link, typing(&chat, &id, "\x03")).await;
    shown.command(&mut link, endless, ended).await;
    assert_eq!(shown.whole, 1, "all of it was told again");

    let of_other = typing(&other, &id, "echo stranger\r");
    assert_eq!(link.fails(of_other).await, Failure::NotFound);
    let end = |thread: &Thread| Request::EndTerminal {
        thread_id: thread.id.0.clone(),
        terminal_id: id.clone(),
    };
    assert_eq!(link.fails(end(&other)).await, Failure::NotFound);
    does(&mut link, typing(&chat, &id, "echo last\r")).await;
    shown.command(&mut link, "echo last", ended).await;
    let texts = shown.page.commands.iter().map(|it| it.text.as_str());
    assert_eq!(texts.filter(|text| text.contains("stranger")).count(), 0);

    does(&mut link, end(&chat)).await;
    shown
        .until(&mut link, |it| it.tabs.as_ref().unwrap().is_empty())
        .await;
    lab.stop().await;
}

#[tokio::test]
async fn a_terminal_shows_what_it_did_before_the_phone_came_and_before_a_restart() {
    let mut lab = Lab::new().await;
    let chat = lab.window.new_chat(&lab.project.id, "Mine").await;
    let other = lab.window.new_chat(&lab.project.id, "Other").await;
    let (phone, mut link) = lab.phone().await;
    let (first, second) = (start(&mut link, &chat).await, start(&mut link, &chat).await);
    let foreign = start(&mut link, &other).await;

    let mut shown = Shown::default();
    does(&mut link, look(&chat, Some(&foreign))).await;
    shown.until(&mut link, |it| it.whole > 0).await;
    assert_eq!(shown.page.terminal_id, second, "not the newest of its own");
    does(&mut link, typing(&chat, &first, "echo before\r")).await;

    let mut shown = Shown::default();
    does(&mut link, look(&chat, None)).await;
    let before = shown.command(&mut link, "echo before", ended).await;
    assert_eq!(shown.page.terminal_id, first, "not the one used last");
    let sizes = [(57, 20), (140, 35)];
    for (cols, rows) in sizes {
        let resize = lab.window.call::<TerminalResize>(TerminalResizeParams {
            terminal_id: TerminalId(first.clone()),
            cols,
            rows,
        });
        resize.await.unwrap();
        let echo = format!("echo at-{cols}");
        does(&mut link, typing(&chat, &first, &format!("{echo}\r"))).await;
        let at = shown.command(&mut link, &echo, ended).await;
        assert_eq!(said(&at), [format!("at-{cols}")]);
    }
    let commands = shown.page.commands.clone();
    does(&mut link, Request::Look { at: None }).await;

    let mut lab = lab.restart().await;
    let mut phone = phone;
    phone.moved_to(&lab.code().await);
    let mut link = phone.link().await;
    let mut shown = Shown::default();
    does(&mut link, look(&chat, Some(&first))).await;
    shown.until(&mut link, |it| it.whole > 0).await;
    let kept = shown.command(&mut link, "echo before", ended).await;
    assert_eq!(kept, before);
    assert_eq!(shown.page.commands, commands);
    does(&mut link, typing(&chat, &first, "echo after\r")).await;
    let after = shown.command(&mut link, "echo after", ended).await;
    assert_eq!(said(&after), ["after"]);
    assert!(after.number > kept.number);

    let script = lab.folders.path().join("app").join("hello.cmd");
    std::fs::write(&script, "@echo hello from a file\r\n@exit /b 7\r\n").unwrap();
    let run = lab.window.call::<TerminalCreate>(TerminalCreateParams {
        session_id: chat.session_id.clone(),
        host: None,
        run: Some(script.to_str().unwrap().into()),
    });
    let ran = run.await.unwrap().id.0;
    let mut of_file = Shown::default();
    does(&mut link, look(&chat, Some(&ran))).await;
    let hello = of_file.command(&mut link, ".\\hello.cmd", ended).await;
    assert_eq!(said(&hello), ["hello from a file"]);
    assert_eq!(hello.exit_code, Some(7));
    does(&mut link, look(&chat, Some(&first))).await;
    shown.whole = 0;
    shown.until(&mut link, |it| it.whole > 0).await;

    let end = Request::EndTerminal {
        thread_id: chat.id.0.clone(),
        terminal_id: first,
    };
    does(&mut link, end).await;
    shown
        .until(&mut link, |it| it.page.terminal_id == ran)
        .await;
    lab.stop().await;
}

#[tokio::test]
async fn a_session_that_moves_away_takes_no_typing() {
    let mut lab = Lab::new().await;
    let chat = lab.window.new_chat(&lab.project.id, "Moves").await;
    let (_phone, mut link) = lab.phone().await;
    let id = start(&mut link, &chat).await;
    let core = lab.running.core.clone();
    let put = async |place: SessionPlace| {
        let session = chat.session_id.clone();
        let put = core.commit(move |db, _| sessions::set_place(db, &session, &place, 0));
        put.await.unwrap();
    };
    let device = "Laptop".to_owned();
    put(SessionPlace::Moving { device }).await;
    let new = Request::StartTerminal {
        thread_id: chat.id.0.clone(),
        cols: 80,
        rows: 24,
    };
    let end = Request::EndTerminal {
        thread_id: chat.id.0.clone(),
        terminal_id: id.clone(),
    };
    for request in [typing(&chat, &id, "echo no\r"), new, end] {
        let Reply::Failed { message, .. } = link.ask(request).await else {
            panic!("it was done in a session that moves");
        };
        assert_eq!(message, "This session is moving to Laptop.");
    }
    put(SessionPlace::Here).await;
    does(&mut link, typing(&chat, &id, "echo yes\r")).await;
    let mut shown = Shown::default();
    does(&mut link, look(&chat, None)).await;
    shown.command(&mut link, "echo yes", ended).await;
    assert_eq!(shown.page.commands.len(), 1, "it was typed all the same");
    lab.stop().await;
}
