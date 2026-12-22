//! One page: its window, what the interface was told of it, and what it would lose.

use std::time::{Duration, Instant};

use tauri::Url;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2, ICoreWebView2_3, ICoreWebView2_8,
};
use webview2_com::TrySuspendCompletedHandler;
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
};
use windows::core::{HSTRING, Interface, Result};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::{Rect, WebView, WebViewExtWindows};

use super::area::{Cut, Rounded};
use super::files::Servers;
use super::find::Finder;
use super::view::{flag, text};
use super::watch::Watched;
use super::{Holds, PageState};

const BLANK: &str = "about:blank";
/// The interface gets both with every state, and a page makes them as long as it likes.
const MAX_ADDRESS: usize = 64 * 1024;
const MAX_TITLE: usize = 1024;
const SUSPEND_AFTER: Duration = Duration::from_secs(10 * 60);
/// A page that has not answered by then may have lost the question.
const ANSWERS_WITHIN: Duration = Duration::from_secs(10);

/// Waiting for the page's `NavigationStarting`, which names the real one.
const ASKED: u64 = 0;

#[derive(Default)]
pub struct Page {
    /// None once the browser's process has died, until the page is made again.
    pub view: Option<WebView>,
    pub servers: Servers,
    pub opener: Option<String>,
    /// What the shell was asked to load, until a document has taken the page over.
    asked: Option<String>,
    /// Another page can write into what shows here: nothing has loaded yet, or the page left for an
    /// empty one. It then has no address, lest one site's words stand under another's name.
    is_open_to_others: bool,
    navigation: Option<u64>,
    pub scroll_to: Option<f64>,
    pub icon: Option<String>,
    pub fetching_icon: bool,
    pub icon_changed: bool,
    pub gone: bool,
    pub hung: bool,
    /// Something else shows than its address: an error page, or nothing.
    failed: bool,
    /// The shell left it blank instead of loading its address.
    left_blank: bool,
    /// The last file that was refused to this load, for the page itself or a frame.
    refused_file: Option<Url>,
    pub downloading: bool,
    pub watched: Watched,
    looking: Option<Instant>,
    /// The sessions of its frames that run in processes of their own.
    pub frames: Vec<String>,
    pub finder: Option<Finder>,
    pub visible: bool,
    hidden_since: Option<Instant>,
    laid: Option<(windows::Win32::Foundation::RECT, Cut)>,
    /// As the interface last heard it.
    pub told: Option<PageState>,
    /// Reading its state is what costs, news or not.
    read_at: Option<Instant>,
    /// Waits to be told.
    is_changed: bool,
}

impl Page {
    pub fn new(view: Option<WebView>, servers: Servers, opener: Option<String>) -> Self {
        Self {
            view,
            servers,
            is_open_to_others: opener.is_some(),
            opener,
            hidden_since: Some(Instant::now()),
            ..Self::default()
        }
    }

    pub fn core(&self) -> Option<ICoreWebView2> {
        self.view.as_ref().map(WebViewExtWindows::webview)
    }

    /// What the page's own window shows, `about:blank` before anything loaded.
    pub fn source(&self) -> String {
        self.core()
            .map(|core| text(|to| unsafe { core.Source(to) }))
            .unwrap_or_default()
    }

    pub fn is_blank(&self) -> bool {
        is_blank(&self.source())
    }

    /// With everything in it. Only `url` may leave the shell.
    pub fn address(&self) -> String {
        self.address_of(self.source())
    }

    /// As the interface may show and keep it.
    pub fn url(&self) -> String {
        told(self.address())
    }

    fn address_of(&self, source: String) -> String {
        if !is_blank(&source) {
            source
        } else if self.is_open_to_others {
            BLANK.into()
        } else {
            self.asked.clone().unwrap_or(source)
        }
    }

    pub fn will_load(&mut self, address: &Url) {
        // Going to a part of the open document starts no navigation.
        let stays = address.fragment().is_some()
            && Url::parse(&self.source()).is_ok_and(|open| whole(&open) == whole(address));
        self.navigation = (!stays).then_some(ASKED);
        self.asked = Some(address.to_string());
        self.left_blank = false;
    }

