//! Pages Claude works in: they stay live wherever they are, and the interface gets pictures of one.

use std::time::Duration;

use serde_json::{Value, json};
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2;

use super::{Pages, here};
use crate::browser::claude::{HAND, call_hand};
use crate::browser::main_thread::after;
use crate::browser::tools::Level;
use crate::browser::view::Name;
use crate::browser::{CLOSED, PICTURE_EVENT, PagePicture, cdp, tell};

/// The browser sends up to three pictures ahead of this, so about four a second reach the interface.
const PICTURE_EVERY: Duration = Duration::from_millis(800);
const PICTURE_SIDE: u32 = 720;

const HEARD: [&str; 10] = [
    "Network.requestWillBeSent",
    "Network.responseReceived",
    "Network.loadingFinished",
    "Network.loadingFailed",
    "Runtime.consoleAPICalled",
    "Runtime.exceptionThrown",
    "Log.entryAdded",
    "Page.javascriptDialogOpening",
    "Page.fileChooserOpened",
    "Page.screencastFrame",
];

impl Pages {
    pub fn work_in(&mut self, id: &str) -> Result<(), String> {
        let page = self.pages.get_mut(id).ok_or(CLOSED)?;
        let core = page.core().ok_or("This page has stopped. Reload it.")?;
        if page.work.is_on {
            return Ok(());
        }
        page.work.is_on = true;
        if !std::mem::replace(&mut page.work.is_heard, true) {
            hear(&core, &page.name);
        }
        page.set_mouse();
        // The owner's tools have it on already, and keep what comes.
        let is_told = page.tools.level == Level::All;
        for (method, params) in [
            // Only what is told of a request is wanted, not what came.
            (
                "Network.enable",
                json!({ "maxTotalBufferSize": 1000, "maxResourceBufferSize": 1000 }),
            ),
            (
                "Emulation.setFocusEmulationEnabled",
                json!({ "enabled": true }),
            ),
        ] {
            if method != "Network.enable" || !is_told {
                cdp::call(&core, method, params, |_| ());
            }
        }
        self.lay_out();
        self.refresh(id);
        self.picture(id);
        Ok(())
    }

    pub fn rest_from(&mut self, id: &str) {
        let Some(page) = self.pages.get_mut(id) else {
            return;
        };
        if !std::mem::take(&mut page.work.is_on) {
            return;
        }
        page.work.turn += 1;
        let is_told = page.tools.level == Level::All;
        if let Some(core) = page.core() {
            call_hand(&core, page.work.next_ref, "rest()", |_| ());
            page.set_mouse();
            for (method, params) in [
                ("Page.stopScreencast", json!({})),
                (
                    "Page.setInterceptFileChooserDialog",
                    json!({ "enabled": false }),
                ),
                ("Network.disable", json!({})),
                (
                    "Emulation.setFocusEmulationEnabled",
                    json!({ "enabled": false }),
                ),
            ] {
                if method != "Network.disable" || !is_told {
                    cdp::call(&core, method, params, |_| ());
                }
            }
        }
        self.lay_out();
        self.refresh(id);
    }

    /// The one page the interface wants pictures of.
    pub fn show_pictures_of(&mut self, id: Option<String>) {
        if self.pictured == id {
            return;
        }
        let before = std::mem::replace(&mut self.pictured, id);
        if let Some(core) = before.and_then(|id| self.core(&id)) {
            cdp::call(&core, "Page.stopScreencast", json!({}), |_| ());
        }
        if let Some(id) = self.pictured.clone() {
            self.picture(&id);
        }
    }

    /// Asked again the browser sends one at once, also when nothing moves.
    pub fn picture(&self, id: &str) {
        let Some(page) = self.pages.get(id).filter(|page| page.work.is_on) else {
            return;
        };
        if self.pictured.as_deref() == Some(id)
            && let Some(core) = page.core()
        {
            let wanted = json!({
                "format": "jpeg",
                "quality": 60,
                "maxWidth": PICTURE_SIDE,
                "maxHeight": PICTURE_SIDE,
            });
            cdp::call(&core, "Page.startScreencast", wanted, |_| ());
        }
    }

