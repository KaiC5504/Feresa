//! The browser in a real window, driven through its own commands. Run it by hand:
//! `$env:FERESA_NO_FOCUS=1; cargo test -p feresa-desktop pages_in_a_real_window -- --ignored --nocapture`
//! `$env:FERESA_STEP="files,window"` runs only those steps; `window` needs the page of `files`.

mod asks_and_downloads;
mod claude;
mod listener;
mod saves;
mod started;
mod strain;
mod tools;

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tauri::Url;
use tauri::async_runtime;
use tauri::{AppHandle, Listener, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};
use webview2_com::DevToolsProtocolEventReceivedEventHandler;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardState, SetKeyboardState};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PWSTR};

use super::area::Rounded;
use super::cookies::{self, Kept};
use super::pages::{self, Pages};
use super::view::text;
use super::*;

const GREEN: [u8; 3] = [10, 200, 30];
const RED: [u8; 3] = [200, 20, 20];

/// A command that is never answered fails the test where it was asked.
#[track_caller]
pub fn block_on<T: Send + 'static>(command: impl Future<Output = T> + Send + 'static) -> T {
    let (answer, answered) = mpsc::channel();
    async_runtime::spawn(async move {
        let _ = answer.send(command.await);
    });
    answered
        .recv_timeout(Duration::from_secs(20))
        .expect("the command was not answered")
}

pub struct Real {
    pub app: AppHandle,
    told: Arc<Mutex<Vec<(&'static str, Value)>>>,
    site: PathBuf,
    port: u16,
}

impl Real {
    fn wait<T>(&self, what: &str, mut there: impl FnMut() -> Option<T>) -> T {
        let until = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(found) = there() {
                return found;
            }
            if Instant::now() > until {
                let told = self.told.lock().unwrap().clone();
                let last: Vec<_> = told.iter().rev().take(6).collect();
                panic!("waited in vain for {what}; told last {last:?}");
            }
            thread::sleep(Duration::from_millis(30));
        }
    }

    #[track_caller]
    pub fn on_main<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Pages) -> T + Send + 'static,
    ) -> T {
        let app = self.app.clone();
        block_on(ask(&app, move |pages, reply| reply.send(f(pages)))).unwrap()
    }

    #[track_caller]
    pub fn cdp(
        &self,
        page: Option<&str>,
        method: &'static str,
        params: Value,
    ) -> Result<Value, String> {
        let page = page.map(str::to_string);
        let app = self.app.clone();
        block_on(async move {
            ask(&app, move |pages, reply| {
                let core = match &page {
                    Some(id) => pages.core(id),
                    None => pages.keeper(),
                };
                if let Some(core) = core {
                    cdp::call(&core, method, params, move |answer| reply.send(answer));
                }
            })
            .await
        })
        .and_then(|answer| answer)
    }

    /// What dies of it never answers.
    pub fn crash(&self, page: Option<&'static str>, method: &'static str) {
        self.on_main(move |pages| {
            let core = page.map_or_else(|| pages.keeper(), |id| pages.core(id));
            cdp::call(&core.unwrap(), method, json!({}), |_| ());
        });
    }

    #[track_caller]
    pub fn run(&self, page: &str, script: &str, clicked: bool) -> Value {
        let ask = json!({ "expression": script, "returnByValue": true, "awaitPromise": true, "userGesture": clicked });
        let answer = self.cdp(Some(page), "Runtime.evaluate", ask).unwrap();
        assert!(answer["exceptionDetails"].is_null(), "{script}: {answer}");
        answer["result"]["value"].clone()
    }

    pub fn told(&self, event: &str) -> Vec<Value> {
        let told = self.told.lock().unwrap();
        let of = told.iter().filter(|(name, _)| *name == event);
        of.map(|(_, payload)| payload.clone()).collect()
    }

    fn state(&self, page: &str) -> Value {
        let states = self.told(STATE_EVENT);
        let last = states.into_iter().rfind(|state| state["id"] == page);
        last.unwrap_or_default()
    }

    fn until(&self, page: &str, what: &str, is: impl Fn(&Value) -> bool) -> Value {
        self.wait(&format!("{page} {what}"), || {
            Some(self.state(page)).filter(|state| is(state))
        })
    }

    #[track_caller]
    pub fn open(&self, page: &str, address: &str) -> Value {
        block_on(browser_open(
            self.app.clone(),
            page.into(),
            address.into(),
            None,
        ))
        .unwrap();
        self.until(page, "loaded", |state| {
            state["loading"] == false && state["url"] == address
        })
    }

    fn notice(&self, text: &str) {
        self.wait(text, || {
            let notices = self.told(NOTICE_EVENT);
            notices.iter().any(|told| told == text).then_some(())
        });
    }

    pub fn place(&self, page: Option<&str>, area: Rounded) {
        browser_place(self.app.clone(), page.map(Into::into), Some(area.into()));
        self.on_main(|_| ());
    }

    pub fn file(&self, name: &str) -> String {
        Url::from_file_path(self.site.join(name)).unwrap().into()
    }

    pub fn web(&self, host: &str, path: &str) -> String {
        format!("http://{host}:{}{path}", self.port)
    }

    #[track_caller]
    fn cookies(&self) -> Vec<Value> {
        let mut all = self.cdp(None, "Network.getAllCookies", json!({})).unwrap();
        let mut list = std::mem::take(all["cookies"].as_array_mut().unwrap());
        list.sort_by_key(|cookie| cookie["name"].to_string());
        list
    }

    fn browser_process(&self) -> u32 {
        self.on_main(|pages| {
            let mut process = 0;
            unsafe { pages.keeper().unwrap().BrowserProcessId(&mut process) }.unwrap();
            process
        })
    }

    /// Ends the browser as an exit does, and waits until all its processes are gone.
    fn end_browser(&self, saving: bool) {
        if saving {
            block_on(browser_settle(self.app.clone())).unwrap();
        }
        let process = self.browser_process();
        let others = started::below(process);
        self.app.run_on_main_thread(pages::shut).unwrap();
        assert!(crate::update::wait_for_exit(
            process,
            Duration::from_secs(15)
        ));
        started::end(&others, Duration::from_secs(5));
        self.told.lock().unwrap().clear();
    }

    /// As a crash does it, with nothing saved.
    fn kill_browser(&self) {
        let process = self.browser_process();
        let others = started::below(process);
        strain::kill(process);
        assert!(crate::update::wait_for_exit(
            process,
            Duration::from_secs(15)
        ));
        started::end(&others, Duration::from_secs(5));
    }

    fn act(&self, page: &str, action: PageAction) {
        browser_act(self.app.clone(), page.into(), action);
    }

    fn close(&self, page: &str) {
        browser_close(self.app.clone(), page.into());
    }

    fn window(&self) -> HWND {
        HWND(
            self.app
                .get_webview_window("main")
                .unwrap()
                .hwnd()
                .unwrap()
                .0,
        )
    }

    /// The window's own pixels, whatever covers it on the screen. Points are in CSS pixels.
    fn colours(&self, points: &[(f64, f64)]) -> Vec<[u8; 3]> {
        let window = self.window();
        let scale = self
            .app
            .get_webview_window("main")
            .unwrap()
            .scale_factor()
            .unwrap();
        unsafe {
            let mut at = windows::Win32::Foundation::RECT::default();
            GetClientRect(window, &mut at).unwrap();
            let (width, height) = (at.right, at.bottom);
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, width, height);
            let before = SelectObject(dc, bitmap.into());
            let client_with_children = PRINT_WINDOW_FLAGS(3);
            // Windows refuses now and then; the picture is black then, and is asked for again.
            let _ = PrintWindow(window, dc, client_with_children);
            let colours = points.iter().map(|(x, y)| {
                let edge = |at: f64, end: i32| ((at * scale) as i32).clamp(0, end - 1);
                let colour = GetPixel(dc, edge(*x, width), edge(*y, height)).0;
                [colour as u8, (colour >> 8) as u8, (colour >> 16) as u8]
            });
            let colours = colours.collect();
            SelectObject(dc, before);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
            colours
        }
    }
}

