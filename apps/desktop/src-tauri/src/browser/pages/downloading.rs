//! Downloads, between WebView2's events, Feresa's own downloader and the interface.

use std::cell::Cell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};
use std::{fs, slice, thread};

use serde_json::json;
use tauri::{AppHandle, Url};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    BytesReceivedChangedEventHandler, DownloadStartingEventHandler, StateChangedEventHandler,
};
use windows::core::{HSTRING, Interface, Result};

use super::{Pages, here, with};
use crate::browser::downloads::kept::Record;
use crate::browser::downloads::{
    BrowserState, Browsers, Download, DownloadAction, Downloads, Found, Next, Shown, Start,
    TOLD_EVERY, names,
};
use crate::browser::fetch::{self, Cookies, Progress, Unfinished};
use crate::browser::main_thread::{Last, Reply, after, aside, soon};
use crate::browser::view::text;
use crate::browser::{DOWNLOAD_EVENT, cdp, cookies, shell, tell, tell_notice};

/// The browser may have to start first.
const COOKIES_WITHIN: Duration = Duration::from_secs(10);
const REST_EVERY: Duration = Duration::from_millis(50);

const TOO_MANY: &str = "This page started too many downloads, so Feresa stopped the last ones.";
const GONE: &str = "What was downloaded so far is gone.";

/// WebView2's download before it has a name. It is cancelled unless it gets one.
struct Starting {
    args: ICoreWebView2DownloadStartingEventArgs,
    deferral: ICoreWebView2Deferral,
    own: Own,
}

impl Drop for Starting {
    fn drop(&mut self) {
        // SAFETY: on the main thread, where it was made, and once.
        let _ = unsafe { self.deferral.Complete() };
    }
}

#[derive(Clone)]
struct Own(ICoreWebView2DownloadOperation);

// SAFETY, for all of these: a live download, called on the main thread.
impl Browsers for Own {
    fn pause(&self) {
        let _ = unsafe { self.0.Pause() };
    }

    fn resume(&self) {
        let _ = unsafe { self.0.Resume() };
    }

    fn cancel(&self) {
        let _ = unsafe { self.0.Cancel() };
    }

    fn received(&self) -> u64 {
        let mut received = 0;
        let _ = unsafe { self.0.BytesReceived(&mut received) };
        received.max(0) as u64
    }

    fn has_finished(&self) -> bool {
        self.state() == COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED
    }
}

impl Own {
    fn state(&self) -> COREWEBVIEW2_DOWNLOAD_STATE {
        let mut state = COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS;
        let _ = unsafe { self.0.State(&mut state) };
        state
    }

    fn total(&self) -> Option<u64> {
        let mut total = -1;
        let _ = unsafe { self.0.TotalBytesToReceive(&mut total) };
        u64::try_from(total).ok().filter(|total| *total > 0)
    }

    fn told(&self) -> BrowserState {
        use BrowserState::{Cancelled, Failed, Finished, Interrupted, Paused, Running};
        match self.state() {
            COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED => return Finished,
            COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED => {}
            _ => return Running,
        }
        let mut reason = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NONE;
        let _ = unsafe { self.0.InterruptReason(&mut reason) };
        let can_resume = crate::browser::view::flag(|to| unsafe { self.0.CanResume(to) });
        match reason {
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED => Cancelled,
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED => Paused,
            _ if can_resume => Interrupted(why(reason).into()),
            _ => Failed(why(reason).into()),
        }
    }
}

fn why(reason: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON) -> &'static str {
    match reason {
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_NO_SPACE => {
            "There is not enough room on the disk."
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_MALICIOUS
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_BLOCKED_BY_POLICY
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_SECURITY_CHECK_FAILED => {
            "Windows blocked it as unsafe."
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_FAILED
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_TIMEOUT
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_DISCONNECTED
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_SERVER_DOWN => "The connection was lost.",
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_UNAUTHORIZED
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_FORBIDDEN => "The server refused it.",
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_FAILED
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_ACCESS_DENIED
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_TRANSIENT_ERROR => {
            "The file could not be written."
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_DOWNLOAD_PROCESS_CRASHED => "The browser stopped.",
        _ => "The server stopped sending it.",
    }
}

/// Reads the owner's cookies for the downloader's threads. The main thread never waits for one of
/// those, so waiting for it here cannot hang either.
struct Jar {
    app: AppHandle,
    from: Option<Url>,
}

impl Cookies for Jar {
    fn header(&self, url: &Url) -> Option<String> {
        let (answer, answered) = channel();
        let (url, from) = (url.clone(), self.from.clone());
        with(&self.app, move |pages| {
            pages.send_cookies(url, from, answer);
        });
        answered.recv_timeout(COOKIES_WITHIN).ok().flatten()
    }
}

/// # Safety
/// `page` must be live, and this the main thread.
pub unsafe fn listen(page: &ICoreWebView2, id: &str) -> Result<()> {
    let own = id.to_string();
    let starting = DownloadStartingEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        // SAFETY: the arguments of a running event.
        let starting = unsafe {
            args.SetHandled(true)?;
            args.SetCancel(true)?;
            Starting {
                own: Own(args.DownloadOperation()?),
                deferral: args.GetDeferral()?,
                args,
            }
        };
        let id = own.clone();
        here(move |pages| pages.download_starting(&id, starting));
        Ok(())
    }));
    // SAFETY: as the caller promises.
    unsafe {
        page.cast::<ICoreWebView2_4>()?
            .add_DownloadStarting(&starting, &mut 0)
    }
}

