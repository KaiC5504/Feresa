//! What the browser fetches by itself never passes the guard on a page's requests. A named pipe of
//! this computer stands in for the server.

use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::{AtomicUsize, Ordering};

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    ContextMenuRequestedEventHandler, SaveAsUIShowingEventHandler, ShowSaveAsUICompletedHandler,
};
use windows::core::Interface;
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_UNLIMITED_INSTANCES,
};

use super::*;

/// A file of a server that counts who opens it.
struct Pipe {
    name: String,
    opened: Arc<AtomicUsize>,
}

impl Pipe {
    fn new(kind: &str) -> Self {
        let name = format!("feresa-test-{}-{kind}", std::process::id());
        let path: Vec<u16> = std::ffi::OsString::from(format!(r"\\.\pipe\{name}"))
            .encode_wide()
            .chain([0])
            .collect();
        let opened = Arc::new(AtomicUsize::new(0));
        let count = opened.clone();
        let (ready, is_ready) = mpsc::channel();
        thread::spawn(move || {
            loop {
                // SAFETY: the path ends with a zero, and the handle is this loop's own.
                unsafe {
                    let pipe = CreateNamedPipeW(
                        path.as_ptr(),
                        PIPE_ACCESS_DUPLEX,
                        0,
                        PIPE_UNLIMITED_INSTANCES,
                        64,
                        64,
                        0,
                        std::ptr::null(),
                    );
                    assert_ne!(pipe, INVALID_HANDLE_VALUE);
                    let _ = ready.send(());
                    ConnectNamedPipe(pipe, std::ptr::null_mut());
                    count.fetch_add(1, Ordering::Relaxed);
                    DisconnectNamedPipe(pipe);
                    CloseHandle(pipe);
                }
            }
        });
        is_ready.recv().unwrap();
        Self { name, opened }
    }

    fn address(&self) -> String {
        format!("file://localhost/pipe/{}", self.name)
    }

    fn opened(&self) -> usize {
        self.opened.load(Ordering::Relaxed)
    }
}

/// Saves the page with everything in it, and tells how that ended.
fn save(real: &Real, page: &'static str, to: &Path) -> COREWEBVIEW2_SAVE_AS_UI_RESULT {
    let (answer, answered) = mpsc::channel();
    let to = HSTRING::from(to);
    real.on_main(move |pages| unsafe {
        let core = pages
            .core(page)
            .unwrap()
            .cast::<ICoreWebView2_25>()
            .unwrap();
        let showing = SaveAsUIShowingEventHandler::create(Box::new(move |_, args| {
            let args = args.unwrap();
            args.SetSuppressDefaultDialog(true)?;
            args.SetSaveAsFilePath(&to)?;
            args.SetAllowReplace(true)?;
            args.SetKind(COREWEBVIEW2_SAVE_AS_KIND_COMPLETE)
        }));
        let mut token = 0;
        core.add_SaveAsUIShowing(&showing, &mut token).unwrap();
        let again = core.clone();
        let done = ShowSaveAsUICompletedHandler::create(Box::new(move |_, result| {
            let _ = answer.send(result);
            again.remove_SaveAsUIShowing(token)
        }));
        core.ShowSaveAsUI(&done).unwrap();
    });
    let ended = answered.recv_timeout(Duration::from_secs(20)).unwrap();
    thread::sleep(Duration::from_secs(1));
    ended
}

/// The names in the menu of a right click there. It never shows.
fn menu(real: &Real, page: &'static str, at: (i32, i32)) -> Vec<String> {
    let (answer, answered) = mpsc::channel();
    real.on_main(move |pages| unsafe {
        let core = pages
            .core(page)
            .unwrap()
            .cast::<ICoreWebView2_11>()
            .unwrap();
        let asked = ContextMenuRequestedEventHandler::create(Box::new(move |_, args| {
            let args = args.unwrap();
            args.SetHandled(true)?;
            let items = args.MenuItems()?;
            let mut count = 0;
            items.Count(&mut count)?;
            let names = (0..count).map(|at| {
                let item = items.GetValueAtIndex(at).unwrap();
                text(|to| item.Name(to))
            });
            let _ = answer.send(names.collect::<Vec<_>>());
            Ok(())
        }));
        core.add_ContextMenuRequested(&asked, &mut 0).unwrap();
    });
    // Clicks go by what is on the screen, and a page is painted after it has loaded.
    for _ in 0..10 {
        for kind in ["mousePressed", "mouseReleased"] {
            let click =
                json!({ "type": kind, "x": at.0, "y": at.1, "button": "right", "clickCount": 1 });
            real.cdp(Some(page), "Input.dispatchMouseEvent", click)
                .unwrap();
        }
        if let Ok(names) = answered.recv_timeout(Duration::from_secs(1)) {
            return names;
        }
    }
    panic!("no menu came");
}

pub fn nothing_is_saved_from_a_server(real: &Real) {
    step("saving a local page fetches nothing from a server");
    let [picture, link, down, web] = ["picture", "link", "down", "web"].map(Pipe::new);
    let page = format!(
        "<!doctype html><title>saves</title><body style='margin:0'><img src='{}' style='display:block;width:100px;height:100px'>\
         <a href='{}' style='display:block;height:100px'>link</a><a id=down download=x href='{}'>down</a>",
        picture.address(),
        link.address(),
        down.address()
    );
    fs::write(real.site.join("saves.html"), page).unwrap();
    let out = real.site.join("out");
    fs::create_dir_all(&out).unwrap();
    real.open("saves", &real.file("saves.html"));
    let area = Rounded {
        x: 0.0,
        y: 100.0,
        width: 900.0,
        height: 600.0,
        radius: 0.0,
    };
    real.on_main(move |pages| pages.place(Some("saves".into()), Some(area)));
    let ended = save(real, "saves", &out.join("local.html"));
    assert_eq!(ended, COREWEBVIEW2_SAVE_AS_UI_RESULT_CANCELLED);
    let saves = |names: &[String]| names.iter().any(|name| name.starts_with("save"));
    for (at, other) in [
        ((50, 50), "copyImage"),
        ((20, 110), "copyLinkLocation"),
        ((500, 500), "print"),
    ] {
        let names = menu(real, "saves", at);
        assert!(
            names.iter().any(|name| name == other) && !saves(&names),
            "{names:?}"
        );
    }
    real.run("saves", "down.click(); 1", true);
    real.until("saves", "refused", |state| state["failed"] == true);
    real.close("saves");

    step("a web page can be saved, without the files it names");
    let borrows = real.web("127.0.0.1", &format!("/borrows?{}", web.address()));
    real.open("borrows", &borrows);
    real.on_main(move |pages| pages.place(Some("borrows".into()), Some(area)));
    assert!(saves(&menu(real, "borrows", (500, 500))));
    let ended = save(real, "borrows", &out.join("web.html"));
    assert_eq!(ended, COREWEBVIEW2_SAVE_AS_UI_RESULT_SUCCESS);
    real.close("borrows");
    for pipe in [&picture, &link, &down, &web] {
        assert_eq!(pipe.opened(), 0, "{}", pipe.name);
    }
    let _ = fs::File::open(format!(r"\\.\pipe\{}", web.name));
    real.wait("a pipe that is opened", || {
        (web.opened() == 1).then_some(())
    });
}
