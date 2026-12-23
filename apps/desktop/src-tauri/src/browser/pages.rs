//! Every open page, and the browser they share. All of it lives on the main thread, which alone may
//! touch a page, and none of it exists until the first page opens.

pub mod asking;
pub mod downloading;
mod layout;
mod saving;
mod starting;
mod telling;
mod tooling;
mod turns;
mod working;

#[cfg(test)]
pub use turns::is_held;
pub use turns::{here, shut, waits_before_exit, with, without_turns};

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use tauri::{AppHandle, Url, async_runtime};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2, ICoreWebView2Controller, ICoreWebView2Environment,
};
use wry::{WebView, WebViewExtWindows};

use super::area::Rounded;
use super::asks::Asks;
use super::cookies::Kept;
use super::downloads::Downloads;
use super::downloads::kept::Record;
use super::files::Servers;
use super::find::Finder;
use super::keyboard::Keyboard;
use super::main_thread::{Reply, after, aside};
use super::page::{Asked, Page};
use super::process::Process;
use super::sign_ins::{OffMain, SignIns};
use super::view::Name;
use super::zoom::{self, Zooms};
use super::{
    CLOSED_EVENT, KEY_EVENT, Matches, OPENED_EVENT, OpenedPage, PageAction, PageKey, address, cdp,
    claude, page_text, tell, tell_notice, view, watch,
};

const FIND_WITHIN: Duration = Duration::from_secs(1);
/// A page whose text takes longer is searched without knowing whether there is anything to find.
const READ_WITHIN: Duration = Duration::from_millis(600);

type Started = Box<dyn FnOnce(&mut Pages, Result<(), String>)>;

/// The window was resized, moved to a screen of another scale, hidden, minimised or shown.
pub fn window_changed() {
    here(Pages::window_changed);
}

pub fn window_moved() {
    here(Pages::window_moved);
}

/// The interface got the keyboard.
pub fn window_in_front() {
    here(Pages::give_back_keyboard);
}

/// The browser, shared by every page.
enum Browser {
    Off,
    Starting {
        waiting: Vec<Started>,
        keeper: Option<WebView>,
    },
    On {
        keeper: WebView,
        env: ICoreWebView2Environment,
        process: Process,
    },
}

pub struct Pages {
    app: AppHandle,
    folder: PathBuf,
    browser: Browser,
    /// The number of its last start, by which a late word of an earlier one is known.
    start: u64,
    /// The one that died, which can take a moment to be gone.
    ending: Option<Process>,
    pages: HashMap<String, Page>,
    front: Option<String>,
    /// The one the interface wants pictures of.
    pictured: Option<String>,
    area: Option<Rounded>,
    /// The tools stand at the area's right.
    pub is_joined: bool,
    /// The window's size when `area` was given, in CSS pixels.
    window: (f64, f64),
    holes: Vec<Rounded>,
    keyboard: Keyboard,
    /// The interface's own WebView, whose scale its measures are in.
    interface: Option<ICoreWebView2Controller>,
    zooms: Zooms,
    pub sign_ins: SignIns,
    ticks: u32,
    ticking: bool,
    idle_since: Instant,
    pub keep_idle: Duration,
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
    /// The next look at a local page's files is on its way.
    watching_files: bool,
}

/// The window of a closed page that WebView2 still downloads for.
struct KeptWindow {
    name: Name,
    view: WebView,
    servers: Servers,
}

impl Pages {
    pub fn interface_is(&mut self, interface: ICoreWebView2Controller) {
        self.interface = Some(interface);
    }

    fn new(app: AppHandle) -> Self {
        let data_dir = feresa_shell::places::data_dir();
        let kept = Kept::new(&data_dir, &feresa_shell::places::backup_dir(&data_dir));
        let folder = data_dir.join("browser");
        view::watch_window(&app);
        Self {
            sign_ins: SignIns::new(kept, OffMain(app.clone())),
            app,
            record: Arc::new(Record::new(folder.join("downloads.json"))),
            folder,
            browser: Browser::Off,
            start: 0,
            ending: None,
            pages: HashMap::new(),
            front: None,
            pictured: None,
            area: None,
            is_joined: false,
            window: (0.0, 0.0),
            holes: Vec::new(),
            keyboard: Keyboard::default(),
            interface: None,
            zooms: Zooms::default(),
            ticks: 0,
            ticking: false,
            idle_since: Instant::now(),
            keep_idle: saving::KEEP_IDLE,
            said_sign_in_again: false,
            exiting: false,
            asks: Asks::default(),
            noticed: None,
            downloads: Downloads::default(),
            going: Vec::new(),
            windows: Vec::new(),
            taking_left: false,
            watching_files: false,
        }
    }

