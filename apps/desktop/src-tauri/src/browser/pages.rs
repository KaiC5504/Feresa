//! Every open page, and the browser they share. All of it lives on the main thread, which alone may
//! touch a page, and none of it exists until the first page opens.

pub mod asking;
pub mod downloading;
mod layout;
mod saving;

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::json;
use tauri::{AppHandle, Url};
use webview2_com::GetFaviconCompletedHandler;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG, ICoreWebView2, ICoreWebView2_15,
    ICoreWebView2Environment,
};
use windows::Win32::System::Com::IStream;
use windows::core::Interface;
use wry::{WebView, WebViewExtWindows};

use super::area::Rounded;
use super::asks::Asks;
use super::cookies::{self, Kept};
use super::downloads::Downloads;
use super::downloads::kept::Record;
use super::files::Servers;
use super::find::Finder;
use super::main_thread::{Last, Reply, after, aside, soon};
use super::page::Page;
use super::sign_ins::{self, SignIns};
use super::view::Name;
use super::zoom::{self, Zooms};
use super::{
    CLOSED_EVENT, KEY_EVENT, Matches, OPENED_EVENT, OpenedPage, PageAction, PageKey, STATE_EVENT,
    address, cdp, tell, tell_notice, view, watch,
};

const FIND_WITHIN: Duration = Duration::from_secs(1);

const PUT_BACK: &str = "Your sign-ins were put back from their backup.";
const SIGN_IN_AGAIN: &str = "Some sites may ask you to sign in again.";

type Job = Box<dyn FnOnce(&mut Pages)>;
type Started = Box<dyn FnOnce(&mut Pages, Result<(), String>)>;

thread_local! {
    static PAGES: RefCell<Option<Pages>> = const { RefCell::new(None) };
    static WAITING: RefCell<VecDeque<Job>> = const { RefCell::new(VecDeque::new()) };
}

/// Runs `f` with the pages on the main thread.
pub fn with(app: &AppHandle, f: impl FnOnce(&mut Pages) + Send + 'static) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        PAGES.with(|pages| {
            if let Ok(mut pages) = pages.try_borrow_mut() {
                pages.get_or_insert_with(|| Pages::new(handle));
            }
        });
        here(f);
    });
}

/// `with` for the main thread itself, once there are pages. Making a page runs the window's messages
/// while it waits, so a call can come in the middle of another; it then runs right after that one.
pub fn here(f: impl FnOnce(&mut Pages) + 'static) {
    WAITING.with_borrow_mut(|waiting| waiting.push_back(Box::new(f)));
    PAGES.with(|pages| {
        let Ok(mut pages) = pages.try_borrow_mut() else {
            return;
        };
        while let Some(job) = WAITING.with_borrow_mut(VecDeque::pop_front) {
            if let Some(pages) = pages.as_mut() {
                job(pages);
            }
        }
    });
}

/// The window was resized, moved to a screen of another scale, hidden, minimised or shown.
pub fn window_changed() {
    here(Pages::window_changed);
}

pub fn window_in_front() {
    here(|pages| pages.give_keyboard(true));
}

/// Asked before Feresa exits: true while sign-ins are being saved and downloads come to rest, and
/// then it exits by itself.
pub fn waits_before_exit(code: i32) -> bool {
    PAGES.with(|pages| {
        let Ok(mut pages) = pages.try_borrow_mut() else {
            return false;
        };
        pages.as_mut().is_some_and(|pages| pages.finish(code))
    })
}

/// Closes every page while the main thread still runs.
pub fn shut() {
    let pages = PAGES.with(|pages| {
        pages
            .try_borrow_mut()
            .ok()
            .and_then(|mut pages| pages.take())
    });
    drop(pages);
}

/// The browser's process, shared by every page.
enum Browser {
    Off,
    Starting(Vec<Started>),
    On {
        keeper: WebView,
        env: ICoreWebView2Environment,
    },
}

