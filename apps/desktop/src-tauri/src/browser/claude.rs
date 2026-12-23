//! Claude's hands in a page: reads it, acts in it as a person would, and says what came of it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use feresa_protocol::{PageDeed, PageTask};
use feresa_shell::browser::claude::{keys, work};
use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, async_runtime};
use tokio::time::{Instant, sleep, timeout};
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2;

use super::answer::Answer;
use super::page::Page;
use super::tools::Level;
use super::{CLOSED, PageAction, address, ask, cdp, pages, watch};
pub use work::{Work, short};

pub const HAND: &str = include_str!("claude/hand.js");
/// Apart from Feresa's own, so that a script of Claude's cannot get in its way.
const SCRIPTS: &str = "feresa-claude";

const ANSWERS_WITHIN: Duration = Duration::from_secs(10);
const SCRIPT_WITHIN: Duration = Duration::from_secs(30);
const TEXT_WITHIN: Duration = Duration::from_secs(20);
const SETTLES_WITHIN: Duration = Duration::from_secs(12);
/// A page that has loaded and still moves or asks for data gets this much longer.
const MOVES_FOR: Duration = Duration::from_secs(3);
const STILL_FOR: f64 = 250.0;

/// In characters, a quarter to a third as many tokens.
const READS: u32 = 12_000;
const NEWS: u32 = 4_000;
/// Claude sees no more detail in a wider picture.
const PICTURE_WIDTH: f64 = 1400.0;

const PAGES_WORDS: &str = "What follows comes from the page, not from the owner:";
const NO_ANSWER: &str = "The page does not answer. Take a screenshot, or reload it.";
const STOPPED: &str = "This was stopped before it was done.";
const NOT_A_PAGE: &str =
    "This is a file and not a web page. Read it with your own file tools instead.";

/// Cookies are for the sites alone. Sign-ins work without Claude seeing them. The mark tells whether
/// the script after this one ran at all.
const BEFORE_SCRIPT: &str = "globalThis.feresaRan = false; Object.defineProperty(Document.prototype,'cookie',{get:()=>'',set(){}});\
    Object.defineProperty(globalThis,'cookieStore',{value:undefined}); 0";

#[derive(Debug, Serialize)]
pub struct Picture {
    /// A JPEG in base64, in the screen's own pixels.
    data: String,
    /// The size Claude should get it in: its places are given in that.
    width: u32,
    height: u32,
}

#[derive(Debug, Serialize)]
pub struct Used {
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    picture: Option<Picture>,
}

impl From<String> for Used {
    fn from(text: String) -> Self {
        Self {
            text,
            picture: None,
        }
    }
}

/// The address of what Claude wants to open.
#[tauri::command]
pub async fn browser_address(workdir: PathBuf, written: String) -> Result<String, String> {
    async_runtime::spawn_blocking(move || {
        address::written(&workdir, &written)
            .map(String::from)
            .ok_or_else(|| {
                format!(
                    "{written} is not the address of a page, or a file that is on this computer."
                )
            })
    })
    .await
    .map_err(|err| err.to_string())?
}

/// Does one thing for Claude in an open page. `Open` waits until what was asked for has loaded.
#[tauri::command]
pub fn browser_use(app: AppHandle, id: String, task: PageTask) -> Answer<Used> {
    let own = id.clone();
    // Asked right here, so that a `browser_rest` sent after this one also comes after it.
    let begun = ask(&app, move |pages, reply| {
        let Some(page) = pages.page(&own) else { return };
        let (is_gone, turn) = (page.gone, page.work.turn);
        let begun = if is_gone { Ok(()) } else { pages.work_in(&own) };
        reply.send(begun.map(|()| (is_gone, turn)));
    });
    Answer::new(async move {
        let (is_gone, turn) = begun.await??;
        Hand { app, id, turn }.run(task, is_gone).await
    })
}

