//! The developer tools' side of a page: what is told, a phone's screen, a picked element, and a
//! local file that changes on the disk.

use super::super::tools::{Level, Screen, browser_screen, browser_tool, browser_tools};
use super::*;

const PHONE: Screen = Screen {
    width: 390,
    height: 844,
    density: 3.0,
};

fn heard(real: &Real, event: &str) -> Vec<Value> {
    let all = real.told(TOOL_EVENT).into_iter();
    all.filter(|told| told["event"] == event)
        .map(|mut told| told["told"].take())
        .collect()
}

#[track_caller]
fn ask_page(real: &Real, method: &str, params: Value) -> Result<Value, String> {
    let asked = browser_tool(real.app.clone(), "tools".into(), method.into(), params);
    block_on(asked)
}

fn set_level(real: &Real, level: Level) {
    browser_tools(real.app.clone(), "tools".into(), level);
}

fn click(real: &Real, x: f64, y: f64) {
    for kind in ["mouseMoved", "mousePressed", "mouseReleased"] {
        let button = if kind == "mouseMoved" { "none" } else { "left" };
        let at = json!({ "type": kind, "x": x, "y": y, "button": button, "clickCount": 1 });
        real.cdp(Some("tools"), "Input.dispatchMouseEvent", at)
            .unwrap();
        thread::sleep(Duration::from_millis(100));
    }
}