    pub fn keeper(&self) -> Option<ICoreWebView2> {
        match &self.browser {
            Browser::On { keeper, .. } => Some(keeper.webview()),
            _ => None,
        }
    }

    pub fn page(&mut self, id: &str) -> Option<&mut Page> {
        self.pages.get_mut(id)
    }

    pub fn core(&self, id: &str) -> Option<ICoreWebView2> {
        self.pages.get(id)?.core()
    }

    #[cfg(test)]
    pub fn holes(&self) -> &[Rounded] {
        &self.holes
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
            page.will_load(&url);
            page.scroll_to = scroll;
            self.pages.insert(id.clone(), page);
        }
        let asked = Asked {
            id,
            url,
            typed,
            scroll,
        };
        self.when_on(move |pages, on| pages.open_on(on, asked, true, reply));
    }

    /// `again`: a browser that died under it is started once more.
    fn open_on(
        &mut self,
        on: Result<(), String>,
        asked: Asked,
        again: bool,
        reply: Reply<Result<(), String>>,
    ) {
        if !self.pages.contains_key(&asked.id) {
            // Closed meanwhile.
            reply.send(Ok(()));
            return;
        }
        let was_on = on.is_ok();
        let made = on.and_then(|()| self.make(&asked.id));
        // One can also be made and lose its browser at once.
        if was_on && again && !self.is_running() {
            self.when_on(move |pages, on| pages.open_on(on, asked, false, reply));
            return;
        }
        match made {
            Ok(()) => {
                self.load(asked, again);
                reply.send(Ok(()));
            }
            Err(err) => self.not_opened(&asked.id, err, &reply),
        }
    }

    fn not_opened(&mut self, id: &str, why: String, reply: &Reply<Result<(), String>>) {
        if let Some(page) = self.pages.get_mut(id) {
            page.not_made();
        }
        self.refresh(id);
        reply.send(Err(why));
    }

    /// Gives a page its window, if it has none.
    fn make(&mut self, id: &str) -> Result<(), String> {
        let Browser::On { env, process, .. } = &self.browser else {
            return Err("The browser stopped.".into());
        };
        let page = self.pages.get(id);
        if page.is_some_and(|page| page.view.is_some()) {
            return Ok(());
        }
        let servers = page.map(|page| page.servers.clone()).unwrap_or_default();
        let name = Name::new(id);
        let view = view::page(&self.app, env, &name, servers.clone(), Some(process))?;
        let new = || Page::new(None, servers, None);
        let page = self.pages.entry(id.into()).or_insert_with(new);
        page.view = Some(view);
        page.name = name;
        self.tools_for_new_window(id);
        Ok(())
    }

    fn load(&mut self, asked: Asked, again: bool) {
        let Some(page) = self.pages.get_mut(&asked.id) else {
            return;
        };
        page.on_its_way = again.then(|| asked.clone());
        let Asked {
            id,
            url,
            typed,
            scroll,
        } = asked;
        page.will_load(&url);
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
            let (id, asked) = (id.clone(), url.clone());
            aside(
                &self.app,
                move || address::stays_on_this_pc(&asked),
                move |stays| here(move |pages| pages.load_checked(&id, &url, stays)),
            );
        }
        self.lay_out();
        self.refresh(&id);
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
        let mut page = Page::new(Some(view), servers, Some(opener));
        page.name = name;
        match Url::parse(&url) {
            Ok(url) if url.as_str() != "about:blank" => page.will_load(&url),
            _ => page.stay_blank(false),
        }
        self.opened(page, behind);
    }

    /// `page` has its window, opener and name already.
    fn opened(&mut self, page: Page, behind: bool) {
        let id = page.name.now();
        let opened = OpenedPage {
            id: id.clone(),
            opener: page.opener.clone().unwrap_or_default(),
            url: page.url(),
            behind,
        };
        if let Some(opener) = page.opener.as_ref().and_then(|id| self.pages.get_mut(id)) {
            let name = claude::name_of(&id);
            opener
                .work
                .note(format!("It opened a new page, {name}: {}", opened.url));
        }
        self.pages.insert(id.clone(), page);
        tell(&self.app, OPENED_EVENT, opened);
        self.refresh(&id);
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
            if !is_frames && !page.is_at(address) {
                page.files.leave();
            }
            page.went(navigation, address, posted, is_frames);
        }
    }

    pub fn content_loading(&mut self, id: &str, is_error_page: bool) {
        self.end_asks(id);
        if let Some(page) = self.pages.get_mut(id) {
            page.content_loading(is_error_page);
            page.files.arrive();
        }
        self.zoom_for_site(id);
    }

    pub fn file_refused(&mut self, id: &str, url: &Url) {
        if let Some(page) = self.pages.get_mut(id) {
            page.file_refused(url);
        }
    }

    pub fn navigation_ended(&mut self, id: &str, navigation: u64) {
        if let Some(page) = self.pages.get_mut(id)
            && page.navigation_ended(navigation)
        {
            page.files.stay();
            if !page.is_blank()
                && let (Some(down), Some(core)) = (page.scroll_to.take(), page.core())
            {
                watch::scroll_to(&core, down);
            }
        }
        self.watch_files();
        self.refresh(id);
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

    pub fn close(&mut self, id: &str) {
        self.end_asks(id);
        self.keep_window(id);
        if self.pages.remove(id).is_none() {
            return;
        }
        if self.keyboard.page() == Some(id) {
            self.keyboard.is_for(None);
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
        let (Some(core), url) = (page.core(), page.address()) else {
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
            let asked = self.pages.get(id).map(Page::address);
            self.keep_window(id);
            if let Some(page) = self.pages.get_mut(id) {
                page.lose_view_of(asked.unwrap_or_default());
            }
        }
        let Some(page) = self.pages.get_mut(id) else {
            return false;
        };
        let address = if page.view.is_none() {
            Url::parse(&page.address()).ok()
        } else {
            page.unopened()
        };
        let Some(url) = address else { return false };
        let (id, down) = (id.to_string(), page.scroll());
        let nobody = Reply::new(async_runtime::channel(1).0);
        self.open(id, url, false, Some(down), nobody);
        true
    }

    /// Every open page of a site zooms with it, as in any browser.
    fn zoom_site(&mut self, address: &str, zoom: f64) {
        self.zooms.set(address, zoom);
        let site = zoom::site(address);
        let ids: Vec<String> = self
            .pages
            .iter()
            .filter(|(_, page)| zoom::site(&page.address()) == site)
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
            let _ = unsafe {
                view.controller()
                    .SetZoomFactor(self.zooms.of(&page.address()))
            };
        }
        self.refresh(id);
    }

    pub fn zoomed_by_owner(&mut self, id: &str) {
        let Some(page) = self.pages.get(id) else {
            return;
        };
        let (url, mut zoom) = (page.address(), 1.0);
        if let Some(view) = &page.view {
            let _ = unsafe { view.controller().ZoomFactor(&mut zoom) };
        }
        if !zoom::is_same(zoom, self.zooms.of(&url)) {
            self.zoom_site(&url, zoom);
        }
    }

    pub fn find(&mut self, id: &str, text: &str, back: bool, reply: Reply<Matches>) {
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
        match finder.look_for(text, back, reply.clone()) {
            Ok(None) => {}
            Ok(Some(search)) => {
                let (own, late) = (id.to_string(), id.to_string());
                page_text::may_hold(&core, &page.frames, text, move |may| {
                    here(move |pages| pages.begin_search(&own, search, may));
                });
                after(&self.app, READ_WITHIN, move || {
                    here(move |pages| pages.begin_search(&late, search, true));
                });
            }
            Err(err) => eprintln!("a page could not be searched: {err}"),
        }
        let id = id.to_string();
        after(&self.app, FIND_WITHIN, move || {
            here(move |pages| {
                if let Some(finder) = pages.finder(&id)
                    && !reply.is_answered()
                {
                    finder.answer_waiting();
                    reply.send(finder.now());
                }
            });
        });
    }

    fn begin_search(&mut self, id: &str, search: u64, may_be_there: bool) {
        let own = id.to_string();
        let started = move || {
            here(move |pages| {
                if let Some(finder) = pages.finder(&own) {
                    finder.started(search);
                }
            });
        };
        if let Browser::On { env, .. } = &self.browser
            && let Some(page) = self.pages.get_mut(id)
            && let Some(finder) = &mut page.finder
            && let Err(err) = finder.begin(env, search, may_be_there, started)
        {
            eprintln!("a page could not be searched: {err}");
        }
    }

    pub fn end_find(&mut self, id: &str) {
        if let Some(finder) = self.finder(id) {
            finder.stop();
        }
    }

    fn finder(&mut self, id: &str) -> Option<&mut Finder> {
        self.pages.get_mut(id)?.finder.as_mut()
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
}
