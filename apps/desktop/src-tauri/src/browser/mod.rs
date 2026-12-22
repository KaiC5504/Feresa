//! The browser: web pages as native windows laid over Feresa's own.

mod address;
mod area;
mod asks;
mod cdp;
mod cookies;
mod downloads;
mod fetch;
mod files;
mod find;
mod keys;
mod main_thread;
mod page;
mod pages;
#[cfg(test)]
mod real_window;
mod shell;
mod sign_ins;
mod view;
mod watch;
mod zoom;

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tauri::async_runtime;
use tauri::{AppHandle, Emitter, Url};

use area::Rounded;
use asks::Permission;
use downloads::{Download, DownloadAction, Downloads};
use main_thread::Reply;
pub use pages::{shut, waits_before_exit, window_changed, window_in_front};

const STATE_EVENT: &str = "feresa://browser/state";
const OPENED_EVENT: &str = "feresa://browser/opened";
const CLOSED_EVENT: &str = "feresa://browser/closed";
const KEY_EVENT: &str = "feresa://browser/key";
const PRESSED_EVENT: &str = "feresa://browser/pressed";
const NOTICE_EVENT: &str = "feresa://browser/notice";
const ASK_EVENT: &str = "feresa://browser/ask";
const ASK_GONE_EVENT: &str = "feresa://browser/ask_gone";
const DOWNLOAD_EVENT: &str = "feresa://browser/download";

const CLOSED: &str = "The page is closed.";

/// Why an update must wait for a page.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Holds {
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

#[derive(Clone, Debug, PartialEq, Serialize)]
struct PageKey {
    page: String,
    code: &'static str,
    ctrl: bool,
    shift: bool,
    alt: bool,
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

/// Asks the pages on the main thread and waits for the answer.
async fn ask<T: Send + 'static>(
    app: &AppHandle,
    question: impl FnOnce(&mut pages::Pages, Reply<T>) + Send + 'static,
) -> Result<T, String> {
    let (answer, mut answered) = async_runtime::channel(1);
    pages::with(app, move |pages| question(pages, Reply::new(answer)));
    answered.recv().await.ok_or_else(|| CLOSED.into())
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
pub async fn browser_open(
    app: AppHandle,
    id: String,
    address: String,
    scroll: Option<f64>,
) -> Result<(), String> {
    let url =
        page_address(&address).ok_or_else(|| format!("{address} is not the address of a page."))?;
    ask(&app, move |pages, reply| {
        pages.open(id, url, false, scroll, reply);
    })
    .await?
}

#[tauri::command]
pub async fn browser_go(app: AppHandle, id: String, typed: String) -> Result<(), String> {
    let url = address::read(&typed);
    ask(&app, move |pages, reply| {
        pages.open(id, url, true, None, reply);
    })
    .await?
}

#[tauri::command]
pub async fn browser_place(app: AppHandle, id: Option<String>, area: Option<Rounded>) {
    pages::with(&app, move |pages| pages.place(id, area));
}

#[tauri::command]
pub async fn browser_focus(app: AppHandle, id: Option<String>) {
    pages::with(&app, move |pages| pages.focus(id));
}

#[tauri::command]
pub async fn browser_holes(app: AppHandle, holes: Vec<Rounded>) {
    pages::with(&app, move |pages| pages.cut_holes(holes));
}

#[tauri::command]
pub async fn browser_still(app: AppHandle, id: String) -> Option<String> {
    ask(&app, move |pages, reply| pages.still(&id, reply))
        .await
        .ok()
        .flatten()
}

#[tauri::command]
pub async fn browser_act(app: AppHandle, id: String, action: PageAction) {
    pages::with(&app, move |pages| pages.act(&id, action));
}

#[tauri::command]
pub async fn browser_find(
    app: AppHandle,
    id: String,
    text: String,
    back: bool,
) -> Result<Matches, String> {
    ask(&app, move |pages, reply| {
        pages.find(&id, &text, back, reply);
    })
    .await
}

#[tauri::command]
pub async fn browser_end_find(app: AppHandle, id: String) {
    pages::with(&app, move |pages| pages.end_find(&id));
}

#[tauri::command]
pub async fn browser_close(app: AppHandle, id: String) {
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

#[tauri::command]
pub async fn browser_clear_cookies(app: AppHandle, site: Option<String>) -> Result<(), String> {
    let host = match &site {
        None => None,
        Some(site) => {
            let url = Url::parse(site).ok();
            let Some(host) = url.and_then(|url| url.host_str().map(str::to_string)) else {
                // A local file has no cookies.
                return Ok(());
            };
            Some(host)
        }
    };
    ask(&app, move |pages, reply| pages.clear_cookies(host, reply)).await?
}

#[tauri::command]
pub async fn browser_settle(app: AppHandle) -> Result<HashMap<String, f64>, String> {
    ask(&app, |pages, reply| pages.settle(reply)).await
}

/// Does nothing for an ask that has ended.
#[tauri::command]
pub async fn browser_answer(app: AppHandle, ask: u64, allow: bool) {
    pages::with(&app, move |pages| pages.answer(ask, allow));
}

/// Another way to write the same site is one to WebView2 too.
fn web_site(site: &str) -> Result<String, String> {
    asks::site(site)
        .filter(|site| site.starts_with("http"))
        .ok_or_else(|| format!("{site} is not a site."))
}

#[tauri::command]
pub async fn browser_permissions(
    app: AppHandle,
    site: String,
) -> Result<Vec<SitePermission>, String> {
    let site = web_site(&site)?;
    ask(&app, move |pages, reply| pages.permissions(site, reply)).await
}

#[tauri::command]
pub async fn browser_set_permission(
    app: AppHandle,
    site: String,
    permission: Permission,
    allowed: Option<bool>,
) -> Result<(), String> {
    let site = web_site(&site)?;
    ask(&app, move |pages, reply| {
        pages.set_permission(site, permission, allowed, reply);
    })
    .await?
}

#[tauri::command]
pub async fn browser_downloads(app: AppHandle) -> Result<Vec<Download>, String> {
    ask(&app, |pages, reply| pages.list_downloads(reply)).await
}

#[tauri::command]
pub async fn browser_download_act(
    app: AppHandle,
    id: String,
    action: DownloadAction,
) -> Result<(), String> {
    ask(&app, move |pages, reply| {
        pages.act_on_download(id, action, reply);
    })
    .await?
}

/// Every download that has ended goes from the list. Their files stay.
#[tauri::command]
pub async fn browser_forget_downloads(app: AppHandle) -> Result<(), String> {
    ask(&app, |pages, reply| {
        pages.with_downloads(Downloads::forget_ended);
        reply.send(());
    })
    .await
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
    fn a_local_page_opens_by_the_address_it_was_given() {
        let folder = tempfile::tempdir().unwrap();
        let name = "a b #1 100% é.html";
        std::fs::write(folder.path().join(name), "x").unwrap();
        let given = String::from(address::local_page(folder.path(), name).unwrap());
        assert_eq!(page_address(&given).unwrap().as_str(), given);
    }
}
