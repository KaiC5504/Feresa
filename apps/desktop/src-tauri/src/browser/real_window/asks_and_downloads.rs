//! What pages ask for, and downloads, against a server of the test's own. Run it by hand:
//! `$env:FERESA_NO_FOCUS=1; cargo test -p feresa-desktop asks_and_downloads -- --ignored --nocapture`

use std::io::BufRead;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use super::*;
use crate::browser::downloads::names;
use crate::browser::shell;

/// Large enough for the fast downloader, and at `PACE` slow enough to be caught in the middle.
const BIG: usize = 24_000_000;
const WORK: &str = ".feresa-downloads";
const PART: usize = 60_000;
const AREA: Rounded = Rounded {
    x: 0.0,
    y: 100.0,
    width: 900.0,
    height: 600.0,
    radius: 14.0,
};

/// Milliseconds between two parts on one connection.
static PACE: AtomicU64 = AtomicU64::new(30);

type Asked = (String, Vec<String>);

struct Server {
    port: u16,
    /// The first line and the headers of every request.
    asked: Arc<Mutex<Vec<Asked>>>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = Arc::new(Mutex::new(Vec::new()));
        // Windows tries the longer address of `localhost` first, for two seconds when nobody is there.
        let longer = TcpListener::bind(("::1", port)).ok();
        for listener in [Some(listener), longer].into_iter().flatten() {
            let log = asked.clone();
            thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let log = log.clone();
                    thread::spawn(move || serve_one(stream, &log));
                }
            });
        }
        Self { port, asked }
    }

    /// By number: Windows takes a name without a dot for the owner's own network and leaves off the
    /// mark of the web.
    fn at(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// The same server by a name that is another site, and that Windows trusts.
    fn near(&self, path: &str) -> String {
        format!("http://localhost:{}{path}", self.port)
    }

    fn times_asked(&self, path: &str) -> usize {
        let all = self.asked.lock().unwrap();
        let is_its = |(first, _): &&Asked| first.split(' ').nth(1) == Some(path);
        all.iter().filter(is_its).count()
    }
}

fn whole(name: &str) -> Vec<u8> {
    let salt = name.bytes().map(u32::from).sum::<u32>();
    let byte = |at: u32| (at.wrapping_add(salt).wrapping_mul(2_654_435_761) >> 24) as u8;
    (0..BIG as u32).map(byte).collect()
}

/// Counts the connections that send something of `/few`.
struct Sending;

impl Sending {
    fn now() -> (Self, usize) {
        (Self, FEW.fetch_add(1, Ordering::SeqCst) + 1)
    }
}

impl Drop for Sending {
    fn drop(&mut self) {
        FEW.fetch_sub(1, Ordering::SeqCst);
    }
}

static FEW: AtomicUsize = AtomicUsize::new(0);