pub fn step(name: &str) {
    println!("- {name}");
}

fn serve() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            thread::spawn(move || answer(stream, port));
        }
    });
    port
}

fn answer(mut stream: std::net::TcpStream, port: u16) {
    let mut asked = [0u8; 8192];
    let read = stream.read(&mut asked).unwrap_or(0);
    let asked = String::from_utf8_lossy(&asked[..read]).to_string();
    let path = asked.split(' ').nth(1).unwrap_or("/").to_string();
    let sent = asked.lines().find_map(|line| line.strip_prefix("Cookie: "));
    let far = "Expires=Fri, 31 Dec 2027 00:00:00 GMT";
    let (cookies, body) = match path.as_str() {
        "/sign-in" => (
            vec![
                "a-session=1; Path=/".to_string(),
                "b-lasting=2; Path=/; ".to_string() + far,
                "c-hidden=3; HttpOnly; SameSite=Strict".into(),
                "d-domain=4; Domain=feresa-test.localhost; SameSite=Lax".into(),
                "e-deep=5; Path=/deep/er; Domain=feresa-test.localhost; ".to_string() + far,
            ],
            format!("<iframe src='http://localhost:{port}/framed'></iframe>"),
        ),
        "/framed" => (
            vec!["f-partitioned=6; Secure; SameSite=None; Partitioned".into()],
            "framed".into(),
        ),
        "/secure" => (
            vec!["g-secure=7; Secure; SameSite=Lax".into(), "h-secure-lasting=8; Secure; ".to_string() + far],
            "secure".into(),
        ),
        "/late" => (vec!["z-late=9".into()], "late".into()),
        "/echo" => (vec![], sent.unwrap_or("none").to_string()),
        "/form" => (vec![], "<form action='/sent'><input id=field name=a value=old></form><textarea id=area></textarea>".into()),
        "/form-elsewhere" => (vec![], format!("<iframe id=frame style='width:300px;height:200px' src='http://localhost:{port}/form-focused'></iframe>")),
        "/form-focused" => (vec![], "<input id=field autofocus>".into()),
        "/texts" => (vec![], format!("<title>/texts</title><meta charset=utf-8><p>Stra<b>ße</b> Café</p><input value=filled><div id=host></div>\
            <iframe src='http://localhost:{port}/framed'></iframe><script>const hidden = 'only in a script';\
            host.attachShadow({{ mode: 'open' }}).textContent = 'shadowed'</script>")),
        "/sandboxed" => (vec![], format!("<iframe src='http://localhost:{port}/framed'></iframe>")),
        "/nosy" => (vec![], "<title>/nosy</title><script>scrollTo = () => { document.title = 'saw it' }</script><div style='height:5000px'>".into()),
        path if path.starts_with("/borrows?") => (vec![], format!("<title>borrows</title><body style='margin:0'><img src='{}' style='display:block;width:100px;height:100px'>", &path[9..])),
        "/shop" => (vec![], claude::SHOP.into()),
        "/long" => (vec![], "<p>word</p><div style='height:5000px'>a word, words</div>".into()),
        _ => (vec![], format!("<title>{path}</title>word")),
    };
    let cookies: String = cookies
        .iter()
        .map(|cookie| format!("Set-Cookie: {cookie}\r\n"))
        .collect();
    let kind = match path.as_str() {
        "/download" => "application/octet-stream",
        "/sandboxed" => "text/html\r\nContent-Security-Policy: sandbox allow-scripts",
        _ => "text/html",
    };
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\n{cookies}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

fn write_site(site: &Path) {
    fs::create_dir_all(site).unwrap();
    let page = |colour: [u8; 3], body: &str| {
        let [r, g, b] = colour;
        format!(
            "<!doctype html><title>Local</title><link rel=stylesheet href=style.css><body style='margin:0;background:rgb({r},{g},{b})'>{body}"
        )
    };
    fs::write(site.join("local page #1.html"), page(RED, "")).unwrap();
    fs::write(site.join("style.css"), "body{--from-file:yes}").unwrap();
    fs::write(site.join("real.js"), "document.title='a shortcut ran'").unwrap();
    let hostile = "<script src=shortcut.lnk></script><iframe src=shortcut-page.lnk></iframe>\
        <script src=real.js></script>\
        <img src='//feresa-made-up.invalid/share/a.png'><iframe src='file://feresa-made-up.invalid/share/b.html'></iframe>\
        <script src='file://localhost/share/c.js'></script>";
    fs::write(site.join("hostile.html"), page(RED, hostile)).unwrap();
    let make = format!(
        "$shell = New-Object -ComObject WScript.Shell; foreach ($pair in @(('shortcut','real.js'),('shortcut-page','local page #1.html'))) {{ \
         $link = $shell.CreateShortcut('{0}\\' + $pair[0] + '.lnk'); $link.TargetPath = '{0}\\' + $pair[1]; $link.Save() }}",
        site.display()
    );
    let made = Command::new("powershell")
        .args(["-NoProfile", "-Command", &make])
        .status();
    assert!(made.unwrap().success() && site.join("shortcut.lnk").exists());
}

#[test]
#[ignore = "opens a real window; run by hand with FERESA_NO_FOCUS=1"]
fn pages_in_a_real_window() {
    let (_scratch, kept) = in_a_real_window(every_step);
    step("a cookie set just before the exit is on the disk");
    let names = cookies::load(&kept.sessions).unwrap();
    assert_eq!(names.len(), 1);
}

/// Runs `steps` beside the window's own thread, on scratch folders.
pub fn in_a_real_window(
    steps: impl FnOnce(&Real, &Path) + Send + 'static,
) -> (tempfile::TempDir, Kept) {
    assert!(crate::no_focus(), "set FERESA_NO_FOCUS=1");
    let scratch = tempfile::tempdir().unwrap();
    let _started = started::Started::from_here_on();
    let (data, backups) = (scratch.path().join("data"), scratch.path().join("backups"));
    // SAFETY: this test runs alone, before it starts any thread.
    unsafe {
        std::env::set_var("FERESA_DATA_DIR", &data);
        std::env::set_var("FERESA_BACKUP_DIR", &backups);
    }
    let site = scratch.path().join("site");
    write_site(&site);
    let port = serve();

    let app = tauri::Builder::default()
        .any_thread()
        .on_window_event(|_, event| match event {
            tauri::WindowEvent::Resized(_) => window_changed(),
            tauri::WindowEvent::Moved(_) => window_moved(),
            _ => {}
        })
        .build(tauri::generate_context!())
        .unwrap();
    WebviewWindowBuilder::new(
        &app,
        "main",
        WebviewUrl::External("about:blank".parse().unwrap()),
    )
    .title("Feresa browser test")
    .inner_size(900.0, 700.0)
    // Off the owner's screen.
    .position(-20_000.0, 100.0)
    .focused(false)
    // Else Windows brings it to the front when the owner closes the window in front.
    .focusable(false)
    .data_directory(data.join("webview"))
    .build()
    .unwrap();

    let told = Arc::new(Mutex::new(Vec::new()));
    for event in [
        STATE_EVENT,
        OPENED_EVENT,
        CLOSED_EVENT,
        KEY_EVENT,
        PRESSED_EVENT,
        NOTICE_EVENT,
        ASK_EVENT,
        ASK_GONE_EVENT,
        DOWNLOAD_EVENT,
        PICTURE_EVENT,
        TOOL_EVENT,
    ] {
        let told = told.clone();
        app.listen_any(event, move |payload| {
            let payload = serde_json::from_str(payload.payload()).unwrap();
            told.lock().unwrap().push((event, payload));
        });
    }
    let real = Real {
        app: app.handle().clone(),
        told,
        site,
        port,
    };
    let folder = data.join("browser");
    let steps = thread::spawn(move || {
        let app = real.app.clone();
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| steps(&real, &folder)));
        app.exit(0);
        done
    });
    app.run_return(|_, event| match event {
        RunEvent::ExitRequested { api, code, .. } if waits_before_exit(code.unwrap_or(0)) => {
            api.prevent_exit();
        }
        RunEvent::Exit => shut(),
        _ => {}
    });
    if let Err(panic) = steps.join().unwrap() {
        std::panic::resume_unwind(panic);
    }
    (scratch, Kept::new(&data, &backups))
}