pub struct Pages {
    app: AppHandle,
    folder: PathBuf,
    browser: Browser,
    pages: HashMap<String, Page>,
    front: Option<String>,
    area: Option<Rounded>,
    /// The window's size when `area` was given, in CSS pixels.
    window: (f64, f64),
    holes: Vec<Rounded>,
    /// The page the keyboard belongs to, also while another program is in front.
    keyboard: Option<String>,
    pressed: Option<Instant>,
    zooms: Zooms,
    pub sign_ins: SignIns,
    ticks: u32,
    ticking: bool,
    idle_since: Instant,
    said_sign_in_again: bool,
    exiting: bool,
    asks: Asks,
    noticed: Option<Instant>,
    downloads: Downloads,
    record: Arc<Record>,
    /// Cancelled downloads whose files are still being removed.
    going: Vec<PathBuf>,
    windows: Vec<KeptWindow>,
    /// The files of an ended Feresa are being moved to their names.
    taking_left: bool,
}

/// The window of a closed page that WebView2 still downloads for.
struct KeptWindow {
    name: Name,
    view: WebView,
    servers: Servers,
}

impl Pages {
    fn new(app: AppHandle) -> Self {
        let data_dir = crate::data_dir();
        let kept = Kept::new(&data_dir, &crate::backup_dir(&data_dir));
        let folder = data_dir.join("browser");
        Self {
            app,
            record: Arc::new(Record::new(folder.join("downloads.json"))),
            folder,
            browser: Browser::Off,
            pages: HashMap::new(),
            front: None,
            area: None,
            window: (0.0, 0.0),
            holes: Vec::new(),
            keyboard: None,
            pressed: None,
            zooms: Zooms::default(),
            sign_ins: SignIns::new(kept),
            ticks: 0,
            ticking: false,
            idle_since: Instant::now(),
            said_sign_in_again: false,
            exiting: false,
            asks: Asks::default(),
            noticed: None,
            downloads: Downloads::default(),
            going: Vec::new(),
            windows: Vec::new(),
            taking_left: false,
        }
    }

    /// Runs `then` once the browser is up and every sign-in is back, or tells it why that failed.
    fn when_on(&mut self, then: impl FnOnce(&mut Self, Result<(), String>) + 'static) {
        match &mut self.browser {
            Browser::On { .. } => then(self, Ok(())),
            Browser::Starting(waiting) => waiting.push(Box::new(then)),
            Browser::Off => {
                self.browser = Browser::Starting(vec![Box::new(then)]);
                let (kept, zooms) = (self.sign_ins.kept(), self.zoom_file());
                aside(
                    &self.app,
                    move || (sign_ins::find(&kept), Zooms::read(&zooms)),
                    |(found, zooms)| {
                        here(move |pages| {
                            pages.zooms.fill(zooms);
                            pages.start(found);
                        });
                    },
                );
            }
        }
    }

    fn start(&mut self, found: sign_ins::Found) {
        self.sign_ins.found(&found);
        if found.from_copy {
            tell_notice(&self.app, PUT_BACK.into());
        }
        if found.unreadable && !self.said_sign_in_again {
            self.said_sign_in_again = true;
            tell_notice(&self.app, SIGN_IN_AGAIN.into());
        }
        let keeper = match view::keeper(&self.app, self.folder.clone()) {
            Ok(keeper) => keeper,
            Err(err) => return self.started(Err(err)),
        };
        let core = keeper.webview();
        // A page made inside WebView2's answer to the last cookie would never come: it tells nothing
        // more until that has returned.
        let app = self.app.clone();
        let done = Last::new(move || soon(&app, move || here(move |pages| pages.on(keeper))));
        for cookie in &found.cookies {
            let done = done.clone();
            let params = cookies::set_params(cookie);
            cdp::call(&core, "Network.setCookie", params, move |answer| {
                if !answer.is_ok_and(|answer| answer["success"] == true) {
                    eprintln!("a sign-in could not be put back");
                }
                drop(done);
            });
        }
    }