fn serve_one(mut stream: std::net::TcpStream, log: &Mutex<Vec<Asked>>) -> Option<()> {
    let mut lines = std::io::BufReader::new(stream.try_clone().ok()?).lines();
    let first = lines.next()?.ok()?;
    let headers: Vec<String> = lines
        .map_while(Result::ok)
        .take_while(|line| !line.is_empty())
        .collect();
    log.lock().unwrap().push((first.clone(), headers.clone()));
    let header = |name: &str| {
        let found = headers.iter().find_map(|line| {
            let (of, value) = line.split_once(':')?;
            of.eq_ignore_ascii_case(name)
                .then(|| value.trim().to_string())
        });
        found.unwrap_or_default()
    };
    let path = first.split(' ').nth(1)?.to_string();
    let name = path.split('?').next()?.rsplit('/').next()?.to_string();
    let mut say = |status: &str, more: &str, body: &str| {
        let length = body.len();
        write!(
            stream,
            "HTTP/1.1 {status}\r\n{more}Content-Length: {length}\r\nConnection: close\r\n\r\n{body}"
        )
        .ok()
    };
    if path.starts_with("/page") || path == "/favicon.ico" {
        let more = "Content-Type: text/html\r\nSet-Cookie: signed=in; SameSite=Strict\r\n";
        return say("200 OK", more, "<title>page</title><body style='margin:0'>");
    }
    if let Some(to) = path.strip_prefix("/sent-on") {
        return say("302 Found", &format!("Location: {to}?signature=1\r\n"), "");
    }
    if let Some(to) = path.strip_prefix("/elsewhere") {
        let host = header("Host").replace("localhost", "127.0.0.1");
        return say("302 Found", &format!("Location: http://{host}{to}\r\n"), "");
    }
    if path.starts_with("/private") && !header("Cookie").contains("signed=in") {
        return say("403 Forbidden", "", "");
    }
    let sending = path.starts_with("/few").then(Sending::now);
    if sending.as_ref().is_some_and(|(_, now)| *now > 2) {
        return say("503 Service Unavailable", "Retry-After: 30\r\n", "");
    }
    if name.ends_with(".exe") {
        // Windows has never seen these bytes, so it does not know the program.
        let body = format!("MZ{name}{:?}", std::time::SystemTime::now());
        let length = body.len();
        let length = match path.starts_with("/unsized") {
            true => String::new(),
            false => format!("Content-Length: {length}\r\n"),
        };
        let more = "Content-Type: application/octet-stream\r\nContent-Disposition: attachment";
        let head = format!("HTTP/1.1 200 OK\r\n{more}\r\n{length}Connection: close\r\n\r\n");
        return stream.write_all((head + &body).as_bytes()).ok();
    }
    let mut body = whole(&name);
    if path.starts_with("/small") {
        body.truncate(5000);
    }
    let size = body.len();
    let range = header("Range");
    let range = range
        .strip_prefix("bytes=")
        .and_then(|range| range.split_once('-'));
    let takes_parts = !path.starts_with("/whole-only");
    let (status, parts, body) = match range.filter(|_| takes_parts) {
        Some((from, to)) => {
            let from: usize = from.parse().ok()?;
            let to = to.parse().unwrap_or(size - 1).min(size - 1);
            let parts =
                format!("Accept-Ranges: bytes\r\nContent-Range: bytes {from}-{to}/{size}\r\n");
            ("206 Partial Content", parts, &body[from..=to])
        }
        None if takes_parts => ("200 OK", "Accept-Ranges: bytes\r\n".into(), &body[..]),
        None => ("200 OK", String::new(), &body[..]),
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"{name}\"\r\nETag: \"{name}\"\r\n{parts}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .ok()?;
    let mut parts = body.chunks(PART);
    stream.write_all(parts.next()?).ok()?;
    for part in parts {
        thread::sleep(Duration::from_millis(PACE.load(Ordering::Relaxed)));
        stream.write_all(part).ok()?;
    }
    Some(())
}

impl Real {
    fn browser_process(&self) -> Option<u32> {
        self.on_main(|pages| {
            let mut process = 0;
            unsafe { pages.keeper()?.BrowserProcessId(&mut process) }.ok()?;
            Some(process)
        })
    }

    /// The last word on a download, by the name of its file.
    fn download(&self, name: &str) -> Option<Value> {
        let name = format!("\\{name}");
        let all = self.told(DOWNLOAD_EVENT).into_iter();
        all.rev()
            .find(|it| it["path"].as_str().unwrap().ends_with(&name))
    }

    #[track_caller]
    fn until_download(&self, name: &str, what: &str, is: impl Fn(&Value) -> bool) -> Value {
        self.wait(&format!("{name} {what}"), || {
            self.download(name).filter(&is)
        })
    }

    #[track_caller]
    fn until_state(&self, name: &str, state: &str) -> Value {
        self.until_download(name, state, |it| it["state"] == state)
    }

    #[track_caller]
    fn until_taken(&self, name: &str) -> Value {
        self.until_download(name, "taken over", |it| it["resumes"] == true)
    }

    #[track_caller]
    fn act_on(&self, download: &Value, action: DownloadAction) -> Result<(), String> {
        let id = download["id"].as_str().unwrap().to_string();
        block_on(browser_download_act(self.app.clone(), id, action))
    }

    #[track_caller]
    fn listed(&self) -> Vec<Value> {
        let all = block_on(browser_downloads(self.app.clone())).unwrap();
        let all = all.iter().map(|it| serde_json::to_value(it).unwrap());
        all.collect()
    }

    /// The ask after the first `before`.
    #[track_caller]
    fn asked(&self, before: usize) -> Value {
        self.wait("an ask", || self.told(ASK_EVENT).get(before).cloned())
    }

    #[track_caller]
    fn answer(&self, ask: &Value, allow: bool) {
        let id = ask["id"].as_u64().unwrap();
        block_on(browser_answer(self.app.clone(), id, allow));
    }

    #[track_caller]
    fn ask_gone(&self, ask: &Value) {
        self.wait("the ask to go", || {
            self.told(ASK_GONE_EVENT).contains(&ask["id"]).then_some(())
        });
    }

    /// A click as the mouse makes one, on a link over the page's corner.
    #[track_caller]
    fn click_link(&self, page: &str, href: &str, more: &str) {
        let link = format!(
            "document.querySelector('#link')?.remove(); document.body.insertAdjacentHTML('beforeend', \
             `<a id=link href='{href}' {more} style='position:fixed;left:0;top:0;width:200px;height:200px'>x</a>`); \
             new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(1))))"
        );
        self.run(page, &link, false);
        for kind in ["mousePressed", "mouseReleased"] {
            let event =
                json!({ "type": kind, "x": 50, "y": 50, "button": "left", "clickCount": 1 });
            self.cdp(Some(page), "Input.dispatchMouseEvent", event)
                .unwrap();
        }
    }

    #[track_caller]
    fn send_form(&self, page: &str, to: &str) {
        let form = format!(
            "document.body.insertAdjacentHTML('beforeend', `<form method=post action='{to}'><input name=a></form>`); \
             document.forms[document.forms.length - 1].submit(); 1"
        );
        self.run(page, &form, true);
    }

    #[track_caller]
    fn permissions(&self, site: &str) -> Vec<Value> {
        let all = block_on(browser_permissions(self.app.clone(), site.into())).unwrap();
        let all = all.iter().map(|it| serde_json::to_value(it).unwrap());
        let mut all: Vec<Value> = all.collect();
        all.sort_by_key(|it| it["permission"].to_string());
        all
    }

    fn close(&self, page: &str) {
        block_on(browser_close(self.app.clone(), page.into()));
    }

    #[track_caller]
    fn until_files(&self, down: &Path, wanted: &[&str]) {
        self.wait(&format!("only {wanted:?} in the folder"), || {
            let names = fs::read_dir(down).unwrap().flatten();
            let names = names.map(|it| it.file_name().into_string().unwrap());
            let mut names: Vec<String> = names.collect();
            names.sort();
            (names == wanted).then_some(())
        });
    }
}

/// Ends the test's browser before its folder goes, also when a step fails: one that finds its folder
/// gone puts a message box on the screen.
struct EndsBrowser<'a>(&'a Real);

