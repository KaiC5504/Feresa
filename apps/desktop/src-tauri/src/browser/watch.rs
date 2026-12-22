//! Asks a page what an update would take from it, in a script world of Feresa's own that the page
//! can neither see nor change.

use std::cell::Cell;
use std::rc::Rc;

use serde::Deserialize;
use serde_json::{Value, json};
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2;

use super::cdp::call_in;
use super::main_thread::Last;

/// Running it first starts the listening, which lasts as long as the document. A field an app
/// empties once it has sent the text no longer counts.
const LOOK: &str = r#"(() => {
  const watch = (globalThis.feresa ??= (() => {
    const typed = new Set();
    const other = ["button", "checkbox", "color", "file", "hidden", "image", "radio", "range", "reset", "submit"];
    addEventListener("input", (event) => {
      const at = event.composedPath()[0];
      if (!event.isTrusted || !(at instanceof HTMLElement)) return;
      if (at.isContentEditable || at instanceof HTMLTextAreaElement || (at instanceof HTMLInputElement && !other.includes(at.type))) typed.add(at);
    }, true);
    addEventListener("submit", (event) => {
      for (const field of event.target.elements ?? []) typed.delete(field);
    }, true);
    return { typed };
  })());
  const holds = (field) => field.isConnected && (field.value ?? field.textContent) !== (field.defaultValue ?? "");
  return {
    typed: [...watch.typed].some(holds),
    playing: [...document.querySelectorAll("video")].some((video) => !video.paused && !video.ended),
    scroll: scrollY,
  };
})()"#;

pub const WORLD: &str = "feresa";

#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct Watched {
    pub typed: bool,
    pub playing: bool,
    /// How far down the page itself is, not a frame in it.
    pub scroll: f64,
}

/// Listens in every document from its start, of the page or of one frame by its session.
pub fn listen(view: &ICoreWebView2, session: &str) {
    let script = json!({ "source": LOOK, "worldName": WORLD });
    call_in(view, session, "Page.enable", json!({}), |_| ());
    call_in(
        view,
        session,
        "Page.addScriptToEvaluateOnNewDocument",
        script,
        |_| (),
    );
    // The document that is there already may have started before this.
    look_in(view, session, &Sum::default(), &Last::new(|| ()));
}

/// Looks in every frame, those of other sites by their sessions, and gives `then` the sum; `None`
/// when the page itself did not answer.
pub fn look(view: &ICoreWebView2, frames: &[String], then: impl FnOnce(Option<Watched>) + 'static) {
    let sum = Rc::new(Cell::new((false, Watched::default())));
    let answered = sum.clone();
    let done = Last::new(move || {
        let (page_answered, watched) = answered.get();
        then(page_answered.then_some(watched));
    });
    for session in [""].into_iter().chain(frames.iter().map(String::as_str)) {
        look_in(view, session, &sum, &done);
    }
}

const CLAUDE_BEGINS: &str = "if (globalThis.feresa) feresa.before = new Set(feresa.typed); 0";
const CLAUDE_ENDS: &str = "for (const field of globalThis.feresa?.typed ?? []) \
    if (!feresa.before?.has(field)) feresa.typed.delete(field); 0";

/// Around what Claude does in a page: what it types is no reason for an update to wait.
pub fn claude_types(
    view: &ICoreWebView2,
    frames: &[String],
    begins: bool,
    then: impl FnOnce() + 'static,
) {
    let script = if begins { CLAUDE_BEGINS } else { CLAUDE_ENDS };
    let done = Last::new(then);
    for session in [""].into_iter().chain(frames.iter().map(String::as_str)) {
        in_frames(view, session, script, |_, _| (), &done);
    }
}

type Sum = Rc<Cell<(bool, Watched)>>;

fn look_in(view: &ICoreWebView2, session: &str, sum: &Sum, done: &Rc<Last>) {
    let sum = sum.clone();
    let hear = move |is_page, answer: Option<Value>| {
        if let Some(Ok(found)) = answer.map(Watched::deserialize) {
            let (page_answered, all) = sum.get();
            let scroll = if is_page { found.scroll } else { all.scroll };
            sum.set((
                page_answered || is_page,
                Watched {
                    typed: all.typed || found.typed,
                    playing: all.playing || found.playing,
                    scroll,
                },
            ));
        }
    };
    in_frames(view, session, LOOK, hear, done);
}

/// Runs a script in every frame of one process and lets `hear` have each value, and whether it is
/// the page's own. `done` is let go after the last.
pub fn in_frames(
    view: &ICoreWebView2,
    session: &str,
    script: &str,
    hear: impl Fn(bool, Option<Value>) + 'static,
    done: &Rc<Last>,
) {
    let (page, own, done) = (view.clone(), session.to_string(), done.clone());
    let (script, hear) = (script.to_string(), Rc::new(hear));
    call_in(view, session, "Page.getFrameTree", json!({}), move |tree| {
        let Ok(tree) = tree else {
            hear(own.is_empty(), None);
            return;
        };
        let mut waiting = vec![(&tree["frameTree"], own.is_empty())];
        while let Some((branch, is_page)) = waiting.pop() {
            let inside = branch["childFrames"].as_array().into_iter().flatten();
            waiting.extend(inside.map(|frame| (frame, false)));
            let Some(frame) = branch["frame"]["id"].as_str() else {
                continue;
            };
            let (hear, done) = (hear.clone(), done.clone());
            run_in(&page, &own, frame, script.clone(), move |answer| {
                hear(is_page, answer);
                drop(done);
            });
        }
        drop(done);
    });
}

/// Runs a script in Feresa's own world of one frame and gives `then` its value.
fn run_in(
    view: &ICoreWebView2,
    session: &str,
    frame: &str,
    script: String,
    then: impl FnOnce(Option<Value>) + 'static,
) {
    let (page, own) = (view.clone(), session.to_string());
    // Answers with the same world each time.
    let world = json!({ "frameId": frame, "worldName": WORLD });
    call_in(
        view,
        session,
        "Page.createIsolatedWorld",
        world,
        move |world| {
            let Ok(world) = world else {
                then(None);
                return;
            };
            let ask = json!({
                "expression": script,
                "contextId": world["executionContextId"],
                "returnByValue": true,
            });
            call_in(&page, &own, "Runtime.evaluate", ask, move |answer| {
                then(
                    answer
                        .ok()
                        .map(|mut answer| answer["result"]["value"].take()),
                );
            });
        },
    );
}

/// Scrolls a page to where it was. One that is still growing gets a little time, unless the owner
/// scrolls it meanwhile.
pub fn scroll_to(view: &ICoreWebView2, down: f64) {
    let script = format!(
        r#"((down, tries) => {{
  let last = scrollY;
  const go = () => {{
    if (scrollY !== last) return;
    scrollTo({{ top: down, behavior: "instant" }});
    last = scrollY;
    if (Math.abs(last - down) > 1 && --tries > 0) setTimeout(go, 100);
  }};
  go();
}})({down}, 30)"#
    );
    let page = view.clone();
    call_in(view, "", "Page.getFrameTree", json!({}), move |tree| {
        if let Some(frame) = tree
            .ok()
            .as_ref()
            .and_then(|tree| tree["frameTree"]["frame"]["id"].as_str())
        {
            run_in(&page, "", frame, script, |_| ());
        }
    });
}
