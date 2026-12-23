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

use super::{KeptWindow, Pages, here, with};
use crate::browser::downloads::kept::{Change, Record};
use crate::browser::downloads::work;
use crate::browser::downloads::{
    BrowserState, Browsers, Cause, Download, DownloadAction, Downloads, Found, MEASURED_OVER, Next,
    NotMoved, Shown, Start, TOLD_EVERY, names,
};
use crate::browser::fetch::{self, Cookies, Progress, Unanswered, Unfinished};
use crate::browser::main_thread::{Last, Reply, after, aside};
use crate::browser::page::Page;
use crate::browser::view::{Name, flag, text};
use crate::browser::{DOWNLOAD_EVENT, cdp, cookies, shell, tell, tell_notice};

/// The browser may have to start first.
const COOKIES_WITHIN: Duration = Duration::from_secs(10);
const REST_EVERY: Duration = Duration::from_millis(50);
const MOVE_AGAIN_AFTER: Duration = Duration::from_secs(5);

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

    fn resume(&self) -> bool {
        unsafe { self.0.Resume() }.is_ok()
    }

    fn cancel(&self) {
        let _ = unsafe { self.0.Cancel() };
    }

    fn received(&self) -> u64 {
        let mut received = 0;
        let _ = unsafe { self.0.BytesReceived(&mut received) };
        received.max(0) as u64
    }

    fn total(&self) -> Option<u64> {
        let mut total = -1;
        let _ = unsafe { self.0.TotalBytesToReceive(&mut total) };
        u64::try_from(total).ok().filter(|total| *total > 0)
    }

    fn has_finished(&self) -> bool {
        self.state() == COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED
    }

    fn refusal(&self) -> Option<String> {
        if self.state() != COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED {
            return None;
        }
        let (cause, why) = stopped_by(self.reason());
        (cause == Cause::Refusal).then(|| why.into())
    }
}

impl Own {
    fn state(&self) -> COREWEBVIEW2_DOWNLOAD_STATE {
        let mut state = COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS;
        let _ = unsafe { self.0.State(&mut state) };
        state
    }

    fn told(&self) -> BrowserState {
        use BrowserState::{Cancelled, Finished, Paused, Running};
        match self.state() {
            COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED => return Finished,
            COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED => {}
            _ => return Running,
        }
        match self.reason() {
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED => Cancelled,
            COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED => Paused,
            reason => {
                let (cause, why) = stopped_by(reason);
                let can_resume = flag(|to| unsafe { self.0.CanResume(to) });
                if can_resume {
                    BrowserState::Interrupted(cause, why.into())
                } else {
                    BrowserState::Failed(cause, why.into())
                }
            }
        }
    }

    fn reason(&self) -> COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON {
        let mut reason = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NONE;
        let _ = unsafe { self.0.InterruptReason(&mut reason) };
        reason
    }
}