impl Drop for EndsBrowser<'_> {
    fn drop(&mut self) {
        let Some(process) = self.0.browser_process() else {
            return;
        };
        let _ = self.0.app.run_on_main_thread(pages::shut);
        if !crate::update::wait_for_exit(process, Duration::from_secs(10)) {
            end_process(process);
        }
    }
}

/// Without the crash report that `Browser.crash` causes.
fn end_process(process: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};

    // SAFETY: a null handle is checked before use, and closed once.
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, 0, process);
        if !handle.is_null() {
            TerminateProcess(handle, 1);
            CloseHandle(handle);
        }
    }
    crate::update::wait_for_exit(process, Duration::from_secs(10));
}

#[test]
#[ignore = "opens a real window; run by hand with FERESA_NO_FOCUS=1"]
fn asks_and_downloads_in_a_real_window() {
    let _ = in_a_real_window(|real, folder, _| {
        let _ends = EndsBrowser(real);
        let server = Server::start();
        let down = crate::downloads_dir();
        assert!(down.starts_with(folder.parent().unwrap()));
        step("listing downloads and decisions starts no browser");
        assert_eq!(real.listed(), [] as [Value; 0]);
        assert_eq!(real.permissions(&server.at("")), [] as [Value; 0]);
        assert!(!folder.exists());

        permissions(real, &server);
        programs(real, &server);
        kept_by_webview2(real, &server, &down);
        taken_over(real, &server, &down);
        left_with_webview2(real, &server, &down);
        held(real, &server, &down);
        ends(real, &server, &down);
    });
}

