//! What goes wrong only when things come close together, die or never stop.

use std::sync::atomic::{AtomicBool, Ordering};

use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller3;
use windows::Win32::Foundation::RECT;
use windows::core::Interface;

use super::*;

const AREA: Rounded = Rounded {
    x: 0.0,
    y: 100.0,
    width: 900.0,
    height: 600.0,
    radius: 14.0,
};

/// The longest Feresa's main thread kept anyone waiting while `during` ran.
fn longest_wait(real: &Real, during: impl FnOnce()) -> Duration {
    let over = Arc::new(AtomicBool::new(false));
    let (app, stop) = (real.app.clone(), over.clone());
    let pings = thread::spawn(move || {
        let mut longest = Duration::ZERO;
        while !stop.load(Ordering::Relaxed) {
            let (answer, answered) = mpsc::channel();
            let asked = Instant::now();
            app.run_on_main_thread(move || {
                let _ = answer.send(());
            })
            .unwrap();
            answered.recv_timeout(Duration::from_secs(60)).unwrap();
            longest = longest.max(asked.elapsed());
            thread::sleep(Duration::from_millis(5));
        }
        longest
    });
    during();
    over.store(true, Ordering::Relaxed);
    pings.join().unwrap()
}

/// WebView2 now and then takes five seconds to start again after its browser was killed. A wait that
/// nobody ends takes ten.
const STARTS_AFTER_A_KILL: Duration = Duration::from_secs(8);

fn no_reply<T>() -> Reply<T> {
    Reply::new(async_runtime::channel(1).0)
}

pub const STEPS: [Step; 15] = [
    ("settle", what_settle_learns_is_told_first),
    ("part", a_part_of_the_open_page),
    ("file", a_file_opens_where_a_page_already_is),
    ("find", a_step_right_after_a_new_search),
    ("name", an_address_with_a_name_in_it),
    ("trick", words_under_anothers_name),
    ("alone", nothing_runs_while_a_pop_up_is_made),
    ("moved", pages_follow_a_moved_window),
    ("scale", the_interfaces_own_scale),
    ("order", commands_keep_their_order),
    ("flood", a_page_that_never_stops_changing),
    ("unmade", a_page_that_cannot_be_made),
    ("emptied", the_folder_emptied_under_the_browser),
    ("killed", a_page_opened_as_the_browser_dies),
    ("idle", the_browser_ends_after_its_last_page),
];

fn what_settle_learns_is_told_first(real: &Real) {
    step("what settle learns is told before it answers");
    real.open("settled", &real.web("127.0.0.1", "/form"));
    real.on_main(|pages| pages.place(Some("settled".into()), Some(AREA)));
    for round in 0..5 {
        real.run("settled", "area.focus(); 1", true);
        real.cdp(
            Some("settled"),
            "Input.insertText",
            json!({ "text": "typed" }),
        )
        .unwrap();
        block_on(browser_settle(real.app.clone())).unwrap();
        assert_eq!(real.state("settled")["holds"], "typed", "round {round}");
        real.run("settled", "area.value = ''; 1", false);
        real.until("settled", "emptied", |state| state.get("holds").is_none());
    }
    real.close("settled");
}

fn a_part_of_the_open_page(real: &Real) {
    step("a part of the page that is open is there at once");
    let whole = real.web("127.0.0.1", "/long");
    real.open("part", &whole);
    for part in ["#a", "#b", "#b", ""] {
        real.open("part", &format!("{whole}{part}"));
    }
    real.close("part");
}

fn a_file_opens_where_a_page_already_is(real: &Real) {
    step("a file opens where a page already is");
    real.open("replaced", &real.web("127.0.0.1", "/before"));
    let state = real.open("replaced", &real.file("local page #1.html"));
    assert_eq!(state["title"], "Local");
    real.close("replaced");
}

