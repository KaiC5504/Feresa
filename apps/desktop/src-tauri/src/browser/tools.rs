//! The developer tools the interface docks beside a page. They speak the DevTools protocol, of
//! which only what they need gets through, and no cookie's value.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::AppHandle;
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2;

use super::answer::Answer;
use super::{ask, cdp, pages};

/// What the interface may ask of a page.
const METHODS: [&str; 19] = [
    "CSS.getMatchedStylesForNode",
    "CSS.setStyleTexts",
    "DOM.getDocument",
    "DOM.pushNodesByBackendIdsToFrontend",
    "DOM.removeNode",
    "DOM.requestChildNodes",
    "DOM.resolveNode",
    "DOM.setAttributesAsText",
    "DOM.setNodeValue",
    "DOM.undo",
    "Network.getRequestPostData",
    "Network.getResponseBody",
    "Overlay.hideHighlight",
    "Overlay.highlightNode",
    "Overlay.setInspectMode",
    "Page.captureScreenshot",
    "Runtime.callFunctionOn",
    "Runtime.evaluate",
    "Runtime.getProperties",
];

pub const HEARD: [&str; 20] = [
    "DOM.attributeModified",
    "DOM.attributeRemoved",
    "DOM.characterDataModified",
    "DOM.childNodeCountUpdated",
    "DOM.childNodeInserted",
    "DOM.childNodeRemoved",
    "DOM.documentUpdated",
    "DOM.setChildNodes",
    "Log.entryAdded",
    "Network.loadingFailed",
    "Network.loadingFinished",
    "Network.requestWillBeSent",
    "Network.responseReceived",
    "Overlay.inspectModeCanceled",
    "Overlay.inspectNodeRequested",
    "Page.frameNavigated",
    "Page.loadEventFired",
    "Runtime.consoleAPICalled",
    "Runtime.exceptionThrown",
    "Runtime.executionContextsCleared",
];

/// Before the browser tells every message it kept once more.
pub const AGAIN: &str = "console.again";

const HIDDEN: &str = "(hidden)";
/// Enough to look at what a page of the owner's own was sent.
const KEEPS: u32 = 50 * 1024 * 1024;
const KEEPS_ONE: u32 = 10 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    #[default]
    Off,
    /// Only what went wrong, to count it.
    Errors,
    All,
}

/// A phone's or a tablet's screen, in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct Screen {
    pub width: u32,
    pub height: u32,
    /// Its own pixels to one of CSS.
    pub density: f64,
}

#[derive(Default)]
pub struct Tools {
    pub level: Level,
    /// Its window's events reach this already.
    pub is_heard: bool,
    pub screen: Option<Screen>,
    /// The screen the window has now, and how much smaller it is drawn.
    pub drawn: Option<(Screen, f64)>,
    /// The owner's next click there picks an element.
    pub picks: bool,
}

impl Tools {
    pub fn lose_view(&mut self) {
        self.is_heard = false;
        self.drawn = None;
        self.picks = false;
    }
}

#[derive(Clone, Serialize)]
pub struct ToolEvent {
    pub page: String,
    pub event: &'static str,
    pub told: Value,
}

#[tauri::command]
pub fn browser_tools(app: AppHandle, id: String, level: Level) {
    pages::with(&app, move |pages| pages.set_tools(&id, level));
}

#[tauri::command]
pub fn browser_tool(app: AppHandle, id: String, method: String, params: Value) -> Answer<Value> {
    if !METHODS.contains(&method.as_str()) {
        return Answer::new(async move { Err(format!("{method} is not one of the tools.")) });
    }
    let asked = ask(&app, move |pages, reply| {
        if method == "Overlay.setInspectMode"
            && let Some(page) = pages.page(&id)
        {
            page.tools.picks = params["mode"] != "none";
            page.set_mouse();
        }
        if let Some(core) = pages.core(&id) {
            cdp::call(&core, &method, params, move |answer| reply.send(answer));
        }
    });
    Answer::new(async { asked.await? })
}

#[tauri::command]
pub fn browser_screen(app: AppHandle, id: String, screen: Option<Screen>) {
    pages::with(&app, move |pages| pages.set_screen(&id, screen));
}

/// Whether the interface wants to hear this at `level`, without the values of cookies.
pub fn for_interface(level: Level, event: &str, told: &mut Value) -> bool {
    match level {
        Level::Off => false,
        Level::Errors => match event {
            "Runtime.exceptionThrown" | "Page.frameNavigated" => true,
            "Runtime.consoleAPICalled" => matches!(told["type"].as_str(), Some("error" | "assert")),
            "Log.entryAdded" => told["entry"]["level"] == "error",
            // An element is picked without the tools.
            _ => event.starts_with("Overlay."),
        },
        Level::All => {
            if event.starts_with("Network.") {
                hide_cookies(told);
            }
            true
        }
    }
}