    fn on(&mut self, keeper: WebView) {
        let env = keeper.environment();
        let Browser::Starting(waiting) =
            std::mem::replace(&mut self.browser, Browser::On { keeper, env })
        else {
            return;
        };
        self.idle_since = Instant::now();
        for then in waiting {
            then(self, Ok(()));
        }
        if !self.ticking {
            self.ticking = true;
            self.tick_later();
        }
    }

    fn started(&mut self, failed: Result<(), String>) {
        if let Browser::Starting(waiting) = std::mem::replace(&mut self.browser, Browser::Off) {
            for then in waiting {
                then(self, failed.clone());
            }
        }
    }

    pub fn keeper(&self) -> Option<ICoreWebView2> {
        match &self.browser {
            Browser::On { keeper, .. } => Some(keeper.webview()),
            _ => None,
        }
    }

    pub fn core(&self, id: &str) -> Option<ICoreWebView2> {
        self.pages.get(id)?.core()
    }

    #[cfg(test)]
    pub fn window_of(&self, id: &str) -> Option<windows::Win32::Foundation::HWND> {
        Some(self.pages.get(id)?.view.as_ref()?.hwnd())
    }

    /// `typed`: the owner typed or picked this address, which may then be a file on a server.
    pub fn open(
        &mut self,
        id: String,
        url: Url,
        typed: bool,
        scroll: Option<f64>,
        reply: Reply<Result<(), String>>,
    ) {
        if !self.pages.contains_key(&id) {
            // Known from here on: an update may ask for its place while the browser still starts.
            let mut page = Page::new(None, Servers::default(), None);
            page.will_load(url.to_string());
            page.scroll_to = scroll;
            self.pages.insert(id.clone(), page);
        }
        self.when_on(move |pages, on| {
            if !pages.pages.contains_key(&id) {
                // Closed meanwhile.
                reply.send(Ok(()));
                return;
            }
            let made = on.and_then(|()| pages.make(&id));
            if made.is_ok() {
                pages.load(&id, url, typed, scroll);
            } else if let Some(page) = pages.pages.get_mut(&id) {
                page.not_made();
            }
            reply.send(made);
        });
    }

    /// Gives a page its window, if it has none.
    fn make(&mut self, id: &str) -> Result<(), String> {
        let Browser::On { env, .. } = &self.browser else {
            return Err("The browser stopped.".into());
        };
        let page = self.pages.get(id);
        if page.is_some_and(|page| page.view.is_some()) {
            return Ok(());
        }
        let servers = page.map(|page| page.servers.clone()).unwrap_or_default();
        let name = Name::new(id);
        let view = view::page(&self.app, env, &name, servers.clone())?;
        let new = || Page::new(None, servers, None);
        let page = self.pages.entry(id.into()).or_insert_with(new);
        page.view = Some(view);
        page.name = name;
        Ok(())
    }

    fn load(&mut self, id: &str, url: Url, typed: bool, scroll: Option<f64>) {
        let Some(page) = self.pages.get_mut(id) else {
            return;
        };
        page.will_load(url.to_string());
        page.scroll_to = scroll.filter(|down| *down > 0.0);
        page.gone = false;
        let is_file = url.scheme() == "file";
        if typed || !is_file {
            if is_file && let Some(server) = url.host_str() {
                page.servers.borrow_mut().insert(server.into());
            }
            if url.as_str() == "about:blank" {
                page.stay_blank(false);
            } else if let Err(err) = page.navigate(url.as_str()) {
                eprintln!("a page did not take its address: {err}");
            }
        } else {
            let (id, asked) = (id.to_string(), url.clone());
            aside(
                &self.app,
                move || address::stays_on_this_pc(&asked),
                move |stays| here(move |pages| pages.load_checked(&id, &url, stays)),
            );
        }
        self.lay_out();
        self.refresh(id);
    }