pub fn beside_a_page(real: &Real) {
    let area = Rounded {
        x: 0.0,
        y: 50.0,
        width: 900.0,
        height: 650.0,
        radius: 14.0,
    };
    step("errors are told from the page's start, and nothing else until the tools are open");
    real.open("tools", &real.web("localhost", "/shop"));
    real.place(Some("tools"), area);
    real.run(
        "tools",
        "console.error('went wrong'); console.log('fine')",
        false,
    );
    set_level(real, Level::Errors);
    let errors = real.wait("the error", || {
        Some(heard(real, "Runtime.consoleAPICalled")).filter(|all| !all.is_empty())
    });
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0]["args"][0]["value"], "went wrong");
    assert!(heard(real, "Network.requestWillBeSent").is_empty());

    step("open, they hear everything again, and no cookie's value");
    set_level(real, Level::All);
    real.wait("the messages", || {
        (heard(real, "Runtime.consoleAPICalled").len() == 4).then_some(())
    });
    real.run("tools", "document.cookie = 'plain=told-nobody'", false);
    real.run(
        "tools",
        "fetch('/echo').then((answer) => answer.text())",
        false,
    );
    let echo = real.wait("the request's answer", || {
        let all = heard(real, "Network.responseReceived");
        all.into_iter()
            .find(|told| told["response"]["url"].as_str().unwrap().ends_with("/echo"))
    });
    real.wait("the request's end", || {
        let all = heard(real, "Network.loadingFinished");
        all.iter()
            .any(|told| told["requestId"] == echo["requestId"])
            .then_some(())
    });
    let body = ask_page(
        real,
        "Network.getResponseBody",
        json!({ "requestId": echo["requestId"] }),
    );
    assert!(body.unwrap()["body"].as_str().unwrap().contains("plain="));
    let told = serde_json::to_string(&real.told(TOOL_EVENT)).unwrap();
    assert!(!told.contains("told-nobody"));

    step("only the tools' own questions get through");
    assert!(ask_page(real, "Network.getAllCookies", json!({})).is_err());
    let root = ask_page(real, "DOM.getDocument", json!({ "depth": 2 })).unwrap();
    assert_eq!(root["root"]["nodeName"], "#document");

    step("Claude's own log leaves the owner's tools listening");
    let log = serde_json::from_value(json!({ "tool": "log" })).unwrap();
    let app = real.app.clone();
    let log = block_on(super::super::claude::browser_use(
        app.clone(),
        "tools".into(),
        log,
    ));
    let log = serde_json::to_value(log.unwrap()).unwrap();
    assert!(log["text"].as_str().unwrap().contains("went wrong"));
    super::super::claude::browser_rest(app, "tools".into());
    let before = heard(real, "Runtime.consoleAPICalled").len();
    real.run("tools", "console.log('still heard'); fetch('/late')", false);
    real.wait("a message after Claude's log", || {
        let late = heard(real, "Network.responseReceived");
        let is_late = |told: &Value| told["response"]["url"].as_str().unwrap().ends_with("/late");
        (heard(real, "Runtime.consoleAPICalled").len() > before && late.iter().any(is_late))
            .then_some(())
    });

    step("an element is picked by a click");
    let mode = json!({ "mode": "searchForNode", "highlightConfig": { "showInfo": true } });
    ask_page(real, "Overlay.setInspectMode", mode).unwrap();
    click(real, 60.0, 40.0);
    let picked = real.wait("the element", || {
        heard(real, "Overlay.inspectNodeRequested").pop()
    });
    let node = json!({ "backendNodeId": picked["backendNodeId"] });
    let node = ask_page(real, "DOM.resolveNode", node).unwrap();
    assert_eq!(node["object"]["description"], "h1");
    let off = json!({ "mode": "none", "highlightConfig": {} });
    ask_page(real, "Overlay.setInspectMode", off).unwrap();

    step("a phone's screen, that lasts through a new page and ends");
    browser_screen(real.app.clone(), "tools".into(), Some(PHONE));
    let phone = Rounded {
        x: 300.0,
        y: 60.0,
        width: 292.5,
        height: 633.0,
        radius: 14.0,
    };
    real.place(Some("tools"), phone);
    let screen = "[screen.width, screen.height, devicePixelRatio, matchMedia('(pointer: coarse)').matches, 'ontouchstart' in window].join()";
    real.wait("the phone's screen", || {
        let now = real.run("tools", screen, false);
        now.as_str()
            .unwrap()
            .starts_with("390,844,3,true,")
            .then_some(())
    });

    step("Claude clicks what it means to on a page that is drawn smaller");
    let button = "document.body.innerHTML = '<button style=\"position:fixed;left:330px;top:760px;width:30px;height:30px\">Far</button>'; \
        document.querySelector('button').onclick = () => document.body.append('hit'); 1";
    real.run("tools", button, false);
    let claude = |task: Value| {
        let task = serde_json::from_value(task).unwrap();
        let used = super::super::claude::browser_use(real.app.clone(), "tools".into(), task);
        serde_json::to_value(block_on(used).unwrap()).unwrap()["text"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let read = claude(json!({ "tool": "read" }));
    let end = read.find(" button \"Far\"").expect(&read);
    let at = &read[read[..end].rfind('[').unwrap() + 1..end];
    claude(json!({ "tool": "act", "action": "click", "at": at }));
    let body = real.run("tools", "document.body.textContent", false);
    assert_eq!(body, "Farhit");
    super::super::claude::browser_rest(real.app.clone(), "tools".into());

    step("an element is picked there too");
    let known = heard(real, "Overlay.inspectNodeRequested").len();
    let mode = json!({ "mode": "searchForNode", "highlightConfig": {} });
    ask_page(real, "Overlay.setInspectMode", mode).unwrap();
    click(real, 345.0 * 0.75, 775.0 * 0.75);
    let picked = real.wait("the element on the phone's page", || {
        let mut all = heard(real, "Overlay.inspectNodeRequested");
        (all.len() > known).then(|| all.pop()).flatten()
    });
    let node = json!({ "backendNodeId": picked["backendNodeId"] });
    let node = ask_page(real, "DOM.resolveNode", node).unwrap();
    assert_eq!(node["object"]["description"], "button");
    let off = json!({ "mode": "none", "highlightConfig": {} });
    ask_page(real, "Overlay.setInspectMode", off).unwrap();
    real.open("tools", &real.web("feresa-test.localhost", "/long"));
    assert_eq!(real.run("tools", screen, false), "390,844,3,true,true");
    browser_screen(real.app.clone(), "tools".into(), None);
    real.place(Some("tools"), area);
    real.wait("the window's own screen", || {
        (real.run("tools", "innerWidth", false) == 900).then_some(())
    });
    set_level(real, Level::Off);

    step("a local page loads again when its file or its style changes, and stays where it was");
    let page = real.site.join("changing.html");
    fs::write(&page, "<!doctype html><title>One</title><link rel=stylesheet href=changing.css><div style='height:4000px'>").unwrap();
    fs::write(real.site.join("changing.css"), "body{--is:one}").unwrap();
    real.open("tools", &real.file("changing.html"));
    real.run(
        "tools",
        "scrollTo(0, 1200); globalThis.before = true",
        false,
    );
    fs::write(real.site.join("changing.css"), "body{--is:second}").unwrap();
    let style = "document.body && getComputedStyle(document.body).getPropertyValue('--is')";
    let started = Instant::now();
    real.wait("the new style", || {
        (real.run("tools", style, false) == "second").then_some(())
    });
    println!("  {:?} after the change", started.elapsed());
    real.wait("the place it was at", || {
        (real.run("tools", "scrollY", false) == 1200).then_some(())
    });
    fs::write(
        &page,
        "<!doctype html><title>Two</title><input id=field><div style='height:4000px'>",
    )
    .unwrap();
    real.until("tools", "changed", |state| {
        state["title"] == "Two" && state["loading"] == false
    });

    step("not over what the owner typed there");
    real.run("tools", "globalThis.before = true; field.focus()", false);
    let typed = json!({ "text": "kept" });
    real.cdp(Some("tools"), "Input.insertText", typed).unwrap();
    // At once, before the page is known to hold it.
    fs::write(&page, "<!doctype html><title>Three</title>").unwrap();
    thread::sleep(Duration::from_millis(1500));
    assert_eq!(real.run("tools", "field.value", false), "kept");
    real.close("tools");
}