/// A name for `FERESA_STEP` and what it runs.
type Step = (&'static str, fn(&Real));

fn every_step(real: &Real, folder: &Path) {
    let front = unsafe { GetForegroundWindow() }.0 as usize;
    let [r, g, b] = GREEN;
    let interface = real.app.get_webview_window("main").unwrap();
    thread::sleep(Duration::from_secs(1));
    interface
        .eval(format!(
            "document.documentElement.style.background='rgb({r},{g},{b})'"
        ))
        .unwrap();
    assert!(!folder.exists(), "no browser folder before the first page");

    let only = std::env::var("FERESA_STEP").unwrap_or_default();
    let steps: &[&[Step]] = &[
        &[
            ("files", local_files),
            ("window", in_the_window),
            ("saves", saves::nothing_is_saved_from_a_server),
            ("opened", new_windows),
            ("keys", keys_and_presses),
            ("holds", what_an_update_waits_for),
            ("zoom", zoom_find_and_scroll),
            ("claude", claude::works_in_pages),
            ("tools", tools::beside_a_page),
        ],
        &strain::STEPS,
        &[("sign-ins", sign_ins_last), ("dies", pages_that_die)],
    ];
    let listener = listener::Listener::new();
    for (name, run) in steps.iter().copied().flatten() {
        if only.is_empty() || only.split(',').any(|one| one == *name) {
            listener.step(name);
            run(real);
        }
    }
    let loud = listener.stop();
    if !loud.is_empty() {
        // Any program makes the same ones, so only a step that has one each time is to blame.
        println!("Windows made a sound in {loud:?}: run that step alone");
    }

    step("nothing took the front from the program the owner was in");
    let now = unsafe { GetForegroundWindow() };
    assert_ne!(now, real.window());
    if now.0 as usize != front {
        println!("  (another program came to the front by itself meanwhile)");
    }

    block_on(browser_clear_cookies(real.app.clone(), None)).unwrap();
    real.open("late", &real.web("localhost", "/late"));
}

fn local_files(real: &Real) {
    step("a local file opens with its own files");
    let started = Instant::now();
    let state = real.open("local", &real.file("local page #1.html"));
    println!("  the first page took {:?}", started.elapsed());
    assert_eq!(state["title"], "Local");
    let style = "getComputedStyle(document.body).getPropertyValue('--from-file')";
    assert_eq!(real.run("local", style, false), "yes");
    let bridges = "[typeof ipc, typeof __TAURI_INTERNALS__, typeof __TAURI__].join()";
    assert_eq!(
        real.run("local", bridges, false),
        "undefined,undefined,undefined"
    );

    step("a page cannot load a shortcut or anything from a server");
    let answers = Arc::new(Mutex::new(Vec::<(String, i64)>::new()));
    real.open("hostile", "about:blank");
    let heard = answers.clone();
    real.on_main(move |pages| {
        let core = pages.core("hostile").unwrap();
        let handler =
            DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                let told =
                    text(|to: *mut PWSTR| unsafe { args.unwrap().ParameterObjectAsJson(to) });
                let told: Value = serde_json::from_str(&told).unwrap();
                let response = &told["response"];
                heard.lock().unwrap().push((
                    response["url"].as_str().unwrap().into(),
                    response["status"].as_i64().unwrap(),
                ));
                Ok(())
            }));
        unsafe {
            core.GetDevToolsProtocolEventReceiver(&HSTRING::from("Network.responseReceived"))
                .unwrap()
                .add_DevToolsProtocolEventReceived(&handler, &mut 0)
                .unwrap();
        }
    });
    real.cdp(Some("hostile"), "Network.enable", json!({}))
        .unwrap();
    let state = real.open("hostile", &real.file("hostile.html"));
    assert_eq!(state["title"], "a shortcut ran", "real.js itself may load");
    real.wait("an answer for every file", || {
        (answers.lock().unwrap().len() >= 8).then_some(())
    });
    for (url, status) in answers.lock().unwrap().iter() {
        println!("  {status} {}", url.rsplit('/').next().unwrap());
        let refused = url.ends_with(".lnk") || !url.starts_with("file:///");
        assert_eq!(*status == 403, refused, "{url}");
    }

    step("a shortcut or a server's file does not open as the page itself");
    let shortcut = real.file("shortcut-page.lnk");
    block_on(browser_go(
        real.app.clone(),
        "hostile".into(),
        shortcut.clone(),
    ))
    .unwrap();
    real.until("hostile", "refused", |state| {
        state["url"] == *shortcut && state["failed"] == true && state["title"] == ""
    });
    let typed = r"\\feresa-made-up.invalid\share\a.lnk";
    block_on(browser_go(real.app.clone(), "hostile".into(), typed.into())).unwrap();
    real.until("hostile", "refused on a server", |state| {
        state["url"] == "file://feresa-made-up.invalid/share/a.lnk"
            && state["failed"] == true
            && state["title"] == ""
    });

    step("an address that does not answer has failed, until the page shows another");
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead = format!("http://127.0.0.1:{}/", closed.local_addr().unwrap().port());
    drop(closed);
    let state = real.open("fails", &dead);
    assert_eq!(
        (&state["failed"], &state["title"]),
        (&true.into(), &"".into())
    );
    let state = real.open("fails", &real.web("localhost", "/works"));
    assert!(state.get("failed").is_none() && state["title"] == "/works");
    real.run("fails", "location.href = '/download'; 1", true);
    thread::sleep(Duration::from_millis(500));
    let state = real.state("fails");
    assert!(state.get("failed").is_none() && state["loading"] == false);
    assert_eq!(state["url"], *real.web("localhost", "/works"));
    browser_close(real.app.clone(), "fails".into());

    step("a remembered address on a server stays blank and says so");
    let remembered = "file://feresa-made-up.invalid/share/a.html";
    let state = real.open("remembered", remembered);
    assert_eq!(
        (&state["title"], &state["failed"]),
        (&"".into(), &true.into())
    );
    real.notice(
        "This page is on the server feresa-made-up.invalid. Press Enter in its address to open it.",
    );
    assert_eq!(
        real.run("remembered", "location.href", false),
        "about:blank"
    );
    browser_act(real.app.clone(), "remembered".into(), PageAction::Reload);
    thread::sleep(Duration::from_millis(300));
    assert_eq!(
        real.run("remembered", "location.href", false),
        "about:blank"
    );
    for refused in [
        "javascript:alert(1)",
        "data:text/html,x",
        "vscode:x",
        "no address",
    ] {
        let opened = block_on(browser_open(
            real.app.clone(),
            "never".into(),
            refused.into(),
            None,
        ));
        assert!(opened.is_err(), "{refused}");
    }
    for page in ["hostile", "remembered"] {
        browser_close(real.app.clone(), page.into());
    }
}