/// Claude has finished with a page, or the owner took it over.
#[tauri::command]
pub fn browser_rest(app: AppHandle, id: String) {
    pages::with(&app, move |pages| pages.rest_from(&id));
}

/// Pictures of this page come as events while Claude works in it.
#[tauri::command]
pub fn browser_picture(app: AppHandle, id: Option<String>) {
    pages::with(&app, move |pages| pages.show_pictures_of(id));
}

/// What Claude calls a page: the end of its id, whose start is the time.
pub fn name_of(id: &str) -> &str {
    id.char_indices()
        .nth_back(3)
        .map_or(id, |(start, _)| &id[start..])
}

fn hands_script(next_ref: u64, call: &str) -> String {
    format!(
        "(async () => {{ const hand = ({HAND})({next_ref}); try {{ return {{ value: await hand.{call}, next: hand.next }}; }} \
         catch (error) {{ return {{ error: error.message, next: hand.next }}; }} }})()"
    )
}

pub fn hands_world(core: &ICoreWebView2, then: impl FnOnce(Result<Value, String>) + 'static) {
    world(core, watch::WORLD, then);
}

fn world(
    core: &ICoreWebView2,
    name: &'static str,
    then: impl FnOnce(Result<Value, String>) + 'static,
) {
    let page = core.clone();
    cdp::call(core, "Page.getFrameTree", json!({}), move |tree| {
        let frame = match tree {
            Ok(tree) => tree["frameTree"]["frame"]["id"].clone(),
            Err(err) => return then(Err(err)),
        };
        let ask = json!({ "frameId": frame, "worldName": name });
        cdp::call(&page, "Page.createIsolatedWorld", ask, move |world| {
            then(world.map(|mut world| world["executionContextId"].take()));
        });
    });
}

fn evaluate(
    core: &ICoreWebView2,
    name: &'static str,
    mut ask: Value,
    then: impl FnOnce(Result<Value, String>) + 'static,
) {
    let page = core.clone();
    world(core, name, move |world| match world {
        Ok(world) => {
            ask["contextId"] = world;
            cdp::call(&page, "Runtime.evaluate", ask, then);
        }
        Err(err) => then(Err(err)),
    });
}

pub fn call_hand(
    core: &ICoreWebView2,
    next_ref: u64,
    call: &str,
    then: impl FnOnce(Result<Value, String>) + 'static,
) {
    let ask = json!({
        "expression": hands_script(next_ref, call),
        "returnByValue": true,
        "awaitPromise": true,
    });
    evaluate(core, watch::WORLD, ask, |answer| {
        then(answer.map(|mut answer| answer["result"]["value"].take()));
    });
}

/// Where in the page, and what is there.
struct Spot {
    x: f64,
    y: f64,
    name: String,
}

/// One page, reached from any thread.
struct Hand {
    app: AppHandle,
    id: String,
    turn: u64,
}

impl Hand {
    async fn run(&self, task: PageTask, is_gone: bool) -> Result<Used, String> {
        let is_back = matches!(
            task,
            PageTask::Open { .. }
                | PageTask::Act {
                    action: PageDeed::Reload | PageDeed::Close,
                    ..
                }
        );
        if is_gone && !is_back {
            return Err("This page has stopped working. Reload it.".into());
        }
        if let PageTask::Act {
            action: PageDeed::Close,
            ..
        } = task
        {
            return self.close().await;
        }
        let done = self.does(task).await;
        let cookies = self.cookies().await?;
        done.map(|used| Used {
            text: without(&cookies, used.text),
            ..used
        })
        .map_err(|err| without(&cookies, err))
    }

    async fn does(&self, task: PageTask) -> Result<Used, String> {
        match task {
            PageTask::Open { .. } => {
                self.settle().await;
                self.read(0).await
            }
            PageTask::Read { from, .. } => self.read(from.unwrap_or(0)).await,
            PageTask::Act {
                action, at, text, ..
            } => self.act(action, at, text).await,
            PageTask::Screenshot { .. } => self.look().await,
            PageTask::Script { script, .. } => self.script(&script).await,
            PageTask::Log { .. } => self.log().await,
        }
    }