    pub fn is_asked_for(&self, address: &Url) -> bool {
        self.asked.as_deref() == Some(address.as_str())
    }

    /// The asked address, if the page is blank instead of showing it.
    pub fn unopened(&self) -> Option<Url> {
        let asked = Url::parse(self.asked.as_deref()?).ok()?;
        (self.is_blank() && self.navigation.is_none() && asked.as_str() != BLANK).then_some(asked)
    }

    pub fn navigate(&mut self, address: &str) -> Result<()> {
        let Some(core) = self.core() else {
            return Ok(());
        };
        // SAFETY: a live page, called on the main thread, as in the rest of this file.
        let started = unsafe { core.Navigate(&HSTRING::from(address)) };
        if started.is_err() {
            self.navigation = None;
        }
        started
    }

    /// Leaves the page empty at the address it was asked for, `refused` or empty itself.
    pub fn stay_blank(&mut self, refused: bool) {
        self.navigation = None;
        self.left_blank = refused;
        self.failed = refused;
        if !self.is_blank() || self.is_open_to_others {
            self.navigation = Some(ASKED);
            let _ = self.navigate(BLANK);
        }
    }

    pub fn navigation_started(&mut self, navigation: u64) {
        self.navigation = Some(navigation);
        self.refused_file = None;
        self.gone = false;
        self.hung = false;
        if let Some(finder) = &mut self.finder {
            finder.forget();
        }
    }

    /// Comes only when a document takes the page over: not for a navigation that was cancelled or
    /// became a download.
    pub fn content_loading(&mut self, is_error_page: bool) {
        let is_refused = self.refused_file.as_ref().is_some_and(|refused| {
            Url::parse(&self.source()).is_ok_and(|shown| whole(&shown) == *refused)
        });
        let is_blank = self.is_blank();
        self.is_open_to_others = is_blank && !self.left_blank;
        self.failed = if is_blank {
            self.left_blank
        } else {
            is_error_page || is_refused
        };
        self.watched = Watched::default();
        if is_error_page {
            // Nothing more comes, and the word that it ended can stay away on a busy computer.
            self.navigation = None;
        }
    }

    pub fn file_refused(&mut self, url: &Url) {
        self.refused_file = Some(whole(url));
    }

    /// False for one that another has replaced.
    pub fn navigation_ended(&mut self, navigation: u64) -> bool {
        let is_last = self.navigation == Some(navigation);
        if is_last {
            self.navigation = None;
        }
        is_last
    }

    /// Its window is no use any more; what the interface sees stays.
    pub fn lose_view(&mut self) {
        self.asked = Some(self.address());
        // No other page reaches the window it gets next.
        self.is_open_to_others = false;
        self.fetching_icon = false;
        self.view = None;
        self.finder = None;
        self.frames.clear();
        self.navigation = None;
        self.visible = false;
        self.laid = None;
        self.looking = None;
        self.scroll_to = Some(self.scroll());
        self.gone = true;
        self.hung = false;
        self.failed = false;
    }

    /// How far down it is, or will be once it has loaded.
    pub fn scroll(&self) -> f64 {
        self.scroll_to.unwrap_or(self.watched.scroll)
    }

    /// It was never made, and does not load either.
    pub fn not_made(&mut self) {
        self.navigation = None;
        self.gone = true;
    }

    /// What it would lose. A dead one has lost it; one that hangs may yet come back.
    fn holds(&self, opener_is_open: bool) -> Option<Holds> {
        if self.gone && !self.hung {
            return None;
        }
        first_reason(
            self.downloading,
            self.watched.playing || self.is_playing_sound(),
            self.watched.typed,
            opener_is_open,
        )
    }

    pub fn is_playing_sound(&self) -> bool {
        self.core()
            .and_then(|core| core.cast::<ICoreWebView2_8>().ok())
            .is_some_and(|core| flag(|to| unsafe { core.IsDocumentPlayingAudio(to) }))
    }