fn a_step_right_after_a_new_search(real: &Real) {
    step("a step asked right after a new search goes on from its first match");
    real.open("searched", &real.web("127.0.0.1", "/long"));
    real.on_main(|pages| pages.place(Some("searched".into()), Some(AREA)));
    for round in 0..6 {
        let text = ["word", "or"][round % 2];
        let (one, mut first) = async_runtime::channel(1);
        let (other, mut second) = async_runtime::channel(1);
        real.on_main(move |pages| {
            pages.find("searched", text, false, Reply::new(one));
            pages.find("searched", text, false, Reply::new(other));
        });
        let first = block_on(async move { first.recv().await }).unwrap();
        let second = block_on(async move { second.recv().await }).unwrap();
        assert_eq!((first.at, second.at), (1, 2), "round {round}");
    }

    step("a text is looked for wherever the page shows one, and in silence where there is none");
    real.open("searched", &real.web("127.0.0.1", "/texts"));
    let count = |text: &str| {
        let (app, text) = (real.app.clone(), text.into());
        let found = block_on(browser_find(app, "searched".into(), text, false)).unwrap();
        found.of
    };
    for there in ["straße", "CAFE", "filled", "shadowed", "framed"] {
        assert_eq!(count(there), 1, "{there}");
    }
    for (page, text, is_found) in PIECES {
        real.open("searched", &real.web("127.0.0.1", "/blank"));
        let put = format!("document.body.setHTMLUnsafe({}); 1", Value::from(page));
        real.run("searched", &put, false);
        assert!(may_hold(real, text), "{page}");
        assert!(!is_found || count(text) == 1, "{page}");
    }
    let apart =
        "document.body.innerHTML = '<p>needle</p><p>of</p>work<data value=wanted></data>'; 1";
    real.run("searched", apart, false);
    for missing in ["needlework", "wanted", "for"] {
        assert!(!may_hold(real, missing), "{missing}");
    }
    real.open("searched", &real.web("127.0.0.1", "/texts"));
    for missing in ["nowhere", "only in a script"] {
        assert_eq!(count(missing), 0, "{missing}");
    }
    real.close("searched");
}

/// Whether a search would start at all.
fn may_hold(real: &Real, text: &'static str) -> bool {
    let asked = ask(&real.app, move |pages, reply| {
        let core = pages.core("searched").unwrap();
        page_text::may_hold(&core, &[], text, move |may| reply.send(may));
    });
    block_on(asked).unwrap()
}

/// What the owner sees as one text, the text, and whether the engine is known to find it.
const PIECES: [(&str, &str, bool); 14] = [
    (
        "needle<span style='display:none'>x</span>work",
        "needlework",
        true,
    ),
    (
        "and <data value=9>nine</data> lives",
        "and nine lives",
        true,
    ),
    ("nee<b>dle</b>w<i>o<u>r</u></i>k", "needlework", true),
    ("needle<wbr>work", "needlework", true),
    ("needle\u{ad}work", "needlework", true),
    (
        "<span style='text-transform:uppercase'>straße</span>",
        "STRASSE",
        true,
    ),
    ("Crème BRÛLÉE", "creme brulee", true),
    (
        "needle<span hidden>x</span><span style='display:contents'>work</span>",
        "needlework",
        true,
    ),
    ("needle<br>work", "needle work", false),
    (
        "needle<span style='visibility:hidden'>x</span>work",
        "needlework",
        false,
    ),
    (
        "<details><summary>more</summary>needle<b hidden>x</b>work</details>",
        "needlework",
        false,
    ),
    ("<ruby>漢<rt>かん</rt>字<rt>じ</rt></ruby>", "漢字", false),
    ("needle<select><option>x</select>work", "needlework", false),
    (
        "<div><template shadowrootmode=open>needle<slot></slot>ed</template>work</div>",
        "needleworked",
        false,
    ),
];