impl Pages {
    fn download_starting(&mut self, host: &str, starting: Starting) {
        let Some(page) = self.pages.get(host) else {
            return;
        };
        let asked = text(|to| unsafe { starting.own.0.Uri(to) });
        let proposed = PathBuf::from(text(|to| unsafe { starting.args.ResultFilePath(to) }));
        let folder = chosen_folder(page.core().as_ref(), &proposed);
        // A link that opens a new page for its file leaves that page empty.
        let is_empty = page.is_for_a_file();
        let opener = page
            .opener
            .clone()
            .filter(|opener| is_empty && self.pages.contains_key(opener));
        let shows = opener.as_deref().unwrap_or(host);
        let from = self.pages.get(shows).map(|page| page.source());
        let id = uuid::Uuid::now_v7().to_string();
        let start = Start {
            page: shows.into(),
            host: host.into(),
            // One that carries its whole file is as long as that file.
            url: if asked.starts_with("data:") {
                "data:".into()
            } else {
                asked.clone()
            },
            addresses: page.addresses_of(&asked),
            from: from.filter(|from| from.starts_with("http")),
            total: starting.own.total(),
        };
        if self.downloads.start(&id, start) {
            let name = proposed.file_name().unwrap_or_default();
            self.name_download(id, folder, name.to_string_lossy().into(), starting);
        } else {
            self.notice_now_and_then(TOO_MANY.into());
        }
        if !is_empty {
            return;
        }
        let host = host.to_string();
        if opener.is_some() {
            soon(&self.app, move || {
                here(move |pages| pages.closed_itself(&host))
            });
        } else if let Some(page) = self.pages.get_mut(&host) {
            // Its address would download the file again whenever the page is opened again.
            page.will_load("about:blank".into());
            page.stay_blank(false);
            self.refresh(&host);
        }
    }

    fn name_download(&mut self, id: String, folder: PathBuf, name: String, starting: Starting) {
        let taken = self.downloads.paths();
        let (into, called) = (folder.clone(), name.clone());
        aside(
            &self.app,
            move || {
                fs::create_dir_all(&into)?;
                names::clear_left_behind(&into);
                let work = names::make_work_folder(&into)?;
                Ok((names::free_name(&into, &called, &taken), work))
            },
            move |named: std::io::Result<_>| {
                here(move |pages| match named {
                    Ok((path, work)) => {
                        if names::is_among(&path, &pages.downloads.paths()) {
                            thread::spawn(move || names::remove_work_folder(&work));
                            pages.name_download(id, folder, name, starting);
                        } else {
                            pages.download_named(&id, path, work, &starting);
                        }
                    }
                    Err(err) => {
                        let why = format!("Your downloads folder could not be used: {err}");
                        let path = folder.join(name);
                        pages.with_downloads(|all| all.could_not_begin(&id, path, &why));
                    }
                });
            },
        );
    }

    fn download_named(&mut self, id: &str, path: PathBuf, work: PathBuf, starting: &Starting) {
        if self.downloads.state(id) != Some(Shown::Running) {
            thread::spawn(move || names::remove_work_folder(&work));
            return;
        }
        let file = work.join(path.file_name().unwrap_or_default());
        // SAFETY: the arguments of a deferred event, on the main thread.
        let taken = unsafe {
            watch(&starting.own, id).and_then(|()| {
                starting
                    .args
                    .SetResultFilePath(&HSTRING::from(file.as_os_str()))?;
                starting.args.SetCancel(false)
            })
        };
        let own = Box::new(starting.own.clone());
        self.with_downloads(|all| match taken {
            Ok(()) => all.begin(id, path, work, own),
            Err(err) => all.could_not_begin(id, path, &format!("It could not be saved: {err}")),
        });
    }