fn in_the_window(real: &Real) {
    let page_area = Rounded {
        x: 0.0,
        y: 100.0,
        width: 900.0,
        height: 600.0,
        radius: 14.0,
    };
    step("a page lies in its area, with round bottom corners");
    real.place(Some("local"), page_area);
    let expect = |what: &str, points: &[((f64, f64), [u8; 3])]| {
        let at: Vec<_> = points.iter().map(|(at, _)| *at).collect();
        let wanted: Vec<_> = points.iter().map(|(_, colour)| *colour).collect();
        real.wait(what, || (real.colours(&at) == wanted).then_some(()));
    };
    let whole = [
        ((450.0, 98.0), GREEN),
        ((1.0, 101.0), RED),
        ((450.0, 400.0), RED),
        ((450.0, 699.0), RED),
        ((0.5, 699.0), GREEN),
        ((899.0, 699.0), GREEN),
        ((20.0, 690.0), RED),
    ];
    expect("the page in its area", &whole);

    step("a hole shows the interface, and closes again");
    let menu = Rounded {
        x: 300.0,
        y: 60.0,
        width: 220.0,
        height: 200.0,
        radius: 10.0,
    };
    browser_holes(real.app.clone(), vec![menu]);
    expect(
        "the hole",
        &[
            ((400.0, 150.0), GREEN),
            ((302.0, 102.0), GREEN),
            ((300.5, 259.0), RED),
            ((290.0, 150.0), RED),
            ((400.0, 270.0), RED),
            ((0.5, 699.0), GREEN),
        ],
    );
    browser_holes(real.app.clone(), vec![]);
    expect("the whole page again", &whole);

    step("a picture of the page in front, and none of another");
    real.open("behind", &real.web("localhost", "/behind"));
    let still = |page: &str| block_on(browser_still(real.app.clone(), page.into())).unwrap();
    let started = Instant::now();
    let picture = still("local").unwrap();
    println!("  {} KB in {:?}", picture.len() / 1024, started.elapsed());
    assert!(picture.starts_with("data:image/jpeg;base64,/9j/"));
    assert_eq!(still("behind"), None);
    assert_eq!(still("no such page"), None);

    step("the page follows the window before the interface has measured it");
    let interface = real.app.get_webview_window("main").unwrap();
    interface
        .set_size(tauri::LogicalSize::new(1000.0, 760.0))
        .unwrap();
    expect(
        "the page in the larger window",
        &[
            ((995.0, 101.0), RED),
            ((500.0, 758.0), RED),
            ((999.5, 759.5), GREEN),
        ],
    );
    interface
        .set_size(tauri::LogicalSize::new(900.0, 700.0))
        .unwrap();
    expect("the page in the smaller window", &whole);

    step("hiding every page shows the interface, and placing without an area uses the last one");
    browser_place(real.app.clone(), None, None);
    expect("no page", &[((450.0, 400.0), GREEN)]);
    browser_place(real.app.clone(), Some("local".into()), None);
    expect("the page back", &whole);

    step("focus does not bring Feresa to the front");
    assert_ne!(unsafe { GetForegroundWindow() }, real.window());
    for page in [Some("local".to_string()), None] {
        browser_focus(real.app.clone(), page);
        thread::sleep(Duration::from_millis(400));
        assert_ne!(unsafe { GetForegroundWindow() }, real.window());
    }
}