fn an_address_with_a_name_in_it(real: &Real) {
    step("a name and a password in an address stay in the shell");
    let bare = real.web("127.0.0.1", "/sign-in-here");
    let written = bare.replace("http://", "http://accounts.feresa-made-up.invalid:pw@");
    let go = browser_open(real.app.clone(), "named".into(), written.clone(), None);
    block_on(go).unwrap();
    let is_there = |state: &Value| state["title"] == "/sign-in-here" && state["loading"] == false;
    real.until("named", "loaded", is_there);
    let before = real.told(OPENED_EVENT).len();
    real.run("named", &format!("open('{written}'); 1"), true);
    let opened = real.wait("the window", || {
        real.told(OPENED_EVENT).get(before).cloned()
    });
    let id = opened["id"].as_str().unwrap();
    let state = real.until(id, "loaded", is_there);
    assert_eq!(state["url"], *bare);

    // The engine opens this host, which always is this computer, and the parser refuses it.
    let odd = written
        .replace("127.0.0.1", "xn--a.localhost")
        .replace("sign-in-here", "odd");
    real.run("named", &format!("location = '{odd}'; 1"), false);
    let state = real.until("named", "loaded at the odd host", |state| {
        state["title"] == "/odd" && state["loading"] == false
    });
    assert_eq!(state["url"], "about:blank");
    let told = real.told.lock().unwrap().clone();
    let named = told
        .iter()
        .find(|(_, it)| it.to_string().contains("made-up.invalid:pw"));
    assert!(named.is_none(), "{named:?}");
    for page in ["named", id] {
        real.close(page);
    }
}

fn words_under_anothers_name(real: &Real) {
    step("what a page writes into a window never stands under an address that did not load");
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let bank = format!(
        "http://127.0.0.1:{}/bank",
        silent.local_addr().unwrap().port()
    );
    real.open("writer", &real.web("localhost", "/writer"));
    let before = real.told(OPENED_EVENT).len();
    let write = "trick.stop(); trick.document.write('<title>Bank</title>words'); 1";
    let go = format!("window.trick = open('{bank}'); {write}");
    real.run("writer", &go, true);
    let opened = real.wait("the window", || {
        real.told(OPENED_EVENT).get(before).cloned()
    });
    let id = opened["id"].as_str().unwrap().to_string();
    let written = |what: &str| {
        real.until(&id, what, |state| state["title"] == "Bank");
        thread::sleep(Duration::from_millis(500));
    };
    written("written into");

    for own in ["/own", "about:blank"] {
        real.run("writer", &format!("trick.location = '{own}'; 1"), false);
        real.until(&id, own, |state| {
            state["title"] != "Bank" && state["loading"] == false
        });
    }
    let go = format!("trick.location = '{bank}'; setTimeout(() => {{ {write} }}, 300); 1");
    real.run("writer", &go, false);
    written("written into again");

    let states = real
        .told(STATE_EVENT)
        .into_iter()
        .filter(|state| state["id"] == *id);
    let urls: Vec<_> = states.map(|state| state["url"].clone()).collect();
    assert!(urls.contains(&real.web("localhost", "/own").into()));
    assert!(
        !urls.contains(&bank.clone().into()) && opened["url"] != *bank,
        "{urls:?}"
    );
    real.close(&id);
    real.close("writer");

    step("a load that is stopped before anything came leaves an empty page at its address");
    let go = browser_open(real.app.clone(), "stopped".into(), bank.clone(), None);
    block_on(go).unwrap();
    real.until("stopped", "loading", |state| state["loading"] == true);
    thread::sleep(Duration::from_millis(300));
    real.act("stopped", PageAction::Stop);
    let state = real.until("stopped", "stopped", |state| state["loading"] == false);
    assert_eq!((&state["url"], &state["title"]), (&bank.into(), &"".into()));
    real.close("stopped");
}

fn nothing_runs_while_a_pop_up_is_made(real: &Real) {
    step("no page is closed while a pop-up is made in its opener's own message");
    let over = Arc::new(AtomicBool::new(false));
    let (app, stop) = (real.app.clone(), over.clone());
    let seen = Arc::new(AtomicBool::new(false));
    let within = seen.clone();
    let jobs = thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            let within = within.clone();
            pages::with(&app, move |_| {
                within.fetch_or(pages::is_held(), Ordering::Relaxed);
            });
            thread::sleep(Duration::from_millis(2));
        }
    });
    for _ in 0..4 {
        real.open("opens", &real.web("localhost", "/opens"));
        let before = real.told(OPENED_EVENT).len();
        real.run("opens", "open('/popup'); 1", true);
        real.close("opens");
        let opened = real.wait("the pop-up", || {
            real.told(OPENED_EVENT).get(before).cloned()
        });
        let id = opened["id"].as_str().unwrap();
        real.until(id, "loaded", |state| state["title"] == "/popup");
        real.close(id);
    }
    over.store(true, Ordering::Relaxed);
    jobs.join().unwrap();
    assert!(!seen.load(Ordering::Relaxed));
}

