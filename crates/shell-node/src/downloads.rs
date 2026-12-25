//! The downloads: the browser's own are Chromium's, told and driven from the window's program.

use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use feresa_shell::browser::downloads::desk::{Desk, Told, Wanted, Window};
use feresa_shell::browser::downloads::{BrowserState, Cause, Download, DownloadAction, Start};
use feresa_shell::places;
use napi::Result;
use napi_derive::napi;
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use crate::{aside, emit, read, refused, value};

static DESK: OnceLock<Desk> = OnceLock::new();

struct Events;

impl Window for Events {
    fn tell(&self, download: Download) {
        emit("downloads/told", download);
    }

    fn say(&self, text: String) {
        emit("downloads/said", text);
    }

    fn ask(&self, id: &str, wanted: Wanted) {
        let wanted = match wanted {
            Wanted::Pause => "pause",
            Wanted::Resume => "resume",
            Wanted::Cancel => "cancel",
        };
        emit("downloads/wanted", json!({ "id": id, "wanted": wanted }));
    }

    fn wants_cookies(&self, ask: u64, url: &Url) {
        emit(
            "downloads/cookies",
            json!({ "ask": ask, "url": url.as_str() }),
        );
    }
}

fn desk() -> Result<&'static Desk> {
    DESK.get()
        .ok_or_else(|| refused("The downloads are not open."))
}

/// Once, with the folder of the browser's data.
#[napi]
pub fn downloads_open(folder: String, user_agent: String) {
    DESK.get_or_init(|| {
        let record = Path::new(&folder).join("downloads.json");
        Desk::new(
            record,
            places::downloads_dir(),
            user_agent,
            Arc::new(Events),
        )
    });
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Starting {
    page: String,
    host: String,
    url: String,
    addresses: Vec<String>,
    from: Option<String>,
    is_top: bool,
    total: u64,
    name: String,
}

/// Where the browser is to write it. Null when it cannot, which the owner was told; throws when its
/// page may start no more.
#[napi]
pub fn download_start(starting: Value) -> Result<Value> {
    let it: Starting = read(starting)?;
    let start = Start {
        page: it.page,
        host: it.host,
        url: it.url,
        addresses: it
            .addresses
            .iter()
            .filter_map(|url| Url::parse(url).ok())
            .collect(),
        from: it.from,
        is_top: it.is_top,
        total: Some(it.total).filter(|total| *total > 0),
    };
    match desk()?.start(start, it.name) {
        Ok(begun) => value(json!({
            "id": begun.id,
            "file": begun.file,
        })),
        Err(None) => Ok(Value::Null),
        Err(Some(why)) => Err(refused(why)),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Progress {
    received: u64,
    total: u64,
    can_resume: bool,
    state: State,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Running,
    Paused,
    Finished,
    Cancelled,
    Stopped,
}

#[napi]
pub fn download_told(id: String, progress: Value) -> Result<()> {
    let it: Progress = read(progress)?;
    let state = match it.state {
        State::Running => BrowserState::Running,
        State::Paused => BrowserState::Paused,
        State::Finished => BrowserState::Finished,
        State::Cancelled => BrowserState::Cancelled,
        State::Stopped if it.can_resume => {
            BrowserState::Interrupted(Cause::Connection, "The connection was lost.".into())
        }
        // Chromium does not say why. It could be a refusal, so the other one does not go on.
        State::Stopped => BrowserState::Failed(Cause::File, "The browser stopped it.".into()),
    };
    let told = Told {
        received: it.received,
        total: it.total,
        can_resume: it.can_resume,
        has_finished: matches!(it.state, State::Finished),
    };
    desk()?.told(id, told, state);
    Ok(())
}

/// In the shape of the DevTools protocol's own answer.
#[napi]
pub fn download_cookies(ask: i64, all: Value) -> Result<()> {
    desk()?.cookies_are(ask as u64, all);
    Ok(())
}

#[napi]
pub fn download_holds(page: String) -> Result<bool> {
    Ok(desk()?.holds(page))
}

/// Whether one is under way that only this copy of the module can bring to its end.
#[napi]
pub fn downloads_at_work() -> bool {
    DESK.get().is_some_and(Desk::is_at_work)
}

/// For good: another copy of the module has the list from here on.
#[napi]
pub fn downloads_end() {
    if let Some(desk) = DESK.get() {
        desk.end();
    }
}

#[napi]
pub async fn downloads_list() -> Result<Value> {
    let desk = desk()?;
    value(aside(move || desk.list()).await?)
}

/// Pause, resume or cancel.
#[napi]
pub async fn download_act(id: String, action: Value) -> Result<()> {
    let (desk, action): (_, DownloadAction) = (desk()?, read(action)?);
    aside(move || desk.act(&id, action)).await?.map_err(refused)
}

/// Where a finished one is.
#[napi]
pub async fn download_file(id: String) -> Result<String> {
    let desk = desk()?;
    let path = aside(move || desk.file(&id)).await?.map_err(refused)?;
    Ok(path.to_string_lossy().into())
}

#[napi]
pub async fn downloads_forget() -> Result<()> {
    let desk = desk()?;
    aside(move || desk.forget()).await?.map_err(refused)
}

/// Before an exit.
#[napi]
pub async fn downloads_rest(within: i64) -> Result<()> {
    let Some(desk) = DESK.get() else {
        return Ok(());
    };
    aside(move || desk.rest(Duration::from_millis(within as u64))).await
}