    fn download_changed(&mut self, id: &str, own: &Own) {
        let received = own.received();
        let told = own.told();
        self.with_downloads(|all| {
            all.browser_progress(id, received);
            all.browser_state(id, told);
        });
    }

    /// Changes the downloads and does what follows from it.
    pub(super) fn with_downloads(&mut self, change: impl FnOnce(&mut Downloads)) {
        change(&mut self.downloads);
        loop {
            let next = self.downloads.take_next();
            if next.is_empty() {
                break;
            }
            for next in next {
                self.follow(next);
            }
        }
        self.let_windows_go();
    }

    fn follow(&mut self, next: Next) {
        match next {
            Next::Tell(download) => {
                let page = download.page.clone();
                tell(&self.app, DOWNLOAD_EVENT, download);
                self.refresh(&page);
            }
            Next::Say(text) => tell_notice(&self.app, text),
            Next::Move { id, work, path } => aside(
                &self.app,
                move || {
                    let file = work.join(path.file_name().unwrap_or_default());
                    let moved = names::move_into_place(&file, &path);
                    if moved.is_ok() {
                        names::remove_work_folder(&work);
                    }
                    moved.map_err(|err| {
                        format!(
                            "It is whole, but could not be moved out of {}: {err}",
                            work.display()
                        )
                    })
                },
                move |moved| {
                    here(move |pages| pages.with_downloads(|all| all.moved(&id, moved)));
                },
            ),
            Next::Clear(work) => {
                thread::spawn(move || names::remove_work_folder(&work));
            }
            Next::Remove(path) => {
                thread::spawn(move || fs::remove_file(path));
            }
            Next::Probe { id, run } => self.probe(id, run),
            Next::TakeUp(id) => self.take_up(id),
            Next::LookAtLeft { id, why } => {
                let path = self.downloads.path(&id).unwrap_or_default();
                aside(
                    &self.app,
                    move || left_at(&path).is_some(),
                    move |is_left| {
                        here(move |pages| {
                            pages.with_downloads(|all| all.looked_at_left(&id, is_left, &why));
                        });
                    },
                );
            }
            Next::RemoveLeft(path) => {
                self.going.push(path.clone());
                thread::spawn(move || left_at(&path).map(Unfinished::remove));
            }
            Next::AwaitGone(path) => self.going.push(path),
            Next::Keep(known) => self.record(known.id.clone(), Some(known)),
            Next::Forget(id) => self.record(id, None),
            Next::AskAboutHeld(host) => {
                if let Some(page) = self.core(&host) {
                    shell::ask_about_held(&page);
                }
            }
        }
    }

    fn record(&self, id: String, known: Option<super::Known>) {
        self.record.add(id, known);
        let record = self.record.clone();
        thread::spawn(move || record.save());
    }

    fn jar(&self, id: &str) -> Arc<Jar> {
        let (app, from) = (self.app.clone(), self.downloads.from(id));
        Arc::new(Jar { app, from })
    }