fn pages_follow_a_moved_window(real: &Real) {
    step("a page knows where it is after the window moved, seen or not");
    real.open("moved", &real.web("127.0.0.1", "/moved"));
    real.on_main(|pages| pages.place(Some("moved".into()), Some(AREA)));
    let window = real.app.get_webview_window("main").unwrap();
    let scale = window.scale_factor().unwrap();
    let at = window.outer_position().unwrap();
    let place = |real: &Real| real.run("moved", "screenX", false).as_f64().unwrap();
    let start = place(real);
    let is_at = |by: i32| {
        let wanted = start + f64::from(by) / scale;
        real.wait(&format!("{by} pixels on"), || {
            ((place(real) - wanted).abs() < 2.0).then_some(())
        });
    };
    let go = |by: i32| {
        window
            .set_position(tauri::PhysicalPosition::new(at.x + by, at.y))
            .unwrap();
    };
    go(-120);
    is_at(-120);
    real.on_main(|pages| pages.place(None, None));
    go(-60);
    thread::sleep(Duration::from_millis(200));
    real.on_main(|pages| pages.place(Some("moved".into()), None));
    is_at(-60);
    go(0);
    real.close("moved");
}

fn the_interfaces_own_scale(real: &Real) {
    step("a page lies by the interface's own scale, which larger text raises");
    real.open("scaled", &real.web("127.0.0.1", "/scaled"));
    let window = real.app.get_webview_window("main").unwrap();
    let set = |scale: Option<f64>| {
        window
            .with_webview(move |view| unsafe {
                let interface = view
                    .controller()
                    .cast::<ICoreWebView2Controller3>()
                    .unwrap();
                interface
                    .SetShouldDetectMonitorScaleChanges(scale.is_none())
                    .unwrap();
                if let Some(scale) = scale {
                    interface.SetRasterizationScale(scale).unwrap();
                }
            })
            .unwrap();
    };
    let scale = window.scale_factor().unwrap() * 1.25;
    let edges = |real: &Real| {
        real.on_main(|pages| unsafe {
            let (mut at, mut window) = (RECT::default(), RECT::default());
            let page = pages.window_of("scaled").unwrap();
            GetWindowRect(page, &mut at).unwrap();
            let parent = GetParent(page).unwrap();
            GetClientRect(parent, &mut window).unwrap();
            let mut from = windows::Win32::Foundation::POINT::default();
            let _ = ClientToScreen(parent, &mut from);
            (at.top - from.y, window.right - (at.right - from.x))
        })
    };
    set(Some(scale));
    real.on_main(|pages| {
        let half = Rounded {
            width: 400.0,
            height: 300.0,
            ..AREA
        };
        pages.place(Some("scaled".into()), Some(half));
    });
    let (left, top, right) = real.on_main(|pages| unsafe {
        let mut at = RECT::default();
        let page = pages.window_of("scaled").unwrap();
        GetWindowRect(page, &mut at).unwrap();
        let mut from = windows::Win32::Foundation::POINT::default();
        let _ = ClientToScreen(GetParent(page).unwrap(), &mut from);
        (at.left - from.x, at.top - from.y, at.right - from.x)
    });
    let near = |at: i32, css: f64| (f64::from(at) - css * scale).abs() <= 1.0;
    assert!(
        near(left, 0.0) && near(top, 100.0) && near(right, 400.0),
        "{left} {top} {right} at {scale}"
    );
    let full = Rounded {
        width: 900.0 / 1.25,
        ..AREA
    };
    real.on_main(move |pages| pages.place(Some("scaled".into()), Some(full)));
    // The event comes only for a scale that WebView2 finds by itself.
    set(None);
    let top = (100.0 * scale / 1.25).round() as i32;
    real.wait("the page to follow the scale alone", || {
        let (at, right) = edges(real);
        ((at - top).abs() <= 1 && right.abs() <= 1).then_some(())
    });
    window
        .set_size(tauri::LogicalSize::new(900.0, 700.0))
        .unwrap();
    real.close("scaled");
}