fn new_windows(real: &Real) {
    step("a pop-up opens as a page and keeps its opener");
    let opener = real.web("localhost", "/opener");
    real.open("opener", &opener);
    real.run(
        "opener",
        "window.popup = open('/popup', 'x', 'width=300,height=300'); 1",
        true,
    );
    let opened = real.wait("the pop-up", || real.told(OPENED_EVENT).pop());
    assert_eq!(
        (&opened["opener"], &opened["behind"]),
        (&"opener".into(), &false.into())
    );
    assert_eq!(
        opened["url"], "about:blank",
        "its opener can still write there"
    );
    let popup = opened["id"].as_str().unwrap().to_string();
    let state = real.until(&popup, "loaded", |state| {
        state["title"] == "/popup" && state["loading"] == false
    });
    assert_eq!(state["url"], *real.web("localhost", "/popup"));
    assert_eq!(state["holds"], "popup");
    assert_eq!(real.run(&popup, "opener.document.title", false), "/opener");
    assert_eq!(real.run("opener", "popup.document.title", false), "/popup");

    step("one that never loads is told too, and is let go when its opener closes");
    real.open("brief", &real.web("localhost", "/brief"));
    let before = real.told(OPENED_EVENT).len();
    real.run("brief", "open(''); 1", true);
    let opened = real.wait("the empty pop-up", || {
        real.told(OPENED_EVENT).get(before).cloned()
    });
    let empty = opened["id"].as_str().unwrap().to_string();
    real.until(&empty, "held", |state| state["holds"] == "popup");
    browser_close(real.app.clone(), "brief".into());
    real.until(&empty, "let go", |state| state.get("holds").is_none());
    browser_close(real.app.clone(), empty);

    step("a page that closes itself says so, and one closed by the interface does not");
    real.run(&popup, "setTimeout(() => close(), 50); 1", true);
    real.wait("the pop-up closing", || {
        real.told(CLOSED_EVENT).pop().filter(|id| *id == *popup)
    });
    real.open("closed", &real.web("localhost", "/closed"));
    browser_close(real.app.clone(), "closed".into());

    step("a window without a click is refused");
    let count = real.told(OPENED_EVENT).len();
    real.run(
        "opener",
        "for (let i = 0; i < 20; i++) open('/unasked' + i); 1",
        false,
    );
    real.notice("localhost tried to open a page.");
    thread::sleep(Duration::from_millis(500));
    assert_eq!(real.told(OPENED_EVENT).len(), count);
    assert_eq!(real.told(CLOSED_EVENT).len(), 1);
    let notices = real.told(NOTICE_EVENT);
    let tried = notices
        .iter()
        .filter(|told| told.as_str().unwrap().contains("tried to open"));
    assert_eq!(tried.count(), 1, "one notice for all of them");

    step("a program's address in a new window leaves no empty page");
    real.run("opener", "open('vscode:nothing'); 1", true);
    thread::sleep(Duration::from_millis(500));
    assert_eq!(real.told(OPENED_EVENT).len(), count);
}

unsafe extern "system" fn each(window: HWND, found: LPARAM) -> BOOL {
    let mut class = [0u16; 64];
    let length = unsafe { GetClassNameW(window, &mut class) } as usize;
    let style = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) } as u32;
    let found = unsafe { &mut *(found.0 as *mut Vec<(String, isize, u32)>) };
    found.push((
        String::from_utf16_lossy(&class[..length]),
        window.0 as isize,
        style,
    ));
    true.into()
}

/// The page's own window and the class, handle and extended style of each inside it.
fn windows_of(real: &Real, page: &str) -> (isize, Vec<(String, isize, u32)>) {
    let core = page.to_string();
    let container = real.on_main(move |pages| pages.window_of(&core).unwrap().0 as isize);
    let mut found = Vec::new();
    unsafe {
        let _ = EnumChildWindows(
            Some(HWND(container as _)),
            Some(each),
            LPARAM(&raw mut found as isize),
        );
    }
    (container, found)
}

/// The one that takes the page's keys and clicks.
fn input_window(inside: &[(String, isize, u32)]) -> isize {
    let mut all = inside.iter();
    all.find(|(class, ..)| class == "Chrome_WidgetWin_1")
        .unwrap()
        .1
}