    fn reports(&self, id: &str, run: u64) -> impl Fn(Progress) + Send + 'static {
        let (app, id) = (self.app.clone(), id.to_string());
        move |progress| {
            let id = id.clone();
            with(&app, move |pages| {
                pages.with_downloads(|all| all.fast_report(&id, run, progress));
            });
        }
    }

    fn probe(&mut self, id: String, run: u64) {
        let (Some(size), Some(path)) = (self.downloads.total(&id), self.downloads.path(&id)) else {
            return;
        };
        if !fetch::fits(&path) {
            return;
        }
        let from = self.downloads.from(&id).map(String::from);
        let user_agent = self.user_agent();
        let requests = self.downloads.addresses(&id).into_iter();
        let requests: Vec<fetch::Request> = requests
            .map(|url| fetch::Request {
                url,
                referer: from.clone(),
                user_agent: user_agent.clone(),
                size,
            })
            .collect();
        let jar = self.jar(&id);
        let asks = jar.clone();
        aside(
            &self.app,
            move || requests.iter().find_map(|it| fetch::probe(it, &*asks)),
            move |ready| {
                here(move |pages| {
                    let Some(ready) = ready else { return };
                    let Some(path) = pages.downloads.wants_fast(&id, run) else {
                        return;
                    };
                    let reports = pages.reports(&id, run);
                    let fast = fetch::start(ready, path, jar, reports);
                    pages.with_downloads(|all| all.try_fast(&id, run, Box::new(fast)));
                });
            },
        );
    }

    fn user_agent(&self) -> String {
        let Some(keeper) = self.keeper() else {
            return String::new();
        };
        // SAFETY: a live page, called on the main thread.
        let settings = unsafe { keeper.Settings() }.and_then(|it| it.cast());
        settings.map_or_else(
            |_| String::new(),
            |settings: ICoreWebView2Settings2| text(|to| unsafe { settings.UserAgent(to) }),
        )
    }

    fn take_up(&mut self, id: String) {
        let path = self.downloads.path(&id).unwrap_or_default();
        aside(
            &self.app,
            move || left_at(&path),
            move |left| {
                here(move |pages| {
                    let Some(run) = pages.downloads.takes_up(&id) else {
                        return;
                    };
                    let jar = pages.jar(&id);
                    let reports = pages.reports(&id, run);
                    pages.with_downloads(|all| match left {
                        Some(left) => {
                            let path = left.target.clone();
                            let fast = fetch::resume(left, jar, reports);
                            all.took_up(&id, path, Box::new(fast));
                        }
                        None => all.looked_at_left(&id, false, GONE),
                    });
                });
            },
        );
    }

    fn send_cookies(&mut self, url: Url, from: Option<Url>, answer: Sender<Option<String>>) {
        if self.exiting {
            return;
        }
        self.when_on(move |pages, _| {
            let Some(keeper) = pages.keeper() else { return };
            let ask = json!({ "urls": [url.as_str()] });
            cdp::call(&keeper, "Network.getCookies", ask, move |listed| {
                let header = listed.ok();
                let header = header.and_then(|it| cookies::header(&it, &url, from.as_ref()));
                let _ = answer.send(header);
            });
        });
    }

    /// Every download that is not finished, also what an earlier Feresa left.
    pub fn list_downloads(&mut self, reply: Reply<Vec<Download>>) {
        self.find_left(move |pages, _| reply.send(pages.downloads.unfinished()));
    }

    /// The Feresa this one replaces has let go of its downloads.
    pub fn tell_left(&mut self) {
        self.find_left(|pages, new| {
            for download in new {
                tell(&pages.app, DOWNLOAD_EVENT, download);
            }
        });
    }

    fn find_left(&mut self, then: impl FnOnce(&mut Self, Vec<Download>) + 'static) {
        let record = self.record.clone();
        aside(
            &self.app,
            move || {
                let known = record.read();
                let left = known.iter().filter(|it| !it.finished);
                let folders = left.filter_map(|it| it.path.parent().map(Path::to_owned));
                let folders: HashSet<PathBuf> = folders.chain([crate::downloads_dir()]).collect();
                let found: Vec<Found> = folders
                    .iter()
                    .flat_map(|folder| {
                        names::clear_left_behind(folder);
                        fetch::unfinished(folder)
                    })
                    .map(|left| Found {
                        path: left.target,
                        url: left.url,
                        received: left.received,
                        total: left.total,
                    })
                    .collect();
                (found, known)
            },
            |(found, known)| {
                here(move |pages| {
                    let new = pages.downloads.found(found, &known);
                    then(pages, new);
                });
            },
        );
    }

    pub fn act_on_download(
        &mut self,
        id: String,
        action: DownloadAction,
        reply: Reply<std::result::Result<(), String>>,
    ) {
        use DownloadAction::{Cancel, Open, Pause, Resume, Show};
        if matches!(action, Open | Show) {
            let state = self.downloads.state(&id);
            if state.is_some_and(|state| state != Shown::Done) {
                reply.send(Err("This download is not finished.".into()));
                return;
            }
            let (path, record) = (self.downloads.path(&id), self.record.clone());
            // Windows can ask the owner first, for as long as he likes.
            thread::spawn(move || {
                let path = path.or_else(|| finished(&record, &id));
                reply.send(match path.filter(|path| path.is_file()) {
                    None => Err("The file is not there any more.".into()),
                    Some(path) if action == Open => shell::open(&path),
                    Some(path) => shell::show(&path),
                });
            });
            return;
        }
        if self.downloads.state(&id).is_none() {
            // An earlier Feresa may have left it.
            self.find_left(move |pages, _| {
                if pages.downloads.state(&id).is_some() {
                    pages.act_on_download(id, action, reply);
                } else {
                    reply.send(Err("This download is not there any more.".into()));
                }
            });
            return;
        }
        self.with_downloads(|all| match action {
            Pause => all.pause(&id),
            Resume => all.resume(&id),
            Cancel | Open | Show => all.cancel(&id),
        });
        reply.send(Ok(()));
    }

    /// Its window goes on without its page while WebView2 downloads something for it.
    pub(super) fn keep_window(&mut self, id: &str) {
        if self.downloads.needs_window(id)
            && let Some(view) = self.pages.get_mut(id).and_then(|page| page.view.take())
        {
            let _ = view.set_visible(false);
            let _ = view.load_url("about:blank");
            self.windows.push((id.into(), view));
        }
    }

    #[cfg(test)]
    pub fn windows_kept(&self) -> usize {
        self.windows.len()
    }

    fn let_windows_go(&mut self) {
        let needs = |(id, _): &(String, wry::WebView)| self.downloads.needs_window(id);
        if self.windows.iter().all(needs) {
            return;
        }
        soon(&self.app, || {
            here(|pages| {
                let downloads = &pages.downloads;
                pages.windows.retain(|(id, _)| downloads.needs_window(id));
            });
        });
    }

    pub(super) fn look_for_held(&mut self) {
        let front = self.front.clone();
        let open: HashSet<String> = self.pages.keys().cloned().collect();
        self.with_downloads(|all| {
            all.look_for_held(front.as_deref(), |host| open.contains(host));
        });
    }

    /// Whether an exit now would cut something short that is about to be safe.
    pub(super) fn is_downloading(&self) -> bool {
        !self.downloads.is_at_rest() || !self.going.is_empty()
    }

    /// Drops `done` once every fast download has paused and every cancelled one has gone.
    pub(super) fn rest(&mut self, done: Rc<Last>) {
        let is_at_rest = self.downloads.is_at_rest();
        let (going, record) = (self.going.clone(), self.record.clone());
        aside(
            &self.app,
            move || {
                record.save();
                going.iter().any(|path| names::has_parts(path))
            },
            move |any| {
                here(move |pages| {
                    if is_at_rest && !any {
                        drop(done);
                    } else {
                        let app = pages.app.clone();
                        after(&app, REST_EVERY, move || {
                            here(move |pages| pages.rest(done))
                        });
                    }
                });
            },
        );
    }

    pub(super) fn forget_gone(&mut self) {
        if self.going.is_empty() {
            return;
        }
        let going = std::mem::take(&mut self.going);
        aside(
            &self.app,
            move || {
                let left = going.into_iter().filter(|path| names::has_parts(path));
                left.collect::<Vec<_>>()
            },
            |left| here(move |pages| pages.going.extend(left)),
        );
    }
}