    fn load_checked(&mut self, id: &str, url: &Url, stays: bool) {
        let Some(page) = self.pages.get_mut(id) else {
            return;
        };
        if !page.is_asked_for(url) {
            return;
        }
        if stays {
            let _ = page.navigate(url.as_str());
        } else {
            page.stay_blank(true);
            let why = match url.host_str() {
                Some(server) => format!(
                    "This page is on the server {server}. Press Enter in its address to open it."
                ),
                None => {
                    "This file was not opened: it is missing, or a link leads it off this computer."
                        .into()
                }
            };
            tell_notice(&self.app, why);
        }
        self.refresh(id);
    }

    pub fn opened_by(
        &mut self,
        opener: String,
        name: Name,
        url: String,
        behind: bool,
        view: WebView,
        servers: Servers,
    ) {
        let mut page = Page::new(Some(view), servers, Some(opener.clone()));
        let id = name.now();
        page.name = name;
        if matches!(url.as_str(), "" | "about:blank") {
            page.stay_blank(false);
        } else {
            page.will_load(url);
        }
        let url = page.url();
        self.pages.insert(id.clone(), page);
        let opened = OpenedPage {
            id: id.clone(),
            opener,
            url,
            behind,
        };
        tell(&self.app, OPENED_EVENT, opened);
        self.refresh(&id);
    }

    /// Reads the page and tells the interface if anything is new.
    pub fn refresh(&mut self, id: &str) {
        let Some(page) = self.pages.get(id) else {
            return;
        };
        let opener = page.opener.as_ref();
        let opener_is_open = opener.is_some_and(|opener| self.pages.contains_key(opener));
        let Some(page) = self.pages.get_mut(id) else {
            return;
        };
        page.source_changed();
        page.downloading = self.downloads.holds(id);
        let state = page.state(id, opener_is_open);
        if page.told.as_ref() != Some(&state) {
            page.told = Some(state.clone());
            tell(&self.app, STATE_EVENT, state);
        }
    }

    pub fn navigation_started(&mut self, id: &str, navigation: u64) {
        if let Some(page) = self.pages.get_mut(id) {
            page.navigation_started(navigation);
        }
        self.refresh(id);
    }

    pub fn went(
        &mut self,
        id: &str,
        navigation: u64,
        address: &str,
        posted: bool,
        is_frames: bool,
    ) {
        if let Some(page) = self.pages.get_mut(id) {
            page.went(navigation, address, posted, is_frames);
        }
    }

    pub fn content_loading(&mut self, id: &str, is_error_page: bool) {
        self.end_asks(id);
        if let Some(page) = self.pages.get_mut(id) {
            page.content_loading(is_error_page);
        }
        self.zoom_for_site(id);
    }

    pub fn file_refused(&mut self, id: &str, url: Url) {
        if let Some(page) = self.pages.get_mut(id) {
            page.file_refused(url);
        }
    }

    pub fn navigation_ended(&mut self, id: &str, navigation: u64) {
        if let Some(page) = self.pages.get_mut(id)
            && page.navigation_ended(navigation)
            && !page.is_blank()
            && let (Some(down), Some(core)) = (page.scroll_to.take(), page.core())
        {
            watch::scroll_to(&core, down);
        }
        self.refresh(id);
    }

    pub fn fetch_icon(&mut self, id: &str) {
        let Some(icons) = self
            .core(id)
            .and_then(|core| core.cast::<ICoreWebView2_15>().ok())
        else {
            return;
        };
        let own = id.to_string();
        let fetched = GetFaviconCompletedHandler::create(Box::new(move |_, image| {
            let icon = image
                .map(|image| read_all(&image))
                .filter(|png| !png.is_empty());
            let icon = icon.map(|png| format!("data:image/png;base64,{}", STANDARD.encode(png)));
            here(move |pages| {
                if let Some(page) = pages.pages.get_mut(&own) {
                    page.icon = icon;
                }
                pages.refresh(&own);
            });
            Ok(())
        }));
        // SAFETY: a live page, called on the main thread.
        let _ = unsafe { icons.GetFavicon(COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG, &fetched) };
    }