fn permissions(real: &Real, server: &Server) {
    let (page, site) = (server.at("/page"), server.at(""));
    let ask_for = |what: &str| {
        let ask = match what {
            "notifications" => "Notification.requestPermission()",
            "clipboard" => "navigator.clipboard.readText().then(() => 'read')",
            _ => {
                "new Promise((done, no) => navigator.geolocation.getCurrentPosition(done, (it) => no({ name: it.code })))"
            }
        };
        let ask = format!(
            "window.got = ''; {ask}.then((it) => window.got = it, (it) => window.got = it.name); 1"
        );
        real.run("p", &ask, true);
    };
    let got = |wanted: Value| {
        real.wait(&format!("the page to get {wanted}"), || {
            (real.run("p", "window.got", false) == wanted).then_some(())
        });
    };
    let decided =
        |permission: &str, allowed: bool| json!({ "permission": permission, "allowed": allowed });
    real.open("p", &page);
    real.place(Some("p"), AREA);

    step("a page waits for the owner, and gets only what he allowed");
    ask_for("notifications");
    let ask = real.asked(0);
    assert_eq!(
        ask,
        json!({ "id": 1, "page": "p", "kind": "permission", "site": site, "permission": "notifications" })
    );
    let so_far = real.run("p", "window.got + Notification.permission", false);
    assert_ne!(so_far, "granted");
    assert_eq!(real.permissions(&site), [] as [Value; 0]);
    real.answer(&ask, true);
    got("granted".into());
    assert_eq!(real.permissions(&page), [decided("notifications", true)]);

    step("a no is kept, and the list of the site can change both");
    // The clipboard is only for the page the owner is in, and the test never takes the front.
    let focused = json!({ "enabled": true });
    real.cdp(Some("p"), "Emulation.setFocusEmulationEnabled", focused)
        .unwrap();
    ask_for("clipboard");
    real.answer(&real.asked(1), false);
    got("NotAllowedError".into());
    ask_for("clipboard");
    got("NotAllowedError".into());
    assert_eq!(
        real.permissions(&site),
        [decided("clipboard", false), decided("notifications", true)]
    );
    let set = |site: &str, permission, allowed| {
        let app = real.app.clone();
        block_on(browser_set_permission(
            app,
            site.into(),
            permission,
            allowed,
        ))
    };
    set(&site, Permission::Notifications, Some(false)).unwrap();
    set(&site, Permission::Clipboard, None).unwrap();
    assert_eq!(real.permissions(&site), [decided("notifications", false)]);
    ask_for("notifications");
    got("denied".into());
    assert_eq!(real.told(ASK_EVENT).len(), 2);
    assert!(set("file://", Permission::Camera, Some(true)).is_err());

    step("an ask ends with its page, and an answer that comes too late does nothing");
    ask_for("location");
    let ask = real.asked(2);
    real.open("p", &server.at("/page-2"));
    real.ask_gone(&ask);
    real.answer(&ask, true);
    ask_for("location");
    let ask = real.asked(3);
    real.close("p");
    real.ask_gone(&ask);
    real.answer(&ask, true);
    assert_eq!(real.permissions(&site), [decided("notifications", false)]);

    step("an answer for a file is for that page only");
    for at in 0..2 {
        real.open("p", &real.file("local page #1.html"));
        ask_for("location");
        let ask = real.asked(4 + at);
        assert_eq!(
            (&ask["site"], &ask["permission"]),
            (&"file://".into(), &"location".into())
        );
        real.answer(&ask, false);
        got(1.into());
        real.close("p");
    }
}

fn programs(real: &Real, server: &Server) {
    step("another program starts only after a yes, and once");
    let mail = "mailto:someone@example.com?subject=a%20b";
    real.open("p", &server.at("/page"));
    real.place(Some("p"), AREA);
    let mut before = real.told(ASK_EVENT).len();
    let mut click = |href: &str, more: &str, allow: bool| {
        real.click_link("p", href, more);
        let ask = real.asked(before);
        before += 1;
        assert_eq!(
            (&ask["kind"], &ask["site"]),
            (&"program".into(), &server.at("").into())
        );
        assert_eq!(shell::take(), []);
        real.answer(&ask, allow);
        thread::sleep(Duration::from_millis(300));
        ask["scheme"].clone()
    };
    assert_eq!(click(mail, "", false), "mailto");
    assert_eq!(shell::take(), []);
    assert_eq!(click(mail, "", true), "mailto");
    assert_eq!(shell::take(), [("open", mail.into())]);
    let opened = real.told(OPENED_EVENT).len();
    let odd = "made-up-scheme:x\" y";
    assert_eq!(click(odd, "target=_blank", true), "made-up-scheme");
    assert_eq!(shell::take(), [("open", "made-up-scheme:x%22%20y".into())]);

    step("a link that would hand a file to the mail app is refused");
    real.click_link("p", "mailto:a@example.com?attach=C:/x.txt", "");
    real.notice("This link has parts Feresa will not pass on.");
    assert_eq!(real.told(ASK_EVENT).len(), before);
    assert_eq!(real.told(OPENED_EVENT).len(), opened);
    real.close("p");
}