    pub fn state(&self, id: &str, opener_is_open: bool) -> PageState {
        let mut zoom = 1.0;
        if let Some(view) = &self.view {
            let _ = unsafe { view.controller().ZoomFactor(&mut zoom) };
        }
        let is = |read: fn(&ICoreWebView2, *mut windows::core::BOOL) -> Result<()>| {
            self.core().is_some_and(|core| flag(|to| read(&core, to)))
        };
        let source = self.source();
        let waits = is_blank(&source) && !self.is_open_to_others && self.asked.is_some();
        let title = match self.core() {
            Some(_) if self.failed || waits => String::new(),
            Some(core) => text(|to| unsafe { core.DocumentTitle(to) }),
            None => self
                .told
                .as_ref()
                .map(|told| told.title.clone())
                .unwrap_or_default(),
        };
        PageState {
            id: id.into(),
            url: told(self.address_of(source)),
            title: short(title, MAX_TITLE),
            icon: self.icon.clone(),
            loading: self.navigation.is_some(),
            can_go_back: is(|core, to| unsafe { core.CanGoBack(to) }),
            can_go_forward: is(|core, to| unsafe { core.CanGoForward(to) }),
            zoom,
            full_screen: is(|core, to| unsafe { core.ContainsFullScreenElement(to) }),
            gone: self.gone,
            failed: self.failed,
            holds: self.holds(opener_is_open),
        }
    }

    /// Whether the interface has not heard this yet. It counts as told from here on.
    pub fn is_news(&mut self, state: &PageState) -> bool {
        self.is_changed = false;
        self.read_at = Some(Instant::now());
        let is_news = self.told.as_ref() != Some(state);
        if is_news {
            self.told = Some(state.clone());
        }
        is_news
    }

    /// How long until its state may be read again, or None when one waits already.
    pub fn may_tell_in(&mut self, every: Duration) -> Option<Duration> {
        if self.is_changed {
            return None;
        }
        let since = self.read_at.map_or(every, |at| at.elapsed());
        let wait = every.saturating_sub(since);
        self.is_changed = !wait.is_zero();
        Some(wait)
    }

    /// WebView2 learns of its window's moves from its program alone; its lists open by it.
    pub fn moved(&self) {
        if let Some(view) = &self.view {
            let _ = unsafe { view.controller().NotifyParentWindowPositionChanged() };
        }
    }

    /// True when it was hidden until now.
    pub fn show(&mut self, area: &Rounded, holes: &[Rounded], scale: f64) -> bool {
        let Some(view) = &self.view else {
            return false;
        };
        let at = area.in_pixels(scale);
        let cut = Cut::new(area, holes, scale);
        let laid = self.laid.as_ref();
        if laid.is_none_or(|(was, _)| *was != at) {
            let _ = view.set_bounds(Rect {
                position: PhysicalPosition::new(at.left, at.top).into(),
                size: PhysicalSize::new(at.right - at.left, at.bottom - at.top).into(),
            });
        }
        if laid.is_none_or(|(_, was)| *was != cut) {
            cut.apply(view.hwnd());
        }
        self.laid = Some((at, cut));
        if !self.visible {
            let _ = view.set_visible(true);
            let raise = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            let _ = unsafe { SetWindowPos(view.hwnd(), Some(HWND_TOP), 0, 0, 0, 0, raise) };
            self.moved();
            self.visible = true;
            self.hidden_since = None;
            return true;
        }
        false
    }

    pub fn hide(&mut self) {
        if let Some(view) = &self.view {
            let _ = view.set_visible(false);
        }
        self.visible = false;
        self.hidden_since = Some(Instant::now());
    }

    pub fn is_suspended(&self) -> bool {
        self.core()
            .and_then(|core| core.cast::<ICoreWebView2_3>().ok())
            .is_some_and(|core| flag(|to| unsafe { core.IsSuspended(to) }))
    }