fn keys_and_presses(real: &Real) {
    step("Feresa's keys reach it once, and the page's stay with the page");
    real.open("keys", &real.web("localhost", "/keys"));
    let (container, inside) = windows_of(real, "keys");
    let page = input_window(&inside);
    // Ctrl is held only in this program's own view of the keyboard, not on the owner's.
    let press = move |keys: Vec<(usize, isize)>| {
        let mut state = [0u8; 256];
        unsafe {
            GetKeyboardState(&mut state).unwrap();
            state[0x11] = 0x80;
            SetKeyboardState(&state).unwrap();
            for (key, how) in keys {
                PostMessageW(Some(HWND(page as _)), WM_KEYDOWN, WPARAM(key), LPARAM(how)).unwrap();
            }
        }
    };
    let (t, r, repeated) = (0x0014_0001, 0x0013_0001, 0x4000_0000);
    real.on_main(move |_| {
        press(vec![
            (0x54, t),
            (0x54, t | repeated),
            (0x54, t | repeated),
            (0x52, r),
        ])
    });
    let key = real.wait("the key", || real.told(KEY_EVENT).pop());
    assert_eq!(
        key,
        json!({ "page": "keys", "code": "KeyT", "ctrl": true, "shift": false, "alt": false })
    );
    thread::sleep(Duration::from_millis(300));
    assert_eq!(real.told(KEY_EVENT).len(), 1);
    real.on_main(|_| unsafe {
        let mut state = [0u8; 256];
        GetKeyboardState(&mut state).unwrap();
        state[0x11] = 0;
        SetKeyboardState(&state).unwrap();
    });

    step("a click in a page is told, and a middle click opens behind");
    for (class, _, style) in inside
        .iter()
        .filter(|(class, ..)| class.starts_with("Chrome_"))
    {
        assert_eq!(
            style & WS_EX_NOPARENTNOTIFY.0,
            0,
            "{class} keeps its clicks to itself"
        );
    }
    let click = move |button: u32| {
        unsafe {
            SendMessageW(
                HWND(container as _),
                WM_PARENTNOTIFY,
                Some(WPARAM(button as usize)),
                None,
            )
        };
    };
    real.on_main(move |_| click(WM_MBUTTONDOWN));
    real.wait("the click", || real.told(PRESSED_EVENT).pop());
    let before = real.told(OPENED_EVENT).len();
    real.run("keys", "open('/behind'); 1", true);
    let opened = real.wait("the page behind", || {
        real.told(OPENED_EVENT).get(before).cloned()
    });
    assert_eq!(opened["behind"], true);
    real.on_main(move |_| click(WM_LBUTTONDOWN));
    real.run("keys", "open('/in-front'); 1", true);
    let opened = real.wait("the page in front", || {
        real.told(OPENED_EVENT).get(before + 1).cloned()
    });
    assert_eq!(opened["behind"], false);
}

fn what_an_update_waits_for(real: &Real) {
    step("typed text holds an update until it is sent, also in a frame of another site");
    let typed = |page: &str, script: &str| {
        real.run(page, script, true);
        real.cdp(Some(page), "Input.insertText", json!({ "text": "typed" }))
            .unwrap();
    };
    real.open("form", &real.web("127.0.0.1", "/form"));
    real.place(
        Some("form"),
        Rounded {
            x: 0.0,
            y: 100.0,
            width: 900.0,
            height: 600.0,
            radius: 14.0,
        },
    );
    real.run("form", "field.value = 'by a script'; 1", false);
    thread::sleep(Duration::from_millis(2500));
    assert!(
        real.state("form").get("holds").is_none(),
        "a script's text does not hold it"
    );
    typed("form", "field.focus(); 1");
    real.until("form", "typed", |state| state["holds"] == "typed");
    real.run("form", "field.form.requestSubmit(); 1", false);
    real.until("form", "sent", |state| {
        state.get("holds").is_none() && state["loading"] == false
    });
    real.open("form", &real.web("127.0.0.1", "/form"));
    typed("form", "area.focus(); 1");
    real.until("form", "typed in the area", |state| {
        state["holds"] == "typed"
    });
    real.run("form", "area.value = ''; 1", false);
    real.until("form", "emptied by the page", |state| {
        state.get("holds").is_none()
    });

    real.open("form", &real.web("127.0.0.1", "/form-elsewhere"));
    // Clicks go by what is on the screen, and the frame is painted after the page has loaded.
    thread::sleep(Duration::from_millis(500));
    let click =
        |kind: &str| json!({ "type": kind, "x": 60, "y": 30, "button": "left", "clickCount": 1 });
    for kind in ["mousePressed", "mouseReleased"] {
        real.cdp(Some("form"), "Input.dispatchMouseEvent", click(kind))
            .unwrap();
    }
    real.cdp(Some("form"), "Input.insertText", json!({ "text": "typed" }))
        .unwrap();
    real.until("form", "typed in the frame", |state| {
        state["holds"] == "typed"
    });
    assert_eq!(
        real.run(
            "form",
            "Object.keys(globalThis).includes('feresa') || 'feresa' in globalThis",
            false
        ),
        false
    );

    step("a playing video holds it too, and comes before typed text");
    let video = "const canvas = document.createElement('canvas'); canvas.getContext('2d').fillRect(0, 0, 9, 9);
        window.video = document.createElement('video'); video.muted = true; video.srcObject = canvas.captureStream(5);
        document.body.append(video); video.play(); setInterval(() => canvas.getContext('2d').fillRect(0, 0, 9, 9), 50); 1";
    real.run("form", video, true);
    real.until("form", "playing", |state| state["holds"] == "playing");
    real.run("form", "video.pause(); 1", false);
    real.until("form", "paused", |state| state["holds"] == "typed");

    step("a page fills the window when it asks to");
    let ask = "addEventListener('mouseup', () => document.documentElement.requestFullscreen(), { once: true }); 1";
    real.run("form", ask, false);
    // WebView2 grants it only for a click on the window, not for a gesture the developer tools say
    // there was. A posted one leaves the owner's mouse alone.
    let page = input_window(&windows_of(real, "form").1);
    let at = LPARAM(400 << 16 | 400);
    for (message, buttons) in [(WM_MOUSEMOVE, 0), (WM_LBUTTONDOWN, 1), (WM_LBUTTONUP, 0)] {
        unsafe { PostMessageW(Some(HWND(page as _)), message, WPARAM(buttons), at).unwrap() };
    }
    real.until("form", "in full screen", |state| {
        state["full_screen"] == true
    });
    real.run("form", "document.exitFullscreen(); 1", false);
    real.until("form", "out of full screen", |state| {
        state["full_screen"] == false
    });
    browser_close(real.app.clone(), "form".into());
}

