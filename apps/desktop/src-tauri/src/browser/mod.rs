//! The browser: web pages as native windows laid over Feresa's own.

mod answer;
mod area;
mod cdp;
pub mod claude;
mod container;
mod files;
mod find;
mod main_thread;
mod page;
mod page_text;
mod pages;
mod process;
#[cfg(test)]
mod real_window;
mod shell;
mod sign_ins;
pub mod tools;
mod view;
mod watch;

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tauri::async_runtime;
use tauri::{AppHandle, Emitter, Url};

use feresa_shell::browser::{
    address, asks, changes, cookies, downloads, fetch, keyboard, keys, zoom,
};

use answer::Answer;
use area::Rounded;
use asks::Permission;
use downloads::{Download, DownloadAction};
use main_thread::Reply;
pub use pages::{shut, waits_before_exit, window_changed, window_in_front, window_moved};

const STATE_EVENT: &str = "feresa://browser/state";
const OPENED_EVENT: &str = "feresa://browser/opened";
const CLOSED_EVENT: &str = "feresa://browser/closed";
const KEY_EVENT: &str = "feresa://browser/key";
const PRESSED_EVENT: &str = "feresa://browser/pressed";
const NOTICE_EVENT: &str = "feresa://browser/notice";
const ASK_EVENT: &str = "feresa://browser/ask";
const ASK_GONE_EVENT: &str = "feresa://browser/ask_gone";
const DOWNLOAD_EVENT: &str = "feresa://browser/download";
const PICTURE_EVENT: &str = "feresa://browser/picture";
const TOOL_EVENT: &str = "feresa://browser/tool";

const CLOSED: &str = "The page is closed.";