fn commands_keep_their_order(real: &Real) {
    step("commands sent one after the other run in that order");
    real.open("ordered", &real.web("127.0.0.1", "/ordered"));
    let mut swapped = 0;
    for _ in 0..100 {
        for x in [10.0, 20.0] {
            let hole = Rounded {
                x,
                y: 1.0,
                width: 5.0,
                height: 5.0,
                radius: 0.0,
            };
            browser_holes(real.app.clone(), vec![hole]);
        }
        thread::sleep(Duration::from_millis(2));
        swapped += usize::from(real.on_main(|pages| pages.holes()[0].x) != 20.0);
    }
    assert_eq!(swapped, 0);
    real.on_main(|pages| pages.cut_holes(vec![]));
    real.close("ordered");
}

fn a_page_that_never_stops_changing(real: &Real) {
    step("a page that never stops changing its title keeps nobody waiting");
    real.open("noisy", &real.web("127.0.0.1", "/noisy"));
    let before = real.told(STATE_EVENT).len();
    let longest = longest_wait(real, || {
        let noise = "const line = new MessageChannel(); let n = 0; const end = performance.now() + 500;
            line.port1.onmessage = () => {
              for (let i = 0; i < 200; i++) document.title = 'noise ' + n++;
              if (performance.now() < end) line.port2.postMessage(0); else document.title = 'the last';
            };
            line.port2.postMessage(0); 1";
        real.run("noisy", noise, false);
        real.until("noisy", "quiet", |state| state["title"] == "the last");
    });
    let told = real.told(STATE_EVENT).len() - before;
    println!("  {told} states, and nobody waited longer than {longest:?}");
    assert!(longest < Duration::from_millis(500) && told < 1000);
    real.close("noisy");
}

fn a_page_that_cannot_be_made(real: &Real) {
    step("a page that cannot be made is gone, and reload tries again");
    real.open("before", &real.web("127.0.0.1", "/before"));
    real.end_browser(false);
    let folder = feresa_shell::places::data_dir().join("browser");
    let away = folder.with_extension("away");
    fs::rename(&folder, &away).unwrap();
    fs::write(&folder, "in the way").unwrap();
    let address = real.web("127.0.0.1", "/unmade");
    let opened = block_on(browser_open(
        real.app.clone(),
        "unmade".into(),
        address.clone(),
        None,
    ));
    println!("  {opened:?}");
    assert!(opened.is_err());
    let told = real.until("unmade", "gone", |state| state["gone"] == true);
    assert_eq!(
        (&told["url"], &told["loading"]),
        (&address.into(), &false.into())
    );
    fs::remove_file(&folder).unwrap();
    fs::rename(&away, &folder).unwrap();
    real.act("unmade", PageAction::Reload);
    real.until("unmade", "made", |state| {
        state["title"] == "/unmade" && state["loading"] == false && state["gone"] == false
    });
    real.close("unmade");
}

/// Deletes what can be deleted, and counts the files that are held open.
fn empty(folder: &Path) -> usize {
    let mut kept = 0;
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            kept += empty(&path);
            let _ = fs::remove_dir(&path);
        } else {
            kept += usize::from(fs::remove_file(&path).is_err());
        }
    }
    kept
}

fn the_folder_emptied_under_the_browser(real: &Real) {
    step("with its folder emptied under it the browser goes on, and starts again after its end");
    let folder = feresa_shell::places::data_dir().join("browser");
    real.open("before", &real.web("127.0.0.1", "/before"));
    let longest = longest_wait(real, || {
        println!("  {} files stay, for they are open", empty(&folder));
        real.open("before", &real.web("127.0.0.1", "/again"));
        real.open("after", &real.web("localhost", "/after"));
        block_on(browser_settle(real.app.clone())).unwrap();
        kill(real.browser_process());
        real.until("after", "gone", |state| state["gone"] == true);
        println!("  then {} files stay", empty(&folder));
        real.act("after", PageAction::Reload);
        real.until("after", "back", |state| {
            state["title"] == "/after" && state["loading"] == false && state["gone"] == false
        });
    });
    println!("  nobody waited longer than {longest:?}");
    assert!(longest < STARTS_AFTER_A_KILL);
    real.close("before");
    real.close("after");
}