/// # Safety
/// `own` must be live, and this the main thread.
unsafe fn watch(own: &Own, id: &str) -> Result<()> {
    let page = id.to_string();
    let changed = StateChangedEventHandler::create(Box::new(move |own, _| {
        let Some(own) = own.map(Own) else {
            return Ok(());
        };
        let id = page.clone();
        here(move |pages| pages.download_changed(&id, &own));
        Ok(())
    }));
    let page = id.to_string();
    let told = Cell::new(None::<Instant>);
    let more = BytesReceivedChangedEventHandler::create(Box::new(move |own, _| {
        // It comes with every packet.
        if told.get().is_some_and(|at| at.elapsed() < TOLD_EVERY) {
            return Ok(());
        }
        told.set(Some(Instant::now()));
        let Some(own) = own.map(Own) else {
            return Ok(());
        };
        let (id, received) = (page.clone(), own.received());
        here(move |pages| pages.with_downloads(|all| all.browser_progress(&id, received)));
        Ok(())
    }));
    // SAFETY: as the caller promises.
    unsafe {
        own.0.add_StateChanged(&changed, &mut 0)?;
        own.0.add_BytesReceivedChanged(&more, &mut 0)
    }
}

/// The owner's downloads folder, or the one he picked in WebView2's "Save as" window.
fn chosen_folder(page: Option<&ICoreWebView2>, proposed: &Path) -> PathBuf {
    let usual = page
        .and_then(|page| page.cast::<ICoreWebView2_13>().ok())
        .and_then(|page| unsafe { page.Profile() }.ok())
        .map(|profile| text(|to| unsafe { profile.DefaultDownloadFolderPath(to) }));
    let usual = usual.filter(|usual| !usual.is_empty()).map(PathBuf::from);
    let picked = usual.zip(proposed.parent());
    let picked = picked.filter(|(usual, folder)| !names::is_among(folder, slice::from_ref(usual)));
    picked.map_or_else(crate::downloads_dir, |(_, folder)| folder.into())
}

fn left_at(path: &Path) -> Option<Unfinished> {
    let all = fetch::unfinished(path.parent()?);
    let is_its = |left: &Unfinished| names::is_among(path, slice::from_ref(&left.target));
    all.into_iter().find(is_its)
}

fn finished(record: &Record, id: &str) -> Option<PathBuf> {
    let all = record.read();
    let known = all.into_iter().rfind(|it| it.id == id && it.finished);
    known.map(|it| it.path)
}