/// Why WebView2 stopped, and what that means for the one that fetches it too. What Windows, a
/// policy or a security check refused stays refused.
fn stopped_by(reason: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON) -> (Cause, &'static str) {
    match reason {
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_MALICIOUS
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_BLOCKED_BY_POLICY
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_SECURITY_CHECK_FAILED => {
            (Cause::Refusal, "Windows blocked it as unsafe.")
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_HASH_MISMATCH => {
            (Cause::Refusal, "It is not the file it should be.")
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_CERTIFICATE_PROBLEM => {
            (Cause::Refusal, "The server could not prove who it is.")
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_CROSS_ORIGIN_REDIRECT => (
            Cause::Refusal,
            "The server passed it on to another site, which its page does not allow.",
        ),
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_NO_SPACE => {
            (Cause::File, "There is not enough room on the disk.")
        }
        // Also what a scanner that takes the file away looks like.
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_FAILED
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_ACCESS_DENIED
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_NAME_TOO_LONG
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_TOO_LARGE
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_TRANSIENT_ERROR
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_TOO_SHORT => {
            (Cause::File, "The file could not be written.")
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_FAILED
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_TIMEOUT
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_DISCONNECTED
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_SERVER_DOWN
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_INVALID_REQUEST => {
            (Cause::Connection, "The connection was lost.")
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_UNAUTHORIZED
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_FORBIDDEN => {
            (Cause::Connection, "The server refused it.")
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_FAILED
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_NO_RANGE
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_BAD_CONTENT
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_UNEXPECTED_RESPONSE
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_CONTENT_LENGTH_MISMATCH => {
            (Cause::Connection, "The server stopped sending it.")
        }
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_SHUTDOWN
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_DOWNLOAD_PROCESS_CRASHED => {
            (Cause::Connection, "The browser stopped.")
        }
        // A reason nobody knows could be a refusal, so the other one does not go on.
        _ => (Cause::File, "The browser stopped it."),
    }
}

/// Reads the owner's cookies for the downloader's threads. The main thread never waits for one of
/// those, so waiting for it here cannot hang either.
struct Jar {
    app: AppHandle,
    sender: cookies::Sender,
}

impl Cookies for Jar {
    fn header(&self, url: &Url) -> std::result::Result<Option<String>, Unanswered> {
        let (answer, answered) = channel();
        let (url, sender) = (url.clone(), self.sender.clone());
        with(&self.app, move |pages| {
            pages.send_cookies(url, sender, answer);
        });
        answered
            .recv_timeout(COOKIES_WITHIN)
            .map_err(|_| Unanswered)
    }
}

/// # Safety
/// `page` must be live, and this the main thread.
pub unsafe fn listen(page: &ICoreWebView2, name: &Name) -> Result<()> {
    let name = name.clone();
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
        let id = name.now();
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
        let from = self.pages.get(shows).and_then(|page| page.sender());
        let way = page.way_to(&asked);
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
            addresses: way.addresses,
            from,
            is_top: way.is_top,
            total: starting.own.total(),
        };
        if self.downloads.start(&id, start) {
            let name = proposed.file_name().unwrap_or_default();
            let shown = opener.as_deref().unwrap_or(host);
            if let Some(page) = self.pages.get_mut(shown) {
                let (name, folder) = (name.display(), folder.display());
                page.work
                    .note(format!("It started a download: {name}, into {folder}."));
            }
            self.name_download(id, folder, name.to_string_lossy().into(), starting);
        } else {
            self.notice_now_and_then(TOO_MANY.into());
        }
        if !is_empty {
            return;
        }
        let host = host.to_string();
        if opener.is_some() {
            self.closed_itself(&host);
        } else if let Some(page) = self.pages.get_mut(&host) {
            // Its address would download the file again whenever the page is opened again.
            page.forget_address();
            page.stay_blank(false);
            self.refresh(&host);
        }
    }

    fn name_download(&mut self, id: String, folder: PathBuf, name: String, starting: Starting) {
        let Some(mut note) = self.downloads.note(&id) else {
            return;
        };
        let taken = self.downloads.paths();
        let (into, called) = (folder.clone(), name.clone());
        aside(
            &self.app,
            move || {
                fs::create_dir_all(&into)?;
                note.path = names::free_name(&into, &called, &taken);
                let work = work::make(&into, &note)?;
                Ok((note.path, work))
            },
            move |named: std::io::Result<_>| {
                here(move |pages| match named {
                    Ok((path, work)) => {
                        if names::is_among(&path, &pages.downloads.paths()) {
                            thread::spawn(move || work::remove(&work));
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
            thread::spawn(move || work::remove(&work));
            return;
        }
        let file = work::file_in(&work, &path);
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
    pub fn with_downloads<T>(&mut self, change: impl FnOnce(&mut Downloads) -> T) -> T {
        let changed = change(&mut self.downloads);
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
        changed
    }

    fn follow(&mut self, next: Next) {
        match next {
            Next::Tell(download) => {
                let page = download.page.clone();
                tell(&self.app, DOWNLOAD_EVENT, download);
                self.refresh(&page);
            }
            Next::Say(text) => tell_notice(&self.app, text),
            Next::Move {
                id,
                work,
                path,
                again,
            } => aside(
                &self.app,
                move || {
                    if again {
                        thread::sleep(MOVE_AGAIN_AFTER);
                    }
                    work::finish(&work, &path).map_err(|err| NotMoved {
                        why: if work::file_in(&work, &path).exists() {
                            work::still_whole(&work, &err.to_string())
                        } else {
                            "Another program took the file away.".into()
                        },
                        is_held: fetch::held(&err),
                    })
                },
                move |moved| {
                    here(move |pages| pages.with_downloads(|all| all.moved(&id, moved)));
                },
            ),
            Next::NoteTotal(work, total) => {
                thread::spawn(move || work::write_total(&work, total));
            }
            Next::LookWhetherWhole { id, work, path } => aside(
                &self.app,
                move || work::size_if_closed(&work, &path).ok(),
                move |size| {
                    let Some(size) = size else { return };
                    here(move |pages| pages.with_downloads(|all| all.is_closed(&id, size)));
                },
            ),
            Next::KeepWhole { id, work, path } => aside(
                &self.app,
                move || work::keep_whole(&work, &path),
                move |kept| {
                    if let Err(err) = &kept {
                        eprintln!("a held download could not be kept: {err}");
                    }
                    here(move |pages| pages.with_downloads(|all| all.is_kept(&id, kept.is_ok())));
                },
            ),
            Next::Clear(work) => {
                thread::spawn(move || work::remove(&work));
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
            Next::Record(change) => self.record(change),
            Next::OpenAgain { host, beside } => self.open_again(&host, beside),
            Next::AskAboutHeld(host) => {
                if let Some(page) = self.core(&host) {
                    shell::ask_about_held(&page);
                }
            }
        }
    }

    fn record(&self, change: Change) {
        self.record.add(change);
        let record = self.record.clone();
        thread::spawn(move || {
            let _ = record.save();
        });
    }

    /// Answers once the file no longer names them.
    pub fn forget_downloads(&mut self, reply: Reply<std::result::Result<(), String>>) {
        self.with_downloads(Downloads::forget_ended);
        let record = self.record.clone();
        aside(
            &self.app,
            move || record.save(),
            move |saved| {
                let why = |err| format!("The list of downloads could not be cleared: {err}");
                reply.send(saved.map_err(why));
            },
        );
    }

    fn jar(&self, id: &str) -> Arc<Jar> {
        let sender = cookies::Sender {
            from: self.downloads.from(id),
            is_top: self.downloads.is_top(id),
        };
        let app = self.app.clone();
        Arc::new(Jar { app, sender })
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
            move || {
                let begun = Instant::now();
                let ready = requests.iter().find_map(|it| fetch::probe(it, &*asks))?;
                // Until then WebView2's is alone, which shows how fast it is by itself.
                thread::sleep(MEASURED_OVER.saturating_sub(begun.elapsed()));
                Some(ready)
            },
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

    /// Drops `answer` when they cannot be had.
    fn send_cookies(&mut self, url: Url, sender: cookies::Sender, answer: Sender<Option<String>>) {
        if self.exiting {
            return;
        }
        self.when_on(move |pages, _| {
            let Some(keeper) = pages.keeper() else { return };
            let ask = json!({ "urls": [url.as_str()] });
            cdp::call(&keeper, "Network.getCookies", ask, move |listed| {
                let listed = listed.map_err(|_| cookies::Unreadable);
                let header = listed.and_then(|it| cookies::header(&it, &url, &sender));
                if let Ok(header) = header {
                    let _ = answer.send(header);
                }
            });
        });
    }

    /// Every download that is not finished, also what an earlier Feresa left.
    pub fn list_downloads(&mut self, reply: Reply<Vec<Download>>) {
        self.find_left(move |pages, _| reply.send(pages.downloads.unfinished()));
    }

    /// Tells of what an ended Feresa left, and finishes its whole files.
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
                let folders: HashSet<PathBuf> = folders
                    .chain([feresa_shell::places::downloads_dir()])
                    .collect();
                let found: Vec<Found> = folders
                    .iter()
                    .flat_map(|folder| fetch::unfinished(folder))
                    .map(|left| Found {
                        path: left.target,
                        url: left.url,
                        received: left.received,
                        total: left.total,
                    })
                    .collect();
                (found, known, folders)
            },
            |(found, known, folders)| {
                here(move |pages| {
                    let new = pages.downloads.found(found, &known);
                    then(pages, new);
                    pages.take_left(folders);
                });
            },
        );
    }

    /// Nobody waits for this: a scan of a big file takes a while.
    fn take_left(&mut self, folders: HashSet<PathBuf>) {
        if std::mem::replace(&mut self.taking_left, true) {
            return;
        }
        let take = |folder: &PathBuf| work::take_left(folder, fetch::mark);
        aside(
            &self.app,
            move || folders.iter().flat_map(take).collect::<Vec<_>>(),
            |left| {
                here(move |pages| {
                    pages.taking_left = false;
                    pages.with_downloads(|all| left.into_iter().for_each(|it| all.take_left(it)));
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
        reply.send(self.with_downloads(|all| match action {
            Pause => all.pause(&id),
            Resume => all.resume(&id),
            Cancel | Open | Show => all.cancel(&id),
        }));
    }

    /// Its window goes on without its page while WebView2 downloads something for it.
    pub(super) fn keep_window(&mut self, id: &str) {
        if self.downloads.needs_window(id)
            && let Some(page) = self.pages.get_mut(id)
            && let Some(view) = page.view.take()
        {
            let kept = uuid::Uuid::now_v7().to_string();
            page.name.change(&kept);
            self.downloads.rehost(id, &kept);
            let _ = view.set_visible(false);
            let _ = view.load_url("about:blank");
            self.windows.push(KeptWindow {
                name: page.name.clone(),
                view,
                servers: page.servers.clone(),
            });
        }
    }

    /// Only a page can show WebView2's question.
    fn open_again(&mut self, host: &str, beside: String) {
        let pages = &self.pages;
        let opener = [Some(beside), self.front.clone()].into_iter().flatten();
        let opener = opener.chain(pages.keys().cloned());
        let Some(opener) = opener.into_iter().find(|id| pages.contains_key(id)) else {
            return;
        };
        let Some(at) = self.windows.iter().position(|it| it.name.now() == host) else {
            return;
        };
        let KeptWindow {
            name,
            view,
            servers,
        } = self.windows.remove(at);
        let mut page = Page::new(Some(view), servers, Some(opener));
        page.name = name;
        page.is_for_held = true;
        self.opened(page, true);
    }

    #[cfg(test)]
    pub fn windows_kept(&self) -> usize {
        self.windows.len()
    }

    /// Every kept window says that its page hangs, as WebView2 can.
    #[cfg(test)]
    pub fn windows_hang(&mut self) {
        for name in self
            .windows
            .iter()
            .map(|it| it.name.now())
            .collect::<Vec<_>>()
        {
            self.page_failed(&name, true);
        }
    }

    fn let_windows_go(&mut self) {
        let is_over = |id: &str| !self.downloads.needs_window(id);
        let mut asking = self.pages.iter().filter(|(_, page)| page.is_for_held);
        let any = asking.any(|(id, _)| is_over(id));
        if !any && !self.windows.iter().any(|it| is_over(&it.name.now())) {
            return;
        }
        // What asked for this may still have use for the window.
        here(|pages| {
            let downloads = &pages.downloads;
            pages
                .windows
                .retain(|it| downloads.needs_window(&it.name.now()));
            let mut done = Vec::new();
            for (id, page) in &mut pages.pages {
                if page.is_for_held && !downloads.needs_window(id) {
                    page.is_for_held = false;
                    // The owner may have gone somewhere in it.
                    done.extend(page.is_blank().then(|| id.clone()));
                }
            }
            for id in done {
                pages.closed_itself(&id);
            }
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
                let _ = record.save();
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
    picked.map_or_else(feresa_shell::places::downloads_dir, |(_, folder)| {
        folder.into()
    })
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