fn a_page_opened_as_the_browser_dies(real: &Real) {
    step("a page opened as the browser dies comes, and nobody waits long");
    let window = real.window().0 as isize;
    let containers = move || container::all(HWND(window as _)).len();
    let at_first = containers();
    for round in 0..3 {
        real.open("before", &real.web("127.0.0.1", "/before"));
        let process = real.browser_process();
        let address = real.web("127.0.0.1", "/after");
        let started = Instant::now();
        let longest = longest_wait(real, || {
            let url = address.parse().unwrap();
            real.on_main(move |pages| {
                kill(process);
                pages.open("after".into(), url, false, None, no_reply());
            });
            real.until("after", "loaded", |state| {
                state["title"] == "/after" && state["loading"] == false
            });
        });
        println!(
            "  round {round}: there after {:?}, nobody waited longer than {longest:?}",
            started.elapsed()
        );
        assert!(longest < STARTS_AFTER_A_KILL);
        real.close("after");
    }
    // The browser that was killed can take the page before it ends.
    real.open("before", &real.web("127.0.0.1", "/before"));
    let process = real.browser_process();
    let url = real.web("127.0.0.1", "/taken").parse().unwrap();
    real.on_main(move |pages| {
        pages.open("taken".into(), url, false, None, no_reply());
        kill(process);
    });
    real.until("taken", "loaded", |state| {
        state["title"] == "/taken" && state["loading"] == false && state["gone"] == false
    });
    real.close("taken");
    for delay in [0, 3, 6, 9, 12] {
        real.open("before", &real.web("127.0.0.1", "/before"));
        let process = real.browser_process();
        let longest = longest_wait(real, || {
            real.on_main(|pages| {
                let ask = json!({ "expression": "open('/popup')", "userGesture": true });
                let core = pages.core("before").unwrap();
                cdp::call(&core, "Runtime.evaluate", ask, |_| ());
            });
            thread::sleep(Duration::from_millis(delay));
            let killed = Instant::now();
            kill(process);
            // No turn is taken while the pop-up is made, so this is late when that waits in vain.
            real.until("before", "gone", |state| state["gone"] == true);
            let told = killed.elapsed();
            println!("  a pop-up after {delay} ms: told of the end after {told:?}");
            assert!(told < Duration::from_secs(5));
        });
        assert!(longest < Duration::from_secs(2));
        real.close("before");
        for opened in real.told(OPENED_EVENT) {
            real.close(opened["id"].as_str().unwrap());
        }
    }
    real.on_main(|_| ());
    // The browser's own hidden page may have come.
    assert!(containers() <= at_first + 1, "{at_first} {}", containers());
}

pub fn kill(process: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    // SAFETY: the browser this test started.
    unsafe {
        let browser = OpenProcess(PROCESS_TERMINATE, 0, process);
        assert!(!browser.is_null() && TerminateProcess(browser, 1) != 0);
        CloseHandle(browser);
    }
}

fn the_browser_ends_after_its_last_page(real: &Real) {
    step("the browser ends a while after its last page, and a new page starts it again");
    let address = real.web("127.0.0.1", "/idle");
    real.open("last", &address);
    real.end_browser(true);
    for _ in 0..3 {
        real.open("last", &address);
        block_on(browser_settle(real.app.clone())).unwrap();
        let process = real.browser_process();
        real.on_main(|pages| pages.keep_idle = Duration::from_millis(500));
        real.close("last");
        assert!(crate::update::wait_for_exit(
            process,
            Duration::from_secs(20)
        ));
        assert!(real.on_main(|pages| pages.keeper().is_none()));
    }
    real.open("last", &address);
    real.on_main(|pages| pages.keep_idle = Duration::from_secs(60));
    real.close("last");
}