fn kept_by_webview2(real: &Real, server: &Server, down: &Path) {
    real.open("p", &server.at("/page"));
    real.place(Some("p"), AREA);

    step("a small file is WebView2's, and never takes another's name");
    fs::create_dir_all(down).unwrap();
    fs::write(down.join("a.zip"), "the owner's").unwrap();
    real.click_link("p", "/small/a.zip", "");
    let done = real.until_state("a (1).zip", "done");
    assert_eq!(
        (&done["page"], &done["received"]),
        (&"p".into(), &5000.into())
    );
    let got = down.join("a (1).zip");
    assert_eq!(fs::read(&got).unwrap(), whole("a.zip")[..5000]);
    assert_eq!(fs::read(down.join("a.zip")).unwrap(), b"the owner's");
    let mark = fs::read_to_string(down.join("a (1).zip:Zone.Identifier")).unwrap();
    assert!(mark.contains("ZoneId=3"), "{mark}");
    assert_eq!(server.times_asked("/small/a.zip"), 1);
    real.until_files(down, &["a (1).zip", "a.zip"]);

    step("a finished one opens and shows through Windows, an unknown one does not");
    let path = done["path"].as_str().unwrap().to_string();
    real.act_on(&done, DownloadAction::Open).unwrap();
    real.act_on(&done, DownloadAction::Show).unwrap();
    assert_eq!(shell::take(), [("open", path.clone()), ("show", path)]);
    let made_up = json!({ "id": "made-up" });
    assert!(real.act_on(&made_up, DownloadAction::Open).is_err());

    step("what a form made is not asked for twice, and holds an update");
    real.send_form("p", "/posted/form.zip");
    let running = real.until_download("form.zip", "running", |it| {
        it["received"].as_u64() > Some(1_000_000)
    });
    assert!(running["resumes"].is_null() && running["total"] == BIG);
    assert!(running["speed"].is_u64());
    real.until("p", "holding", |it| it["holds"] == "downloading");

    step("WebView2's own can pause, go on and be cancelled, and leaves nothing");
    assert!(real.act_on(&running, DownloadAction::Open).is_err());
    real.act_on(&running, DownloadAction::Pause).unwrap();
    real.until_state("form.zip", "paused");
    assert_eq!(real.listed().len(), 1);
    assert_eq!(real.state("p")["holds"], "downloading");
    real.act_on(&running, DownloadAction::Resume).unwrap();
    real.until_state("form.zip", "running");
    real.act_on(&running, DownloadAction::Cancel).unwrap();
    real.until_state("form.zip", "cancelled");
    real.until("p", "holding nothing", |it| it["holds"].is_null());
    real.until_files(down, &["a (1).zip", "a.zip"]);
    assert_eq!(server.times_asked("/posted/form.zip"), 1);
    assert_eq!(shell::take(), []);

    step("a server without parts leaves it with WebView2, also when its page closes");
    PACE.store(8, Ordering::Relaxed);
    real.click_link("p", "/whole-only/b.zip", "");
    real.until_download("b.zip", "running", |it| {
        it["received"].as_u64() > Some(1_000_000)
    });
    real.close("p");
    real.until_state("b.zip", "done");
    assert_eq!(fs::read(down.join("b.zip")).unwrap(), whole("b.zip"));
    real.wait("its window to go", || {
        (real.on_main(|pages| pages.windows_kept()) == 0).then_some(())
    });
}