    pub fn page_failed(&mut self, id: &str, hung: bool) {
        if !hung {
            self.end_asks(id);
        }
        if let Some(page) = self.pages.get_mut(id) {
            page.gone = true;
            page.hung = hung;
        }
        self.refresh(id);
    }

    /// Every page went with it. Each is made again when it is reloaded.
    pub fn browser_died(&mut self) {
        match &self.browser {
            Browser::Off => return,
            Browser::Starting(_) => self.started(Err("The browser stopped.".into())),
            Browser::On { .. } => self.browser = Browser::Off,
        }
        let ids: Vec<String> = self.pages.keys().cloned().collect();
        for id in ids {
            self.end_asks(&id);
            if let Some(page) = self.pages.get_mut(&id) {
                page.lose_view();
            }
            self.refresh(&id);
        }
        self.with_downloads(Downloads::browser_died);
    }

    pub fn close(&mut self, id: &str) {
        self.end_asks(id);
        self.keep_window(id);
        if self.pages.remove(id).is_none() {
            return;
        }
        if self.keyboard.as_deref() == Some(id) {
            self.keyboard = None;
        }
        self.idle_since = Instant::now();
        if self.pages.is_empty() {
            // Nobody asks for it before an update once no page is open.
            self.save_sign_ins(false, |_| ());
        }
        let is_its = |page: &Page| page.opener.as_deref() == Some(id);
        let opened: Vec<String> = self
            .pages
            .iter()
            .filter(|(_, page)| is_its(page))
            .map(|(id, _)| id.clone())
            .collect();
        for id in opened {
            self.refresh(&id);
        }
    }

    pub fn closed_itself(&mut self, id: &str) {
        if self.pages.contains_key(id) {
            self.close(id);
            tell(&self.app, CLOSED_EVENT, id.to_string());
        }
    }

    pub fn key_pressed(&self, key: PageKey) {
        tell(&self.app, KEY_EVENT, key);
    }

    pub fn act(&mut self, id: &str, action: PageAction) {
        use PageAction::{
            Back, Devtools, Forward, HardReload, Reload, Stop, ZoomIn, ZoomOut, ZoomReset,
        };
        if matches!(action, Reload | HardReload) && self.reopen(id) {
            return;
        }
        let Some(page) = self.pages.get_mut(id) else {
            return;
        };
        if matches!(action, Back | Forward) {
            page.scroll_to = None;
        }
        let (Some(core), url) = (page.core(), page.url()) else {
            return;
        };
        let zoom = page.told.as_ref().map_or(1.0, |told| told.zoom);
        // SAFETY: a live page, called on the main thread.
        let done = unsafe {
            match action {
                Back => core.GoBack(),
                Forward => core.GoForward(),
                Reload => core.Reload(),
                HardReload => {
                    cdp::call(&core, "Page.reload", json!({ "ignoreCache": true }), |_| ());
                    Ok(())
                }
                Stop => core.Stop(),
                Devtools => core.OpenDevToolsWindow(),
                ZoomIn => return self.zoom_site(&url, zoom::step(zoom, true)),
                ZoomOut => return self.zoom_site(&url, zoom::step(zoom, false)),
                ZoomReset => return self.zoom_site(&url, 1.0),
            }
        };
        if let Err(err) = done {
            eprintln!("a page did not take {action:?}: {err}");
        }
    }