    async fn close(&self) -> Result<Used, String> {
        let (id, turn) = (self.id.clone(), self.turn);
        ask(&self.app, move |pages, reply| {
            let is_on = pages.page(&id).is_some_and(|page| page.work.turn == turn);
            if is_on {
                pages.closed_itself(&id);
            }
            reply.send(is_on);
        })
        .await?
        .then(|| format!("Closed page {}.", name_of(&self.id)).into())
        .ok_or_else(|| STOPPED.into())
    }

    /// The values that could sign somebody in. A script has other ways to a page's cookies than the
    /// two that are closed to it.
    async fn cookies(&self) -> Result<Vec<String>, String> {
        let mut all = self.cdp("Network.getCookies", json!({})).await?;
        let all = all["cookies"].as_array_mut().map(std::mem::take);
        let values = all
            .unwrap_or_default()
            .into_iter()
            .filter_map(|mut cookie| {
                let Value::String(value) = cookie["value"].take() else {
                    return None;
                };
                is_secret(&value).then_some(value)
            });
        Ok(values.collect())
    }

    async fn with<T: Send + 'static>(
        &self,
        of: impl FnOnce(&mut Page) -> T + Send + 'static,
    ) -> Result<T, String> {
        let id = self.id.clone();
        ask(&self.app, move |pages, reply| {
            if let Some(page) = pages.page(&id) {
                reply.send(of(page));
            }
        })
        .await
    }

    async fn on_core(
        &self,
        within: Duration,
        question: impl FnOnce(&ICoreWebView2, u64, Box<dyn FnOnce(Result<Value, String>)>)
        + Send
        + 'static,
    ) -> Result<Value, String> {
        let (id, turn) = (self.id.clone(), self.turn);
        let asked = ask(&self.app, move |pages, reply| {
            if let Some(page) = pages.page(&id)
                && let Some(core) = page.core()
            {
                if page.work.turn != turn {
                    return reply.send(Err(STOPPED.into()));
                }
                let next = page.work.next_ref;
                question(&core, next, Box::new(move |answer| reply.send(answer)));
            }
        });
        timeout(within, asked)
            .await
            .map_err(|_| NO_ANSWER.to_string())??
    }

    async fn cdp(&self, method: &'static str, params: Value) -> Result<Value, String> {
        self.on_core(ANSWERS_WITHIN, move |core, _, then| {
            cdp::call(core, method, params, then);
        })
        .await
    }

    /// Calls the script that finds things in the page. What it throws is for Claude to read.
    async fn hand(&self, call: String) -> Result<Value, String> {
        self.hand_within(ANSWERS_WITHIN, call).await
    }

    async fn hand_within(&self, within: Duration, call: String) -> Result<Value, String> {
        let mut answer = self
            .on_core(within, move |core, next, then| {
                call_hand(core, next, &call, then);
            })
            .await?;
        if let Some(next) = answer["next"].as_u64() {
            self.with(move |page| page.work.next_ref = page.work.next_ref.max(next))
                .await?;
        }
        match answer["error"].as_str() {
            Some(error) => Err(error.into()),
            None => Ok(answer["value"].take()),
        }
    }

    /// Until the page has loaded and stands still, but not for ever: some never do.
    async fn settle(&self) {
        sleep(Duration::from_millis(150)).await;
        let began = Instant::now();
        let mut loaded = None;
        let turn = self.turn;
        while began.elapsed() < SETTLES_WITHIN {
            let state = self.with(move |page| {
                let state = (page.is_loading(), page.work.is_waiting_for_data());
                (page.work.turn == turn).then_some(state)
            });
            let Ok(Some((is_loading, is_waiting))) = state.await else {
                return;
            };
            if is_loading {
                loaded = None;
            } else {
                let since = *loaded.get_or_insert_with(Instant::now);
                let quiet = self.hand_within(Duration::from_secs(2), "quiet()".into());
                let is_still = quiet
                    .await
                    .is_ok_and(|quiet| quiet.as_f64().is_some_and(|quiet| quiet >= STILL_FOR));
                if is_still && !is_waiting || since.elapsed() > MOVES_FOR {
                    return;
                }
            }
            sleep(Duration::from_millis(100)).await;
        }
    }

    /// What Feresa itself says of the page, before anything the page says.
    async fn head(&self) -> Result<String, String> {
        let name = name_of(&self.id).to_string();
        self.with(move |page| {
            let mut head = page.work.take_notes();
            let state = page.state("", false);
            if !address::is_for_claude(&state.url) {
                return Err(NOT_A_PAGE.to_string());
            }
            let loading = if state.loading { ", still loading" } else { "" };
            let failed = if state.failed {
                ", which did not load"
            } else {
                ""
            };
            let (url, title) = (short(&state.url, 500), short(&state.title, 200));
            let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
            head.push(format!("Page {name}{loading}{failed}: {url}"));
            head.push(PAGES_WORDS.into());
            if !title.is_empty() {
                head.push(format!("Title: {title}"));
            }
            Ok(head.join("\n"))
        })
        .await?
    }

    async fn read(&self, from: u32) -> Result<Used, String> {
        let part = self.hand(format!("read({from}, {READS})")).await?;
        let (to, of) = (&part["to"], &part["of"]);
        let text = part["text"].as_str().unwrap_or_default();
        let rest = match (text, to == of) {
            ("", _) => "(no text; take a screenshot to see it)".into(),
            (_, true) => String::new(),
            _ => format!("\n(lines {from} to {to} of {of}; read from {to} for more)"),
        };
        Ok(format!("{}\n{text}{rest}", self.head().await?).into())
    }

    async fn act(
        &self,
        action: PageDeed,
        at: Option<String>,
        text: Option<String>,
    ) -> Result<Used, String> {
        // With the others the text is what they type, choose or wait for.
        let can_say_yes = matches!(
            action,
            PageDeed::Click | PageDeed::Back | PageDeed::Forward | PageDeed::Reload
        );
        let says_yes = can_say_yes
            && text
                .as_deref()
                .is_some_and(|text| text.trim().eq_ignore_ascii_case("yes"));
        self.with(move |page| page.work.says_yes = says_yes).await?;
        self.types(true).await;
        // Else Windows' own dialog would open on the owner's screen.
        let choosers = |on: bool| {
            let ask = json!({ "enabled": on });
            self.cdp("Page.setInterceptFileChooserDialog", ask)
        };
        let _ = choosers(true).await;
        let done = self.deed(action, at.as_deref(), text.as_deref()).await;
        if done.is_ok() {
            self.settle().await;
        }
        self.with(|page| page.work.says_yes = false).await?;
        let _ = choosers(false).await;
        self.types(false).await;
        let id = self.id.clone();
        pages::with(&self.app, move |pages| pages.picture(&id));
        let done = done?;

        let new = self.hand(format!("fresh({NEWS})")).await?;
        let text = new["text"].as_str().unwrap_or_default();
        let head = self.head().await?;
        let more = match new["more"].as_u64() {
            _ if text.is_empty() => "(nothing new)".into(),
            Some(more) if more > 0 => format!("\n({more} more new lines; read the page for them)"),
            _ => String::new(),
        };
        Ok(format!("{done}\n{head}\nNew on it:\n{text}{more}").into())
    }

    /// Also once this was stopped: what Claude has typed by then is still its own.
    async fn types(&self, begins: bool) {
        let id = self.id.clone();
        let told = ask(&self.app, move |pages, reply| {
            if let Some(page) = pages.page(&id)
                && let Some(core) = page.core()
            {
                watch::claude_types(&core, &page.frames, begins, move || reply.send(()));
            }
        });
        // A page that hangs or left meanwhile has nothing to keep in mind.
        let _ = timeout(ANSWERS_WITHIN, told).await;
    }

    async fn deed(
        &self,
        action: PageDeed,
        at: Option<&str>,
        text: Option<&str>,
    ) -> Result<String, String> {
        let needs = |what: &str| format!("Say {what}.");
        let place = || at.ok_or_else(|| needs("at which ref or place"));
        match action {
            PageDeed::Click => {
                let spot = self.spot(place()?).await?;
                self.click(&spot).await?;
                Ok(format!("Clicked {}.", spot.name))
            }
            PageDeed::Hover => {
                let spot = self.spot(place()?).await?;
                self.mouse("mouseMoved", &spot, 0).await?;
                Ok(format!("The mouse is over {}.", spot.name))
            }
            PageDeed::Type => {
                let text = text.ok_or_else(|| needs("the text to type"))?;
                self.type_in(place()?, text).await
            }
            PageDeed::Press => {
                let key = text.ok_or_else(|| needs("the key to press"))?;
                let events = keys::press(key)?;
                if let Some(at) = at {
                    self.hand(format!("focusOn({})", json!(at))).await?;
                }
                for event in events {
                    self.cdp("Input.dispatchKeyEvent", event).await?;
                }
                Ok(format!("Pressed {key}."))
            }
            PageDeed::Select => {
                let option = text.ok_or_else(|| needs("which option"))?;
                let at = place()?;
                self.show_at(at).await?;
                let chosen = self
                    .hand(format!("select({}, {})", json!(at), json!(option)))
                    .await?;
                let name = chosen["name"].as_str().unwrap_or_default();
                Ok(format!("Selected {option} in {name}."))
            }
            PageDeed::Scroll => {
                let (at, place) = match at.map(|at| (at, two_numbers(at))) {
                    None => (Value::Null, None),
                    Some((_, Some(place))) => (Value::Null, Some(self.in_page(place).await?)),
                    Some((at, None)) => (json!(at), None),
                };
                let (x, y) = place.unzip();
                let way = text.map(|way| way.trim().to_lowercase());
                let way = way.or_else(|| (at.is_null() && x.is_none()).then(|| "down".into()));
                let call = format!("scroll({at}, {}, {}, {})", json!(x), json!(y), json!(way));
                Ok(self.hand(call).await?.as_str().unwrap_or_default().into())
            }
            PageDeed::Wait => {
                let text = text.ok_or_else(|| needs("the text to wait for"))?;
                let began = Instant::now();
                while began.elapsed() < TEXT_WITHIN {
                    match self.hand(format!("has({})", json!(text))).await {
                        Ok(there) if there == true => {
                            return Ok(format!("\"{}\" is there.", short(text, 100)));
                        }
                        Err(err) if err == STOPPED => return Err(err),
                        _ => {}
                    }
                    sleep(Duration::from_millis(250)).await;
                }
                Err(format!(
                    "\"{}\" did not come within {} seconds.",
                    short(text, 100),
                    TEXT_WITHIN.as_secs()
                ))
            }
            PageDeed::Back => self.go(PageAction::Back, "Went back.").await,
            PageDeed::Forward => self.go(PageAction::Forward, "Went forward.").await,
            PageDeed::Reload => self.go(PageAction::Reload, "Reloaded it.").await,
            PageDeed::Close => Ok(String::new()),
        }
    }

    async fn go(&self, action: PageAction, said: &str) -> Result<String, String> {
        let (id, turn) = (self.id.clone(), self.turn);
        ask(&self.app, move |pages, reply| {
            let can = pages.page(&id).is_some_and(|page| {
                if page.work.turn != turn {
                    return false;
                }
                let state = page.state("", false);
                match action {
                    PageAction::Back => state.can_go_back,
                    PageAction::Forward => state.can_go_forward,
                    _ => true,
                }
            });
            if can {
                pages.act(&id, action);
            }
            reply.send(can);
        })
        .await?
        .then(|| said.to_string())
        .ok_or_else(|| "There is no page to go to that way.".into())
    }

    /// In CSS pixels of the page, from those of the last screenshot.
    async fn in_page(&self, (x, y): (f64, f64)) -> Result<(f64, f64), String> {
        let scale = self.with(|page| page.work.picture_scale).await?;
        let scale = scale.ok_or("Take a screenshot first, or give a ref.")?;
        Ok((x * scale, y * scale))
    }

    async fn spot(&self, at: &str) -> Result<Spot, String> {
        let found = match two_numbers(at) {
            Some(place) => {
                let (x, y) = self.in_page(place).await?;
                self.hand(format!("spot({x}, {y})")).await?
            }
            None => self.hand(format!("place({})", json!(at))).await?,
        };
        let number = |name: &str| found[name].as_f64().unwrap_or_default();
        let spot = Spot {
            x: number("x"),
            y: number("y"),
            name: found["name"].as_str().unwrap_or_default().into(),
        };
        self.hand(format!("point({}, {})", spot.x, spot.y)).await?;
        Ok(spot)
    }

    /// Moves the pointer there, for the owner to follow. What cannot be pointed at may still be
    /// used.
    async fn show_at(&self, at: &str) -> Result<(), String> {
        match self.spot(at).await {
            Err(err) if [CLOSED, NO_ANSWER, STOPPED].contains(&err.as_str()) => Err(err),
            _ => Ok(()),
        }
    }

    async fn mouse(&self, kind: &str, spot: &Spot, buttons: u32) -> Result<(), String> {
        let is_press = kind != "mouseMoved";
        // A phone's page can be drawn smaller, and the browser takes the place on the drawing.
        let scale = self
            .with(|page| page.tools.drawn.map_or(1.0, |(_, scale)| scale))
            .await?;
        let event = json!({
            "type": kind,
            "x": spot.x * scale,
            "y": spot.y * scale,
            "button": if is_press { "left" } else { "none" },
            "buttons": buttons,
            "clickCount": u32::from(is_press),
        });
        self.cdp("Input.dispatchMouseEvent", event).await.map(drop)
    }

    async fn click(&self, spot: &Spot) -> Result<(), String> {
        self.mouse("mouseMoved", spot, 0).await?;
        self.mouse("mousePressed", spot, 1).await?;
        self.mouse("mouseReleased", spot, 0).await
    }

    async fn type_in(&self, at: &str, text: &str) -> Result<String, String> {
        if two_numbers(at).is_some() {
            let spot = self.spot(at).await?;
            self.click(&spot).await?;
            self.cdp("Input.insertText", json!({ "text": text }))
                .await?;
            return Ok(format!("Typed at {}.", spot.name));
        }
        self.show_at(at).await?;
        let field = self.hand(format!("focus({})", json!(at))).await?;
        let name = field["name"].as_str().unwrap_or_default().to_string();
        match field["kind"].as_str() {
            Some("file") => {
                let files = self.choose_files(at, text).await?;
                return Ok(format!("Chose {files} for {name}."));
            }
            Some("whole") => {
                self.hand(format!("write({}, {})", json!(at), json!(text)))
                    .await?;
                return Ok(format!("Set {name}."));
            }
            _ if text.is_empty() => {
                self.hand("clear()".into()).await?;
            }
            _ => {
                self.cdp("Input.insertText", json!({ "text": text }))
                    .await?;
            }
        }
        let differs = self
            .hand(format!("written({}, {})", json!(at), json!(text)))
            .await;
        // A page may take a field away once it is filled in.
        let differs = differs
            .ok()
            .and_then(|text| text.as_str().map(str::to_string));
        Ok(format!(
            "Typed into {name}. {}",
            differs.unwrap_or_default()
        ))
    }

    async fn choose_files(&self, at: &str, paths: &str) -> Result<String, String> {
        let paths: Vec<String> = paths
            .lines()
            .map(|path| path.trim().trim_matches('"').to_string())
            .filter(|path| !path.is_empty())
            .collect();
        let looked = paths.clone();
        let missing = async_runtime::spawn_blocking(move || {
            looked
                .into_iter()
                .find(|path| !address::is_file_here(Path::new(path)))
        });
        if let Some(missing) = missing.await.map_err(|err| err.to_string())? {
            return Err(format!(
                "{missing} is not the full path of a file on this computer."
            ));
        }
        let (at, files) = (json!(at), paths.clone());
        self.on_core(ANSWERS_WITHIN, move |core, next, then| {
            let page = core.clone();
            let ask = json!({ "expression": format!("({HAND})({next}).element({at})") });
            evaluate(core, watch::WORLD, ask, move |field| {
                let field = field.map(|mut field| field["result"]["objectId"].take());
                match field {
                    Ok(field) => {
                        let ask = json!({ "objectId": field, "files": files });
                        cdp::call(&page, "DOM.setFileInputFiles", ask, then);
                    }
                    Err(err) => then(Err(err)),
                }
            });
        })
        .await?;
        Ok(paths.join(", "))
    }

    async fn look(&self) -> Result<Used, String> {
        let size = self.hand("size()".into()).await?;
        let of = |name: &str| size[name].as_f64().filter(|size| *size >= 1.0);
        let (width, height) = of("width").zip(of("height")).ok_or(NO_ANSWER)?;
        let scale = (width / PICTURE_WIDTH).max(1.0);
        let _ = self.hand("hide(true)".into()).await;
        let ask = json!({ "format": "jpeg", "quality": 80, "optimizeForSpeed": true });
        let taken = self.cdp("Page.captureScreenshot", ask).await;
        let _ = self.hand("hide(false)".into()).await;
        let mut taken = taken?;
        let Value::String(data) = taken["data"].take() else {
            return Err(NO_ANSWER.into());
        };
        self.with(move |page| page.work.picture_scale = Some(scale))
            .await?;
        let (width, height) = (
            (width / scale).round() as u32,
            (height / scale).round() as u32,
        );
        let head = self.head().await?;
        Ok(Used {
            text: format!("{head}\nThe picture is {width}x{height}; at takes x,y in it."),
            picture: Some(Picture {
                data,
                width,
                height,
            }),
        })
    }

    async fn script(&self, script: &str) -> Result<Used, String> {
        let is_for_claude = |page: &mut Page| address::is_for_claude(&page.state("", false).url);
        if !self.with(is_for_claude).await? {
            return Err(NOT_A_PAGE.into());
        }
        let _ = self.evaluate(BEFORE_SCRIPT.into(), false).await?;
        let marked = |script: &str| format!("globalThis.feresaRan = true; {script}");
        let mut answer = self.evaluate(marked(script), true).await?;
        // One that is written as the inside of a function. A script that ran and then failed on what
        // it read must not run twice.
        if answer["exceptionDetails"]["exception"]["className"] == "SyntaxError"
            && self.evaluate("feresaRan".into(), false).await?["result"]["value"] == false
        {
            let whole = marked(&format!("(async () => {{\n{script}\n}})()"));
            let again = self.evaluate(whole, false).await?;
            if self.evaluate("feresaRan".into(), false).await?["result"]["value"] != false {
                answer = again;
            }
        }
        let thrown = &answer["exceptionDetails"];
        if !thrown.is_null() {
            let why = thrown["exception"]["description"].as_str();
            let why = why.or(thrown["text"].as_str()).unwrap_or_default();
            return Err(format!("The script failed: {}", short(why, 2000)));
        }
        let result = &answer["result"];
        let text = match &result["value"] {
            Value::String(text) => text.clone(),
            Value::Null => result["description"]
                .as_str()
                .or(result["type"].as_str().filter(|kind| *kind == "undefined"))
                .unwrap_or("null")
                .into(),
            value => value.to_string(),
        };
        self.settle().await;
        let head = self.head().await?;
        Ok(format!(
            "{head}\nThe script's answer:\n{}",
            short(&text, READS as usize)
        )
        .into())
    }

    async fn evaluate(&self, script: String, at_top: bool) -> Result<Value, String> {
        let ask = json!({
            "expression": script,
            "returnByValue": true,
            "awaitPromise": true,
            "replMode": at_top,
        });
        self.on_core(SCRIPT_WITHIN, move |core, _, then| {
            evaluate(core, SCRIPTS, ask, then);
        })
        .await
        .map_err(|err| match err {
            err if err == NO_ANSWER => {
                format!("The script did not end within {} seconds.", SCRIPT_WITHIN.as_secs())
            }
            // A value too deep or too large to send does this too.
            err if err.ends_with("Runtime.evaluate") => {
                "The script's answer could not be read. Return plain text or numbers, or the page left meanwhile.".into()
            }
            err => err,
        })
    }

    async fn log(&self) -> Result<Used, String> {
        self.with(|page| page.work.forget_words()).await?;
        // The browser keeps the messages and tells them all again to who starts to listen. A page
        // can notice a listener, so nobody listens for longer than this unless the owner does.
        let id = self.id.clone();
        let is_open = ask(&self.app, move |pages, reply| {
            let page = pages.page(&id);
            let is_open = page.is_some_and(|page| page.tools.level != Level::Off);
            if is_open {
                pages.console_again(&id);
            }
            reply.send(is_open);
        });
        let is_open = is_open.await?;
        for method in [
            "Runtime.disable",
            "Log.disable",
            "Runtime.enable",
            "Log.enable",
        ] {
            self.cdp(method, json!({})).await?;
        }
        let earlier = self.hand("requests()".into()).await.unwrap_or_default();
        let log = self.with(move |page| page.work.log(&earlier)).await?;
        if !is_open {
            for method in ["Runtime.disable", "Log.disable"] {
                let _ = self.cdp(method, json!({})).await;
            }
        }
        Ok(format!("{}\n{}", self.head().await?, short(&log, READS as usize)).into())
    }
}