fn taken_over(real: &Real, server: &Server, down: &Path) {
    PACE.store(60, Ordering::Relaxed);
    real.open("p", &server.at("/page"));
    real.place(Some("p"), AREA);

    step("the fast one takes over: one download, one id, one file");
    real.click_link("p", "/sent-on/private/c.zip", "");
    let taken = real.until_taken("c.zip");
    let done = real.until_state("c.zip", "done");
    assert_eq!(fs::read(down.join("c.zip")).unwrap(), whole("c.zip"));
    let mut its = real.told(DOWNLOAD_EVENT);
    its.retain(|it| it["path"] == done["path"]);
    assert!(its.iter().all(|it| it["id"] == done["id"]));
    let received: Vec<u64> = its
        .iter()
        .map(|it| it["received"].as_u64().unwrap())
        .collect();
    assert!(received.is_sorted(), "{received:?}");
    assert_eq!(its.iter().filter(|it| it["state"] == "done").count(), 1);
    assert_eq!(taken["url"], server.at("/private/c.zip?signature=1"));
    assert!(server.times_asked("/sent-on/private/c.zip") > 1);
    let mark = fs::read_to_string(down.join("c.zip:Zone.Identifier")).unwrap();
    assert!(mark.contains("ZoneId=3"), "{mark}");

    step("it pauses, goes on without its page and is whole");
    real.click_link("p", "/get/d.zip", "");
    let running = real.until_taken("d.zip");
    real.until("p", "holding", |it| it["holds"] == "downloading");
    real.act_on(&running, DownloadAction::Pause).unwrap();
    let paused = real.until_state("d.zip", "paused");
    assert!(paused["resumes"] == true && paused["speed"].is_null());
    real.until("p", "holding nothing", |it| it["holds"].is_null());
    real.close("p");
    real.act_on(&running, DownloadAction::Resume).unwrap();
    assert_eq!(real.until_state("d.zip", "done")["id"], running["id"]);
    assert_eq!(fs::read(down.join("d.zip")).unwrap(), whole("d.zip"));

    step("a cancelled one leaves nothing");
    real.open("p", &server.at("/page"));
    real.place(Some("p"), AREA);
    real.click_link("p", "/get/e.zip", "");
    let running = real.until_taken("e.zip");
    real.act_on(&running, DownloadAction::Cancel).unwrap();
    real.until_state("e.zip", "cancelled");
    real.wait("its files to go", || {
        (!names::has_parts(&down.join("e.zip"))).then_some(())
    });
    assert!(!down.join("e.zip").exists());
    assert_eq!(real.listed(), [] as [Value; 0]);
}

fn mark_of(file: &Path) -> String {
    let mut stream = file.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    fs::read_to_string(stream).unwrap_or_default()
}

fn left_with_webview2(real: &Real, server: &Server, down: &Path) {
    step("a file is marked by the address that sent it, whoever downloads it");
    real.click_link("p", &server.near("/elsewhere/small/k.zip"), "");
    real.until_state("k.zip", "done");
    println!("WebView2's own mark: {:?}", mark_of(&down.join("k.zip")));
    real.click_link("p", &server.near("/elsewhere/get/l.zip"), "");
    real.until_taken("l.zip");
    real.until_state("l.zip", "done");
    let mark = mark_of(&down.join("l.zip"));
    assert!(mark.contains("ZoneId=3"), "{mark}");

    step("a server that allows two connections is never slower than with WebView2 alone");
    PACE.store(15, Ordering::Relaxed);
    // Side by side, for a busy computer makes both slower.
    real.click_link("p", "/whole-only/m.zip", "");
    real.click_link("p", "/few/n.zip", "");
    let begun = Instant::now();
    let mut took = [None; 2];
    real.wait("both", || {
        for (took, name) in took.iter_mut().zip(["m.zip", "n.zip"]) {
            if took.is_none() && real.download(name).is_some_and(|it| it["state"] == "done") {
                *took = Some(begun.elapsed());
                assert_eq!(fs::read(down.join(name)).unwrap(), whole(name));
            }
        }
        took[0].zip(took[1])
    });
    let [alone, beside] = took.map(Option::unwrap);
    println!("alone {alone:?}, with a trial {beside:?}");
    let asked = || server.times_asked("/few/n.zip");
    assert!(beside < alone + Duration::from_secs(1));
    assert!(asked() > 3, "it was not tried: asked {} times", asked());
    real.wait("its files to go", || {
        (!names::has_parts(&down.join("n.zip"))).then_some(())
    });

    step("with a frame of another site in the page no cookie of its own goes along");
    PACE.store(2, Ordering::Relaxed);
    let frame = format!(
        "document.body.insertAdjacentHTML('beforeend', `<iframe src='{}'></iframe>`); 1",
        server.near("/page-in-a-frame")
    );
    real.run("p", &frame, false);
    real.wait("the frame", || {
        (server.times_asked("/page-in-a-frame") > 0).then_some(())
    });
    real.click_link("p", "/private/o.zip", "");
    assert!(real.until_state("o.zip", "done")["resumes"].is_null());
    let asked = server.asked.lock().unwrap();
    let its = asked
        .iter()
        .filter(|(first, _)| first.contains("/private/o.zip"));
    let has_cookie = |lines: &Vec<String>| lines.iter().any(|line| line.contains("signed=in"));
    let sent: Vec<bool> = its.map(|(_, lines)| has_cookie(lines)).collect();
    assert_eq!(sent.iter().filter(|sent| **sent).count(), 1, "{sent:?}");
    assert!(sent.len() > 1, "the fast one asked without it");
    drop(asked);

    step("a window that goes on for a download leaves the page that hung alone");
    PACE.store(5, Ordering::Relaxed);
    real.open("hung", &server.at("/page"));
    real.place(Some("hung"), AREA);
    real.click_link("hung", "/whole-only/q.zip", "");
    real.until_download("q.zip", "running", |it| {
        it["received"].as_u64() > Some(100_000)
    });
    real.on_main(|pages| pages.page_failed("hung", true));
    block_on(browser_act(
        real.app.clone(),
        "hung".into(),
        PageAction::Reload,
    ));
    real.until("hung", "back", |it| {
        it["gone"] == false && it["loading"] == false && it["title"] == "page"
    });
    assert_eq!(real.on_main(|pages| pages.windows_kept()), 1);
    real.on_main(|pages| pages.windows_hang());
    thread::sleep(Duration::from_millis(500));
    assert_eq!(real.state("hung")["gone"], false);
    real.until_state("q.zip", "done");
    assert_eq!(fs::read(down.join("q.zip")).unwrap(), whole("q.zip"));
    real.close("hung");
}