    pub fn suspend_if_forgotten(&self) {
        let long_hidden = self
            .hidden_since
            .is_some_and(|since| since.elapsed() >= SUSPEND_AFTER);
        if !long_hidden || self.watched.playing || self.is_playing_sound() || self.is_suspended() {
            return;
        }
        if let Some(core) = self.core()
            && let Ok(core) = core.cast::<ICoreWebView2_3>()
        {
            let done = TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
            let _ = unsafe { core.TrySuspend(&done) };
        }
    }

    /// Whether to ask the page how it is: not a sleeping one, nor one that still owes an answer.
    pub fn may_look(&mut self) -> bool {
        let owes = self
            .looking
            .is_some_and(|since| since.elapsed() < ANSWERS_WITHIN);
        let may = self.view.is_some() && !owes && !self.is_suspended();
        if may {
            self.looking = Some(Instant::now());
        }
        may
    }

    pub fn looked(&mut self, watched: Option<Watched>) {
        self.looking = None;
        let Some(watched) = watched else { return };
        self.watched = watched;
        if self.hung {
            self.hung = false;
            self.gone = false;
        }
    }
}

fn is_blank(address: &str) -> bool {
    matches!(address, "" | BLANK)
}

/// Without a name and password, which can pass for the site itself in front of it. One that is too
/// long has no address: a part of it would open something else. Nor has one that the parser refuses,
/// as the engine opens some of those and a name could stand in it unseen.
fn told(address: String) -> String {
    if address.is_empty() {
        return address;
    }
    let Ok(mut url) = Url::parse(&address) else {
        return BLANK.into();
    };
    let address = if url.username().is_empty() && url.password().is_none() {
        address
    } else if url.set_username("").is_ok() && url.set_password(None).is_ok() {
        url.into()
    } else {
        BLANK.into()
    };
    if address.len() > MAX_ADDRESS {
        return BLANK.into();
    }
    address
}

/// The address of the whole document, without the part of it.
fn whole(address: &Url) -> Url {
    let mut whole = address.clone();
    whole.set_fragment(None);
    whole
}

fn short(mut text: String, most: usize) -> String {
    text.truncate(text.floor_char_boundary(most));
    text
}