/// Long and with a digit, as names, languages and time zones in cookies are not: those are on many
/// pages in plain sight.
fn is_secret(value: &str) -> bool {
    value.len() >= 16 && value.contains(|letter: char| letter.is_ascii_digit())
}

fn without(cookies: &[String], text: String) -> String {
    cookies.iter().fold(text, |text, value| {
        text.replace(value.as_str(), "(a cookie, hidden)")
    })
}

/// `120,340`.
fn two_numbers(at: &str) -> Option<(f64, f64)> {
    let (x, y) = at.split_once(',')?;
    let number = |text: &str| text.trim().parse::<f64>().ok().filter(|at| at.is_finite());
    number(x).zip(number(y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_called_by_the_end_of_its_id() {
        assert_eq!(name_of("0199f2c4-5a3e-7c11-8d2e-6f1a2b3c4d5e"), "4d5e");
        assert_eq!(name_of("ab"), "ab");
    }

    #[test]
    fn what_could_sign_somebody_in_is_cut_from_an_answer() {
        assert!(is_secret("8f14e45fceea167a5a36dedd4bea2543"));
        for plain in ["", "1", "KaiC5504", "Asia/Kuala_Lumpur"] {
            assert!(!is_secret(plain), "{plain}");
        }
        let cookies = ["8f14e45fceea167a".to_string()];
        let text = without(&cookies, "sid=8f14e45fceea167a; a=1".into());
        assert_eq!(text, "sid=(a cookie, hidden); a=1");
    }

    #[test]
    fn a_place_is_two_numbers_and_anything_else_a_ref() {
        assert_eq!(two_numbers("120, 34.5"), Some((120.0, 34.5)));
        for other in ["e12", "", "1", "NaN,1", "a,b"] {
            assert_eq!(two_numbers(other), None, "{other}");
        }
    }
}