fn held(real: &Real, server: &Server, down: &Path) {
    real.open("p", &server.at("/page"));
    real.place(Some("p"), AREA);
    step("a program Windows does not know waits for the owner, also when its page was its own");
    for (path, name) in [
        ("/tools/new.exe", "new.exe"),
        ("/unsized/bare.exe", "bare.exe"),
    ] {
        shell::take();
        let opened = real.told(OPENED_EVENT).len();
        real.click_link("p", path, "target=_blank");
        let held = real.until_state(name, "running");
        let own = real.told(OPENED_EVENT)[opened]["id"].clone();
        real.wait("its page to close", || {
            real.told(CLOSED_EVENT).contains(&own).then_some(())
        });
        let again = real.wait("a page for the question", || {
            real.told(OPENED_EVENT).get(opened + 1).cloned()
        });
        assert_eq!(
            (&again["opener"], &again["behind"]),
            (&"p".into(), &true.into())
        );
        assert_ne!(again["id"], own);
        let page = again["id"].as_str().unwrap();
        real.until_download(name, "whole", |it| it["received"] == it["total"]);
        assert_eq!(shell::take(), []);
        real.place(Some(page), AREA);
        real.wait("the question", || {
            shell::take()
                .contains(&("ask", String::new()))
                .then_some(())
        });
        assert!(real.act_on(&held, DownloadAction::Pause).is_err());
        assert_eq!(real.download(name).unwrap()["state"], "running");
        real.act_on(&held, DownloadAction::Cancel).unwrap();
        real.until_state(name, "cancelled");
        real.wait("the page to close", || {
            real.told(CLOSED_EVENT).contains(&page.into()).then_some(())
        });
        real.place(Some("p"), AREA);
    }
    real.wait("nothing hidden to be left", || {
        (!down.join(WORK).exists()).then_some(())
    });
}