/// Why an update must wait for a page.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Holds {
    Claude,
    Downloading,
    Playing,
    Typed,
    Popup,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct PageState {
    id: String,
    url: String,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon: Option<String>,
    loading: bool,
    can_go_back: bool,
    can_go_forward: bool,
    zoom: f64,
    full_screen: bool,
    gone: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    failed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    holds: Option<Holds>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct OpenedPage {
    id: String,
    opener: String,
    url: String,
    behind: bool,
}

#[derive(Clone, Serialize)]
struct PagePicture {
    id: String,
    /// A JPEG in base64.
    data: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct PageKey {
    page: String,
    code: &'static str,
    ctrl: bool,
    shift: bool,
    alt: bool,
}

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct PageArea {
    #[serde(flatten)]
    at: Rounded,
    /// The developer tools stand at its right, where its corner is then square.
    #[serde(default)]
    joined: bool,
}

impl From<Rounded> for PageArea {
    fn from(at: Rounded) -> Self {
        Self { at, joined: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageAction {
    Back,
    Forward,
    Reload,
    HardReload,
    Stop,
    Devtools,
    ZoomIn,
    ZoomOut,
    ZoomReset,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct SitePermission {
    permission: Permission,
    allowed: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Matches {
    at: i32,
    of: i32,
}

fn tell<T: Serialize + Clone>(app: &AppHandle, event: &str, payload: T) {
    if let Err(err) = app.emit_to("main", event, payload) {
        eprintln!("cannot tell the interface about a page: {err}");
    }
}

fn tell_notice(app: &AppHandle, text: String) {
    tell(app, NOTICE_EVENT, text);
}

fn tell_pressed(app: &AppHandle) {
    tell(app, PRESSED_EVENT, ());
}

/// Asks the pages on the main thread, in turn with everything sent before.
fn ask<T: Send + 'static>(
    app: &AppHandle,
    question: impl FnOnce(&mut pages::Pages, Reply<T>) + Send + 'static,
) -> Answer<T> {
    let (answer, mut answered) = async_runtime::channel(1);
    pages::with(app, move |pages| question(pages, Reply::new(answer)));
    Answer::new(async move { answered.recv().await.ok_or_else(|| CLOSED.into()) })
}

/// The address can come from a chat, where one of another kind would run as a script or start a
/// program.
fn page_address(written: &str) -> Option<Url> {
    let url = Url::parse(written).ok()?;
    let is_page =
        matches!(url.scheme(), "http" | "https" | "file") || *url.as_str() == *"about:blank";
    is_page.then_some(url)
}

#[tauri::command]
pub fn browser_open(
    app: AppHandle,
    id: String,
    address: String,
    scroll: Option<f64>,
) -> Answer<()> {
    let Some(url) = page_address(&address) else {
        return Answer::new(async move { Err(format!("{address} is not the address of a page.")) });
    };
    let opened = ask(&app, move |pages, reply| {
        pages.open(id, url, false, scroll, reply);
    });
    Answer::new(async { opened.await? })
}

#[tauri::command]
pub fn browser_go(app: AppHandle, id: String, typed: String) -> Answer<()> {
    let url = address::read(&typed);
    let opened = ask(&app, move |pages, reply| {
        pages.open(id, url, true, None, reply);
    });
    Answer::new(async { opened.await? })
}

#[tauri::command]
pub fn browser_place(app: AppHandle, id: Option<String>, area: Option<PageArea>) {
    pages::with(&app, move |pages| {
        if let Some(area) = &area {
            pages.is_joined = area.joined;
        }
        pages.place(id, area.map(|area| area.at));
    });
}

#[tauri::command]
pub fn browser_focus(app: AppHandle, id: Option<String>) {
    pages::with(&app, move |pages| pages.focus(id));
}

#[tauri::command]
pub fn browser_holes(app: AppHandle, holes: Vec<Rounded>) {
    pages::with(&app, move |pages| pages.cut_holes(holes));
}

#[tauri::command]
pub fn browser_still(app: AppHandle, id: String) -> Answer<Option<String>> {
    let picture = ask(&app, move |pages, reply| pages.still(&id, reply));
    Answer::new(async { Ok(picture.await.ok().flatten()) })
}

#[tauri::command]
pub fn browser_act(app: AppHandle, id: String, action: PageAction) {
    pages::with(&app, move |pages| pages.act(&id, action));
}

#[tauri::command]
pub fn browser_find(app: AppHandle, id: String, text: String, back: bool) -> Answer<Matches> {
    ask(&app, move |pages, reply| {
        pages.find(&id, &text, back, reply);
    })
}

#[tauri::command]
pub fn browser_end_find(app: AppHandle, id: String) {
    pages::with(&app, move |pages| pages.end_find(&id));
}

#[tauri::command]
pub fn browser_close(app: AppHandle, id: String) {
    pages::with(&app, move |pages| pages.close(&id));
}

#[tauri::command]
pub async fn browser_local_pages(
    workdir: PathBuf,
    paths: Vec<String>,
) -> Result<Vec<Option<String>>, String> {
    let look = move || {
        let page = |path: &String| address::local_page(&workdir, path).map(String::from);
        paths.iter().map(page).collect()
    };
    async_runtime::spawn_blocking(look)
        .await
        .map_err(|err| err.to_string())
}

/// None for a local file.
fn host_of(site: &str) -> Result<Option<String>, String> {
    match Url::parse(site) {
        Ok(url) if url.scheme() == "file" => Ok(None),
        Ok(url) if url.has_host() => Ok(url.host_str().map(str::to_string)),
        _ => Err("That is not the address of a site.".into()),
    }
}

#[tauri::command]
pub fn browser_clear_cookies(app: AppHandle, site: Option<String>) -> Answer<()> {
    let host = match site.as_deref().map(host_of) {
        None => None,
        Some(Ok(Some(host))) => Some(host),
        // A local file has no cookies.
        Some(Ok(None)) => return Answer::new(async { Ok(()) }),
        Some(Err(err)) => return Answer::new(async { Err(err) }),
    };
    let cleared = ask(&app, move |pages, reply| pages.clear_cookies(host, reply));
    Answer::new(async { cleared.await? })
}

#[tauri::command]
pub fn browser_settle(app: AppHandle) -> Answer<HashMap<String, f64>> {
    ask(&app, |pages, reply| pages.settle(reply))
}

/// Does nothing for an ask that has ended.
#[tauri::command]
pub fn browser_answer(app: AppHandle, ask: u64, allow: bool) {
    pages::with(&app, move |pages| pages.answer(ask, allow));
}

/// Another way to write the same site is one to WebView2 too.
fn web_site(site: &str) -> Result<String, String> {
    asks::site(site)
        .filter(|site| site.starts_with("http"))
        .ok_or_else(|| format!("{site} is not a site."))
}

#[tauri::command]
pub fn browser_permissions(app: AppHandle, site: String) -> Answer<Vec<SitePermission>> {
    match web_site(&site) {
        Ok(site) => ask(&app, move |pages, reply| pages.permissions(site, reply)),
        Err(why) => Answer::new(async { Err(why) }),
    }
}

#[tauri::command]
pub fn browser_set_permission(
    app: AppHandle,
    site: String,
    permission: Permission,
    allowed: Option<bool>,
) -> Answer<()> {
    let site = match web_site(&site) {
        Ok(site) => site,
        Err(why) => return Answer::new(async { Err(why) }),
    };
    let set = ask(&app, move |pages, reply| {
        pages.set_permission(site, permission, allowed, reply);
    });
    Answer::new(async { set.await? })
}

#[tauri::command]
pub fn browser_downloads(app: AppHandle) -> Answer<Vec<Download>> {
    ask(&app, |pages, reply| pages.list_downloads(reply))
}

#[tauri::command]
pub fn browser_download_act(app: AppHandle, id: String, action: DownloadAction) -> Answer<()> {
    let done = ask(&app, move |pages, reply| {
        pages.act_on_download(id, action, reply);
    });
    Answer::new(async { done.await? })
}

/// Every download that has ended goes from the list. Their files stay.
#[tauri::command]
pub fn browser_forget_downloads(app: AppHandle) -> Answer<()> {
    let forgotten = ask(&app, pages::Pages::forget_downloads);
    Answer::new(async { forgotten.await? })
}

/// Once the window this one replaced has ended, its paused downloads are this one's.
pub fn predecessor_gone(app: &AppHandle) {
    pages::with(app, pages::Pages::tell_left);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_opens_as_it_was_written_in_a_chat() {
        for written in ["https:ex.com", r"https:\\ex.com", "HtTpS://ex.com"] {
            let url = page_address(written).unwrap();
            assert_eq!(url.as_str(), "https://ex.com/", "{written}");
        }
        for other in [
            "javascript:alert(1)",
            "vscode:x",
            "data:text/html,x",
            "ex.com",
        ] {
            assert_eq!(page_address(other), None, "{other}");
        }
    }

    #[test]
    fn only_a_site_or_a_local_file_can_be_said_to_be_cleared() {
        assert_eq!(host_of("http://a.example:81"), Ok(Some("a.example".into())));
        assert_eq!(host_of("file:///D:/a.html"), Ok(None));
        for other in ["about:blank", "null", "", "http://xn--a.example"] {
            assert!(host_of(other).is_err(), "{other}");
        }
    }

    #[test]
    fn a_local_page_opens_by_the_address_it_was_given() {
        let folder = tempfile::tempdir().unwrap();
        let name = "a b #1 100% é.html";
        std::fs::write(folder.path().join(name), "x").unwrap();
        let given = String::from(address::local_page(folder.path(), name).unwrap());
        assert_eq!(page_address(&given).unwrap().as_str(), given);
    }
}