fn zoom_find_and_scroll(real: &Real) {
    step("zoom is the site's: in its other pages, after a load, and not elsewhere");
    let act = |page: &str, action| browser_act(real.app.clone(), page.into(), action);
    let zoom = |page: &str, zoom: f64| {
        real.until(page, &format!("at {zoom}"), |state| {
            state["zoom"] == zoom && state["loading"] == false
        });
    };
    real.open("long", &real.web("127.0.0.1", "/long"));
    real.open("same", &real.web("127.0.0.1", "/same"));
    act("long", PageAction::ZoomIn);
    act("long", PageAction::ZoomIn);
    zoom("long", 1.25);
    zoom("same", 1.25);
    real.open("same", &real.web("localhost", "/other"));
    zoom("same", 1.0);
    act("same", PageAction::Back);
    real.until("same", "back", |state| state["can_go_forward"] == true);
    zoom("same", 1.25);
    act("same", PageAction::HardReload);
    zoom("same", 1.25);
    act("long", PageAction::ZoomReset);
    zoom("same", 1.0);

    step("find counts, steps and wraps");
    let find = |text: &str, back| {
        let found = block_on(browser_find(
            real.app.clone(),
            "long".into(),
            text.into(),
            back,
        ))
        .unwrap();
        (found.at, found.of)
    };
    real.place(
        Some("long"),
        Rounded {
            x: 0.0,
            y: 100.0,
            width: 900.0,
            height: 600.0,
            radius: 14.0,
        },
    );
    let started = Instant::now();
    assert_eq!(find("word", false), (1, 3));
    println!("  the first match took {:?}", started.elapsed());
    assert_eq!(
        [
            find("word", false),
            find("word", false),
            find("word", false)
        ],
        [(2, 3), (3, 3), (1, 3)]
    );
    assert_eq!(find("word", true), (3, 3));
    assert_eq!(find("words", false), (1, 1));
    let started = Instant::now();
    assert_eq!(find("words", false), (1, 1));
    println!("  a step onto the only match took {:?}", started.elapsed());
    assert_eq!(find("nowhere", false), (0, 0));
    assert_eq!(find("", false), (0, 0));
    browser_end_find(real.app.clone(), "long".into());

    step("a page comes back where it was scrolled to");
    let nosy = real.web("127.0.0.1", "/nosy");
    block_on(browser_open(
        real.app.clone(),
        "scrolled".into(),
        nosy,
        Some(1200.0),
    ))
    .unwrap();
    real.wait("the scrolled page", || {
        let down = block_on(browser_settle(real.app.clone())).unwrap();
        (down["scrolled"] == 1200.0 && down["long"] == 0.0).then_some(())
    });
    assert_eq!(
        real.state("scrolled")["title"],
        "/nosy",
        "unseen by the page"
    );

    step("a page that is still loading keeps the place it was given");
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://127.0.0.1:{}/", silent.local_addr().unwrap().port());
    block_on(browser_open(
        real.app.clone(),
        "slow".into(),
        address,
        Some(700.0),
    ))
    .unwrap();
    let down = block_on(browser_settle(real.app.clone())).unwrap();
    assert_eq!(down["slow"], 700.0);
    browser_close(real.app.clone(), "slow".into());
}

fn sign_ins_last(real: &Real) {
    let data = feresa_shell::places::data_dir();
    let (folder, kept) = (
        data.join("browser"),
        Kept::new(&data, &feresa_shell::places::backup_dir(&data)),
    );
    let site = "www.feresa-test.localhost";
    let sign_in = || {
        real.open("site", &real.web(site, "/sign-in"));
        real.open("secure", &real.web("localhost", "/secure"));
    };
    let names = |cookies: &[Value]| -> Vec<String> {
        let first = |cookie: &Value| cookie["name"].as_str().unwrap()[..1].to_string();
        cookies.iter().map(first).collect()
    };
    step("a sign-in is on the disk within 5 seconds");
    sign_in();
    real.wait("the framed cookie", || {
        (real.cookies().len() == 8).then_some(())
    });
    let made = Instant::now();
    real.wait("the saved sign-ins", || {
        cookies::load(&kept.sessions)
            .ok()
            .filter(|saved| saved.len() == 5)
    });
    println!("  after {:?}", made.elapsed());
    assert!(made.elapsed() < Duration::from_secs(5));
    let before = real.cookies();
    println!("  {}", names(&before).join(" "));

    step("without its file only those with an end date outlive the browser");
    real.end_browser(true);
    let away = kept.sessions.with_extension("away");
    fs::rename(&kept.sessions, &away).unwrap();
    real.open("blank", "about:blank");
    assert_eq!(names(&real.cookies()), ["b", "e", "h"]);
    real.end_browser(false);
    fs::rename(&away, &kept.sessions).unwrap();

    step("a page is known while the browser starts, and one closed by then never opens");
    let long = real.web("127.0.0.1", "/long");
    real.on_main(move |pages| {
        for id in ["early", "closed-early"] {
            let reply = Reply::new(async_runtime::channel(1).0);
            pages.open(id.into(), long.parse().unwrap(), false, Some(500.0), reply);
        }
        pages.close("closed-early");
    });
    let down = block_on(browser_settle(real.app.clone())).unwrap();
    assert_eq!((down["early"], down.len()), (500.0, 1));
    real.until("early", "loaded", |state| state["loading"] == false);
    let down = block_on(browser_settle(real.app.clone())).unwrap();
    assert_eq!((down["early"], down.len()), (500.0, 1));
    browser_close(real.app.clone(), "early".into());

    step("with it every kind comes back the same");
    real.open("blank", "about:blank");
    assert_eq!(real.cookies(), before);
    real.open("echo", &real.web("localhost", "/echo"));
    let sent = real.run("echo", "document.body.innerText", false);
    println!("  sent to localhost: {sent}");
    assert!(
        sent.as_str().unwrap().contains("g-secure=7")
            && !sent.as_str().unwrap().contains("a-session")
    );
    assert!(
        !real
            .told(NOTICE_EVENT)
            .iter()
            .any(|told| told.as_str().unwrap().contains("sign"))
    );

    step("with the browser folder gone they come from the second copy");
    fs::remove_file(&kept.copy).unwrap();
    real.end_browser(true);
    real.open("blank", "about:blank");
    real.wait("the second copy", || {
        cookies::load(&kept.copy)
            .ok()
            .filter(|saved| saved.len() == 8)
    });
    real.end_browser(true);
    fs::remove_dir_all(&folder).unwrap();
    real.open("blank", "about:blank");
    real.notice("Your sign-ins were put back from their backup.");
    assert_eq!(real.cookies(), before);

    step("a browser that dies before it has written them gets them from there again");
    let restoring = cookies::restoring(&kept.copy);
    assert!(restoring.exists());
    real.kill_browser();
    for file in [&kept.sessions, &folder.join("EBWebView")] {
        let _ = fs::remove_file(file);
        let _ = fs::remove_dir_all(file);
    }
    real.open("blank", "about:blank");
    assert_eq!(real.cookies(), before);
    assert_eq!(cookies::load(&kept.copy).unwrap().len(), 8);
    real.on_main(|pages| pages.sign_ins.written_after = Duration::ZERO);
    real.wait("the end of it", || (!restoring.exists()).then_some(()));

    step("a damaged file is set aside and told once");
    real.end_browser(true);
    fs::write(&kept.sessions, "damaged").unwrap();
    real.open("blank", "about:blank");
    real.notice("Some sites may ask you to sign in again.");
    assert_eq!(names(&real.cookies()), ["b", "e", "h"]);
    assert_eq!(
        fs::read(cookies::aside(&kept.sessions)).unwrap(),
        b"damaged"
    );
    sign_in();
    real.wait("the cookies again", || {
        (real.cookies().len() == 8).then_some(())
    });

    step("clearing a site takes all it is sent, at any path, and leaves the rest");
    block_on(browser_clear_cookies(
        real.app.clone(),
        Some(real.web(site, "")),
    ))
    .unwrap();
    assert_eq!(names(&real.cookies()), ["f", "g", "h"]);
    assert_eq!(cookies::load(&kept.sessions).unwrap().len(), 2);
    assert_eq!(cookies::load(&kept.copy).unwrap().len(), 3);
    assert!(!cookies::aside(&kept.sessions).exists());
    block_on(browser_clear_cookies(
        real.app.clone(),
        Some("http://localhost".into()),
    ))
    .unwrap();
    assert_eq!(names(&real.cookies()), [""; 0]);
    let unreadable = browser_clear_cookies(real.app.clone(), Some("no address".into()));
    assert!(block_on(unreadable).is_err());

    step("clearing a site says so when one that has no name stays, and leaves the other sites'");
    sign_in();
    real.open("sandboxed", &real.web("localhost", "/sandboxed"));
    real.wait("the nameless one", || {
        (real.cookies().len() == 9).then_some(())
    });
    let of_the_other = |all: Vec<Value>| -> Vec<Value> {
        let is_its = |cookie: &Value| cookie["domain"].as_str().unwrap().contains("feresa-test");
        all.into_iter().filter(is_its).collect()
    };
    let others = of_the_other(real.cookies());
    let host = Some("http://localhost".into());
    block_on(browser_clear_cookies(real.app.clone(), host)).unwrap();
    real.notice("Cleared. One embedded page keeps a cookie of this site until the browser closes.");
    let mut left = real.cookies();
    let nameless = left
        .iter()
        .position(|cookie| cookie["partitionKeyOpaque"] == true);
    left.remove(nameless.unwrap());
    assert_eq!((others.len(), left), (5, others));
    block_on(browser_clear_cookies(real.app.clone(), None)).unwrap();

    step("clearing while the browser starts from the second copy clears that too");
    sign_in();
    real.end_browser(true);
    real.open("blank", "about:blank");
    real.wait("the second copy again", || {
        cookies::load(&kept.copy)
            .ok()
            .filter(|saved| saved.len() == 8)
    });
    real.end_browser(true);
    fs::remove_dir_all(&folder).unwrap();
    let cleared = ask(&real.app, |pages, reply| {
        let nobody = Reply::new(async_runtime::channel(1).0);
        let blank = "about:blank".parse().unwrap();
        pages.open("blank".into(), blank, false, None, nobody);
        pages.clear_cookies(None, reply);
    });
    block_on(cleared).unwrap().unwrap();
    assert_eq!(names(&real.cookies()), [""; 0]);
    assert!(!kept.sessions.exists() && !kept.copy.exists());

    step("clearing every site empties the browser and deletes both files");
    sign_in();
    real.wait("the cookies once more", || {
        (real.cookies().len() == 8).then_some(())
    });
    block_on(browser_clear_cookies(real.app.clone(), None)).unwrap();
    assert_eq!(names(&real.cookies()), [""; 0]);
    assert!(!kept.sessions.exists() && !kept.copy.exists());

    step("what is signed in after that has a second copy again soon");
    sign_in();
    real.wait("the second copy after clearing", || {
        cookies::load(&kept.copy)
            .ok()
            .filter(|saved| !saved.is_empty())
    });
}