fn ends(real: &Real, server: &Server, down: &Path) {
    PACE.store(60, Ordering::Relaxed);
    step("a link that opens a new page for its file leaves no empty page");
    let opened = real.told(OPENED_EVENT).len();
    real.click_link("p", "/small/f.zip", "target=_blank");
    assert_eq!(real.until_state("f.zip", "done")["page"], "p");
    let page = real.told(OPENED_EVENT)[opened]["id"].clone();
    real.wait("the page to close", || {
        real.told(CLOSED_EVENT).contains(&page).then_some(())
    });

    step("an address that is a file leaves its page empty, at no address");
    let address = server.at("/small/g.zip");
    let open = browser_open(real.app.clone(), "file".into(), address, None);
    block_on(open).unwrap();
    assert_eq!(real.until_state("g.zip", "done")["page"], "file");
    real.until("file", "empty", |it| {
        it["url"] == "about:blank" && it["loading"] == false
    });
    real.close("file");

    step("when the browser dies its own download fails, and a fast one goes on");
    real.click_link("p", "/get/h.zip", "");
    let fast = real.until_taken("h.zip");
    real.send_form("p", "/posted/i.zip");
    real.until_download("i.zip", "running", |it| {
        it["received"].as_u64() > Some(100_000)
    });
    end_process(real.browser_process().unwrap());
    real.until_state("i.zip", "failed");
    assert_eq!(real.until_state("h.zip", "done")["id"], fast["id"]);
    assert_eq!(fs::read(down.join("h.zip")).unwrap(), whole("h.zip"));

    step("what is left at an exit is listed again under its id, and goes on");
    block_on(browser_act(
        real.app.clone(),
        "p".into(),
        PageAction::Reload,
    ));
    real.until("p", "back", |it| {
        it["gone"] == false && it["loading"] == false
    });
    real.place(Some("p"), AREA);
    real.click_link("p", "/get/j.zip", "");
    let running = real.until_taken("j.zip");
    real.act_on(&running, DownloadAction::Pause).unwrap();
    real.until_state("j.zip", "paused");
    let done = real.download("h.zip").unwrap();
    real.click_link("p", "/tools/last.exe", "");
    real.wait("it to be held", || {
        let notices = real.told(NOTICE_EVENT).into_iter();
        let mut its = notices.filter(|it| it.as_str().unwrap().starts_with("last.exe is all"));
        its.next()
    });
    let spare = real.wait("its spare name", || {
        let all = fs::read_dir(down.join(WORK)).ok()?.flatten();
        let mut all = all.map(|it| it.path());
        all.find(|it| it.extension().is_some_and(|it| it == "spare"))
    });
    assert_eq!(shell::take(), [("ask", String::new())]);
    real.end_browser(true);
    assert!(fs::read(&spare).unwrap().starts_with(b"MZlast.exe"));
    assert!(mark_of(&spare).contains("ZoneId=3"));
    let listed = real.listed();
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(
        (&listed[0]["id"], &listed[0]["state"], &listed[0]["page"]),
        (&running["id"], &"paused".into(), &"p".into())
    );
    let is_on = real.on_main(|pages| pages.keeper().is_some());
    assert!(!is_on, "a list needs no browser");
    real.act_on(&done, DownloadAction::Show).unwrap();
    let path = done["path"].as_str().unwrap().to_string();
    assert_eq!(shell::take(), [("show", path)]);
    real.act_on(&running, DownloadAction::Resume).unwrap();
    real.until_state("j.zip", "done");
    assert_eq!(fs::read(down.join("j.zip")).unwrap(), whole("j.zip"));

    step("a whole file that was held at the exit gets its name at the next start");
    for left in fs::read_dir(down.join(WORK)).unwrap().flatten() {
        // As if another process had ended with it. Their numbers are multiples of four.
        let ended = left.path().with_file_name("4294967291-0");
        let ending = left.path().extension().map(ToOwned::to_owned);
        fs::rename(
            left.path(),
            ended.with_extension(ending.unwrap_or_default()),
        )
        .unwrap();
    }
    real.listed();
    real.until_state("last.exe", "done");
    assert!(mark_of(&down.join("last.exe")).contains("ZoneId=3"));
    let all = [
        "a (1).zip",
        "a.zip",
        "b.zip",
        "c.zip",
        "d.zip",
        "f.zip",
        "g.zip",
        "h.zip",
        "j.zip",
        "k.zip",
        "l.zip",
        "last.exe",
        "m.zip",
        "n.zip",
        "o.zip",
        "q.zip",
    ];
    real.until_files(down, &all);

    step("a cleared list opens nothing any more and leaves the files");
    block_on(browser_forget_downloads(real.app.clone())).unwrap();
    assert!(real.act_on(&done, DownloadAction::Open).is_err());
    assert_eq!(shell::take(), []);
    real.until_files(down, &all);
}