    /// Reload where WebView2's own has nothing to load: a page that died with the browser or hangs,
    /// and one left blank instead of opening its address.
    fn reopen(&mut self, id: &str) -> bool {
        if self.pages.get(id).is_some_and(|page| page.hung) {
            self.end_asks(id);
            let asked = self.pages.get(id).map(Page::url);
            self.keep_window(id);
            if let Some(page) = self.pages.get_mut(id) {
                page.lose_view_of(asked.unwrap_or_default());
            }
        }
        let Some(page) = self.pages.get_mut(id) else {
            return false;
        };
        let address = if page.view.is_none() {
            Url::parse(&page.url()).ok()
        } else {
            page.unopened()
        };
        let Some(url) = address else { return false };
        let (id, down) = (id.to_string(), page.scroll());
        self.when_on(move |pages, on| {
            if !pages.pages.contains_key(&id) {
                return;
            }
            match on.and_then(|()| pages.make(&id)) {
                Ok(()) => pages.load(&id, url, false, Some(down)),
                Err(err) => eprintln!("a page could not be made again: {err}"),
            }
        });
        true
    }

    /// Every open page of a site zooms with it, as in any browser.
    fn zoom_site(&mut self, address: &str, zoom: f64) {
        self.zooms.set(address, zoom);
        let site = zoom::site(address);
        let ids: Vec<String> = self
            .pages
            .iter()
            .filter(|(_, page)| zoom::site(&page.url()) == site)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.zoom_for_site(&id);
        }
    }

    pub fn zoom_for_site(&mut self, id: &str) {
        if let Some(page) = self.pages.get(id)
            && let Some(view) = &page.view
        {
            // Set even when it is the same: what the owner set himself lasts only until the next load.
            let _ = unsafe { view.controller().SetZoomFactor(self.zooms.of(&page.url())) };
        }
        self.refresh(id);
    }

    pub fn zoomed_by_owner(&mut self, id: &str) {
        let Some(page) = self.pages.get(id) else {
            return;
        };
        let (url, mut zoom) = (page.url(), 1.0);
        if let Some(view) = &page.view {
            let _ = unsafe { view.controller().ZoomFactor(&mut zoom) };
        }
        if !zoom::is_same(zoom, self.zooms.of(&url)) {
            self.zoom_site(&url, zoom);
        }
    }

    pub fn find(&mut self, id: &str, text: &str, back: bool, reply: Reply<Matches>) {
        let Browser::On { env, .. } = &self.browser else {
            return;
        };
        let Some(page) = self.pages.get_mut(id) else {
            return;
        };
        let Some(core) = page.core() else { return };
        if page.finder.is_none() {
            page.finder = Finder::new(&core).ok();
        }
        let Some(finder) = &mut page.finder else {
            return;
        };
        if let Err(err) = finder.look_for(env, text, back, reply.clone()) {
            eprintln!("a page could not be searched: {err}");
        }
        let id = id.to_string();
        after(&self.app, FIND_WITHIN, move || {
            here(move |pages| {
                let page = pages.pages.get(&id);
                if let Some(finder) = page.and_then(|page| page.finder.as_ref())
                    && !reply.is_answered()
                {
                    finder.answer_waiting();
                    reply.send(finder.now());
                }
            });
        });
    }

    pub fn end_find(&mut self, id: &str) {
        if let Some(finder) = self.pages.get_mut(id).and_then(|page| page.finder.as_mut()) {
            finder.stop();
        }
    }

    pub fn frame_moved(&mut self, id: &str, session: String, there: bool) {
        if let Some(page) = self.pages.get_mut(id) {
            page.frames.retain(|frame| *frame != session);
            if there {
                // Only one of another site gets a process of its own.
                page.has_guest();
                page.frames.push(session);
            }
        }
    }

    fn is_on(&self) -> bool {
        matches!(self.browser, Browser::On { .. })
    }
}

fn read_all(stream: &IStream) -> Vec<u8> {
    let mut all = Vec::new();
    let mut part = [0u8; 4096];
    loop {
        let mut read = 0;
        // SAFETY: the buffer and its length belong together.
        let result =
            unsafe { stream.Read(part.as_mut_ptr().cast(), part.len() as u32, Some(&mut read)) };
        if result.is_err() || read == 0 {
            return all;
        }
        all.extend_from_slice(&part[..read as usize]);
    }
}