fn hide_cookies(told: &mut Value) {
    match told {
        Value::Object(fields) => {
            for (name, value) in fields {
                if ["cookie", "set-cookie", "headersText", "requestHeadersText"]
                    .iter()
                    .any(|secret| name.eq_ignore_ascii_case(secret))
                {
                    *value = HIDDEN.into();
                } else {
                    hide_cookies(value);
                }
            }
        }
        Value::Array(all) => all.iter_mut().for_each(hide_cookies),
        _ => {}
    }
}

/// `network` is on for Claude and stays so.
pub fn switch(core: &ICoreWebView2, from: Level, to: Level, network: bool) {
    let call = |method: &str, params: Value| cdp::call(core, method, params, |_| ());
    if to == Level::All {
        for method in ["DOM.enable", "CSS.enable", "Overlay.enable"] {
            call(method, json!({}));
        }
        let keep = json!({ "maxTotalBufferSize": KEEPS, "maxResourceBufferSize": KEEPS_ONE });
        call("Network.enable", keep);
    } else if from != Level::Off {
        for method in ["Overlay.disable", "CSS.disable", "DOM.disable"] {
            call(method, json!({}));
        }
        if from == Level::All && !network {
            call("Network.disable", json!({}));
        }
    }
    // Overlay needs DOM, and picking an element works without the tools.
    if to == Level::Errors {
        call("DOM.enable", json!({}));
        call("Overlay.enable", json!({}));
    }
    for method in ["Runtime.disable", "Log.disable"] {
        call(method, json!({}));
    }
    if to != Level::Off {
        for method in ["Runtime.enable", "Log.enable"] {
            call(method, json!({}));
        }
    }
}

/// Shows the page as on `screen`, drawn `scale` times its size, or as in any window.
pub fn draw(core: &ICoreWebView2, screen: Option<(Screen, f64)>) {
    let call = |method: &str, params: Value| cdp::call(core, method, params, |_| ());
    match screen {
        Some((screen, scale)) => call(
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": screen.width,
                "height": screen.height,
                "screenWidth": screen.width,
                "screenHeight": screen.height,
                "deviceScaleFactor": screen.density,
                "mobile": true,
                "scale": scale,
            }),
        ),
        None => call("Emulation.clearDeviceMetricsOverride", json!({})),
    }
    let touch = screen.is_some();
    call(
        "Emulation.setTouchEmulationEnabled",
        json!({ "enabled": touch }),
    );
}

pub fn mouse_is_touch(core: &ICoreWebView2, on: bool) {
    let configuration = if on { "mobile" } else { "desktop" };
    cdp::call(
        core,
        "Emulation.setEmitTouchEventsForMouse",
        json!({ "enabled": on, "configuration": configuration }),
        |_| (),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_cookie_reaches_the_tools() {
        let mut told = json!({
            "request": { "url": "https://a.example/", "headers": { "Cookie": "a=1", "Accept": "*" } },
            "redirectResponse": { "headers": { "set-cookie": "b=2" }, "headersText": "Set-Cookie: b=2" },
        });
        assert!(for_interface(
            Level::All,
            "Network.requestWillBeSent",
            &mut told
        ));
        let text = told.to_string();
        assert!(!text.contains("a=1") && !text.contains("b=2"), "{text}");
        assert_eq!(told["request"]["headers"]["Accept"], "*");
    }

    #[test]
    fn only_errors_are_told_until_the_tools_are_open() {
        let hears = |event: &str, mut told: Value| for_interface(Level::Errors, event, &mut told);
        assert!(hears("Runtime.exceptionThrown", json!({})));
        assert!(hears(
            "Runtime.consoleAPICalled",
            json!({ "type": "error" })
        ));
        assert!(!hears("Runtime.consoleAPICalled", json!({ "type": "log" })));
        assert!(hears(
            "Log.entryAdded",
            json!({ "entry": { "level": "error" } })
        ));
        assert!(!hears(
            "Log.entryAdded",
            json!({ "entry": { "level": "warning" } })
        ));
        assert!(!hears("Network.requestWillBeSent", json!({})));
        assert!(!for_interface(
            Level::Off,
            "Runtime.exceptionThrown",
            &mut json!({})
        ));
    }
}