    fn heard(&mut self, id: &str, event: &str, told: &Value) {
        let Some(page) = self.pages.get_mut(id) else {
            return;
        };
        let Some(core) = page.core() else { return };
        match event {
            "Page.screencastFrame" => {
                if let Some(data) = told["data"].as_str() {
                    let picture = PagePicture {
                        id: id.into(),
                        data: data.into(),
                    };
                    tell(&self.app, PICTURE_EVENT, picture);
                }
                let session = json!({ "sessionId": told["sessionId"] });
                after(&self.app, PICTURE_EVERY, move || {
                    cdp::call(&core, "Page.screencastFrameAck", session, |_| ());
                });
            }
            "Page.javascriptDialogOpening" if page.work.is_on => answer_dialog(page, &core, told),
            "Page.fileChooserOpened" => {
                let own = id.to_string();
                name_node(
                    &core,
                    told["backendNodeId"].clone(),
                    page.work.next_ref,
                    move |name| {
                        here(move |pages| {
                            if let Some(page) = pages.pages.get_mut(&own) {
                                page.work.note(format!(
                                    "The page asks for a file: type its full path into {name}."
                                ));
                            }
                        });
                    },
                );
            }
            _ if event.starts_with("Network.") => page.work.network(event, told),
            "Page.javascriptDialogOpening" => {}
            _ => page.work.word(event, told),
        }
    }
}

fn answer_dialog(page: &mut crate::browser::page::Page, core: &ICoreWebView2, told: &Value) {
    let kind = told["type"].as_str().unwrap_or_default();
    let accept = kind == "alert" || page.work.says_yes;
    // On one line and in its quotes, so that a page cannot write words that seem to be Feresa's.
    let said = told["message"].as_str().unwrap_or_default();
    let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
    let said = crate::browser::claude::short(&said.replace('"', "'"), 500);
    page.work.note(match (kind, accept) {
        ("alert", _) => format!("The page said: \"{said}\"."),
        ("beforeunload", false) => "The page warned that something on it is not saved, and was kept open. To leave it all the same, do it again with text yes.".into(),
        (_, false) => format!("The page asked \"{said}\" and got a No. For a Yes, do it again with text yes."),
        (_, true) => format!("The page asked \"{said}\" and got a Yes."),
    });
    cdp::call(
        core,
        "Page.handleJavaScriptDialog",
        json!({ "accept": accept }),
        |_| (),
    );
}

/// Gives `then` how Claude can name an element that the protocol knows by a number.
fn name_node(
    core: &ICoreWebView2,
    node: Value,
    next_ref: u64,
    then: impl FnOnce(String) + 'static,
) {
    let page = core.clone();
    crate::browser::claude::hands_world(core, move |world| {
        let Ok(world) = world else { return };
        let ask = json!({ "backendNodeId": node, "executionContextId": world });
        let again = page.clone();
        cdp::call(&page, "DOM.resolveNode", ask, move |found| {
            let Ok(found) = found else { return };
            let ask = json!({
                "objectId": found["object"]["objectId"],
                "functionDeclaration": format!("function () {{ return ({HAND})({next_ref}).nameOf(this); }}"),
                "returnByValue": true,
            });
            cdp::call(&again, "Runtime.callFunctionOn", ask, move |name| {
                if let Some(name) = name
                    .ok()
                    .as_ref()
                    .and_then(|name| name["result"]["value"].as_str())
                {
                    then(name.into());
                }
            });
        });
    });
}

fn hear(core: &ICoreWebView2, name: &Name) {
    for event in HEARD {
        let name = name.clone();
        let heard = cdp::hear(core, event, move |told| {
            let id = name.now();
            here(move |pages| pages.heard(&id, event, &told));
        });
        if let Err(err) = heard {
            eprintln!("a page's {event} cannot be heard: {err}");
        }
    }
}