fn first_reason(
    downloading: bool,
    playing: bool,
    typed: bool,
    opener_is_open: bool,
) -> Option<Holds> {
    let reasons = [
        (downloading, Holds::Downloading),
        (playing, Holds::Playing),
        (typed, Holds::Typed),
        (opener_is_open, Holds::Popup),
    ];
    reasons
        .into_iter()
        .find_map(|(holds, reason)| holds.then_some(reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_with_two_reasons_reports_the_first() {
        assert_eq!(
            first_reason(true, true, true, true),
            Some(Holds::Downloading)
        );
        assert_eq!(first_reason(false, true, true, true), Some(Holds::Playing));
        assert_eq!(first_reason(false, false, true, true), Some(Holds::Typed));
        assert_eq!(first_reason(false, false, false, true), Some(Holds::Popup));
        assert_eq!(first_reason(false, false, false, false), None);
    }

    #[test]
    fn a_dead_page_holds_nothing_and_a_hanging_one_still_does() {
        let mut page = Page {
            gone: true,
            hung: true,
            watched: Watched {
                typed: true,
                ..Watched::default()
            },
            ..Page::default()
        };
        assert_eq!(page.holds(true), Some(Holds::Typed));
        page.lose_view();
        assert_eq!(page.holds(true), None);
    }

    #[test]
    fn a_page_that_changes_without_end_waits_for_its_turn_and_one_that_ended_does_not() {
        let every = Duration::from_secs(60);
        let mut page = Page::default();
        assert_eq!(page.may_tell_in(every), Some(Duration::ZERO));
        let state = page.state("a", false);
        assert!(page.is_news(&state) && !page.is_news(&state));
        assert!(page.may_tell_in(every).is_some_and(|wait| !wait.is_zero()));
        assert_eq!(page.may_tell_in(every), None);

        page.read_at = Instant::now().checked_sub(every);
        assert!(!page.is_news(&state));
        let wait = page.may_tell_in(every);
        assert!(
            wait.is_some_and(|wait| !wait.is_zero()),
            "it was read just now"
        );
    }

    #[test]
    fn the_interface_gets_an_address_without_a_name_and_whole_or_not_at_all() {
        let long = |length: usize| "a".repeat(length);
        for (address, seen) in [
            (
                "http://a.example:pw@b.example:81/c?d#e",
                "http://b.example:81/c?d#e",
            ),
            ("http://a.example@b.example/", "http://b.example/"),
            ("http://:pw@b.example/", "http://b.example/"),
            ("https://b.example/@c:d", "https://b.example/@c:d"),
            ("file:///D:/a%20b.html", "file:///D:/a%20b.html"),
            // The engine opens hosts that the parser refuses.
            ("http://bank.example:pw@xn--a.example/", BLANK),
            ("http://xn--a.example/", BLANK),
            (BLANK, BLANK),
            ("", ""),
        ] {
            assert_eq!(told(address.into()), seen);
        }
        let most = format!("https://b.example/{}", long(MAX_ADDRESS - 18));
        assert_eq!(told(most.clone()), most);
        assert_eq!(told(most.clone() + "a"), BLANK);
        assert_eq!(
            told(format!("http://xn--a.example/{}", long(MAX_ADDRESS))),
            BLANK
        );
        let diagram = format!("https://b.example/#{}", long(60_000));
        assert_eq!(told(diagram.clone()), diagram);
        let name = format!("https://{}@b.example/", long(MAX_ADDRESS));
        assert_eq!(told(name), "https://b.example/");
    }

    #[test]
    fn a_page_that_died_still_knows_the_name_in_its_address() {
        let address = "http://a:pw@b.example/";
        let mut page = Page::new(None, Servers::default(), None);
        page.will_load(&Url::parse(address).unwrap());
        page.lose_view();
        assert_eq!(
            (page.address().as_str(), page.url().as_str()),
            (address, "http://b.example/")
        );
    }

    #[test]
    fn an_endless_title_is_cut_between_letters() {
        assert_eq!(short("aé".into(), 2), "a");
        assert_eq!(short("aé".into(), 3), "aé");
    }

    #[test]
    fn an_opened_page_has_no_address_until_it_has_a_document_of_its_own() {
        let address = Url::parse("https://a.example/").unwrap();
        let mut page = Page::new(None, Servers::default(), Some("opener".into()));
        page.will_load(&address);
        assert_eq!(page.url(), BLANK);
        page.navigation_ended(ASKED);
        assert_eq!(page.url(), BLANK);

        let mut own = Page::new(None, Servers::default(), None);
        own.will_load(&address);
        assert_eq!(own.url(), address.as_str());
        own.content_loading(false);
        assert_eq!(own.url(), BLANK, "it went to an empty page by itself");
    }

    #[test]
    fn a_page_keeps_its_place_until_it_is_there_again() {
        let mut page = Page {
            watched: Watched {
                scroll: 300.0,
                ..Watched::default()
            },
            ..Page::default()
        };
        page.navigation_started(1);
        assert_eq!(page.scroll(), 300.0);
        page.lose_view();
        assert_eq!(page.scroll(), 300.0);
        page.content_loading(true);
        assert_eq!(page.scroll(), 300.0);
    }

    #[test]
    fn what_a_page_lacks_is_left_out_and_never_null() {
        let state = Page::default().state("a", false);
        assert_eq!(
            serde_json::to_value(state).unwrap(),
            serde_json::json!({
                "id": "a", "url": "", "title": "", "loading": false, "can_go_back": false,
                "can_go_forward": false, "zoom": 1.0, "full_screen": false, "gone": false,
            })
        );
        let held = Page {
            icon: Some("data:,".into()),
            ..Page::default()
        };
        let state = serde_json::to_value(held.state("a", true)).unwrap();
        assert_eq!(
            (&state["icon"], &state["holds"]),
            (&"data:,".into(), &"popup".into())
        );
    }
}