fn pages_that_die(real: &Real) {
    let act = |page: &str, action| browser_act(real.app.clone(), page.into(), action);
    let address = real.web("localhost", "/dies");
    step("a page whose process dies is gone, and reload brings it back");
    real.open("dies", &address);
    real.crash(Some("dies"), "Page.crash");
    let state = real.until("dies", "gone", |state| state["gone"] == true);
    assert_eq!(state["url"], *address);
    act("dies", PageAction::Reload);
    real.until("dies", "back", |state| {
        state["gone"] == false && state["loading"] == false && state["title"] == "/dies"
    });
    assert_eq!(real.run("dies", "document.title", false), "/dies");

    step("the sign-ins are still read after the hidden page's process died");
    real.crash(None, "Page.crash");
    thread::sleep(Duration::from_millis(500));
    real.cookies();

    step("a page that hangs is gone, Feresa keeps answering, and reload brings it back");
    real.place(
        Some("dies"),
        Rounded {
            x: 0.0,
            y: 100.0,
            width: 900.0,
            height: 600.0,
            radius: 14.0,
        },
    );
    real.run("dies", "setTimeout(() => { for (;;); }, 50); 1", false);
    thread::sleep(Duration::from_millis(200));
    real.on_main(|pages| {
        let click =
            json!({ "type": "mousePressed", "x": 60, "y": 30, "button": "left", "clickCount": 1 });
        cdp::call(
            &pages.core("dies").unwrap(),
            "Input.dispatchMouseEvent",
            click,
            |_| (),
        );
    });
    let started = Instant::now();
    assert_eq!(
        block_on(browser_still(real.app.clone(), "dies".into())),
        Ok(None)
    );
    println!(
        "  a picture of it is given up after {:?}",
        started.elapsed()
    );
    let started = Instant::now();
    block_on(browser_settle(real.app.clone())).unwrap();
    println!("  settling with it took {:?}", started.elapsed());
    real.until("dies", "hanging", |state| state["gone"] == true);
    act("dies", PageAction::Reload);
    real.until("dies", "back again", |state| {
        state["gone"] == false && state["loading"] == false && state["title"] == "/dies"
    });
    assert_eq!(real.run("dies", "document.title", false), "/dies");

    step("when the browser itself dies every page is gone, and reload brings one back");
    real.crash(None, "Browser.crash");
    let state = real.until("dies", "gone with the browser", |state| {
        state["gone"] == true
    });
    assert_eq!(state["url"], *address);
    act("dies", PageAction::Reload);
    real.until("dies", "back in a new browser", |state| {
        state["gone"] == false && state["loading"] == false && state["title"] == "/dies"
    });
    assert_eq!(real.run("dies", "document.title", false), "/dies");
}
