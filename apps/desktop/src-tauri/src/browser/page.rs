//! One page: its window, what the interface was told of it, and what it would lose.

use std::collections::VecDeque;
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
use super::cookies::is_same_site;
use super::files::Servers;
use super::find::Finder;
use super::view::{Name, flag, text};
use super::watch::Watched;
use super::{Holds, PageState};

const BLANK: &str = "about:blank";
const SUSPEND_AFTER: Duration = Duration::from_secs(10 * 60);
/// A page that has not answered by then may have lost the question.
const ANSWERS_WITHIN: Duration = Duration::from_secs(10);

/// Waiting for the page's `NavigationStarting`, which names the real one.
const ASKED: u64 = 0;

/// Enough to know the one that became a download, among those of its frames.
const TRIPS: usize = 32;

/// The way of a navigation, of the page or a frame.
struct Trip {
    id: u64,
    first: Url,
    last: Url,
    /// Asking again would send its form again.
    posted: bool,
    is_frames: bool,
}

/// How a download was asked for.
#[derive(Debug, Default, PartialEq)]
pub struct Way {
    /// Where it can be asked for again, the best first.
    pub addresses: Vec<Url>,
    /// The page itself went there, and no frame in it.
    pub is_top: bool,
}

#[derive(Default)]
pub struct Page {
    /// None once the browser's process has died, until the page is made again.
    pub view: Option<WebView>,
    pub servers: Servers,
    pub opener: Option<String>,
    /// What the shell was asked to load, while the page itself is still blank.
    asked: Option<String>,
    navigation: Option<u64>,
    pub scroll_to: Option<f64>,
    pub icon: Option<String>,
    pub gone: bool,
    pub hung: bool,
    /// Something else shows than its address: an error page, or nothing.
    failed: bool,
    /// The shell left it blank instead of loading its address.
    left_blank: bool,
    /// The last file that was refused to this load, for the page itself or a frame.
    refused_file: Option<Url>,
    pub downloading: bool,
    /// Whether it ever had a document.
    has_shown: bool,
    trips: VecDeque<Trip>,
    /// A form that was sent is no longer among the trips.
    lost_form: bool,
    /// Its document has or had a frame of another site, which can start things in its place.
    has_guests: bool,
    /// What its window calls itself in its events.
    pub name: Name,
    /// It was opened only for WebView2's question about a file, and closes with it.
    pub is_for_held: bool,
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
}

impl Page {
    pub fn new(view: Option<WebView>, servers: Servers, opener: Option<String>) -> Self {
        Self {
            view,
            servers,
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
        matches!(self.source().as_str(), "" | BLANK)
    }

    pub fn url(&self) -> String {
        let source = self.source();
        if !matches!(source.as_str(), "" | BLANK) {
            return source;
        }
        self.asked.clone().unwrap_or(source)
    }

    pub fn will_load(&mut self, address: String) {
        self.asked = Some(address);
        self.left_blank = false;
        self.navigation = Some(ASKED);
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
        if !self.is_blank() {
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
            Url::parse(&self.source()).is_ok_and(|mut shown| {
                shown.set_fragment(None);
                shown == *refused
            })
        });
        self.has_guests = false;
        self.has_shown |= !self.is_blank();
        self.failed = if self.is_blank() {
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

    /// It was opened for an address and has shown nothing yet. One that a script fills instead has no
    /// address.
    pub fn is_for_a_file(&self) -> bool {
        !self.has_shown && self.is_blank() && !matches!(self.url().as_str(), "" | BLANK)
    }

    /// The page's address, when it is certain that no other site in it started something.
    pub fn sender(&self) -> Option<String> {
        let source = self.source();
        (!self.has_guests && source.starts_with("http")).then_some(source)
    }

    pub fn has_guest(&mut self) {
        self.has_guests = true;
    }

    /// Told of every navigation, and again for each address it is sent on to.
    pub fn went(&mut self, id: u64, address: &str, posted: bool, is_frames: bool) {
        let url = Url::parse(address).ok();
        if is_frames && !address.starts_with("about:") {
            let own = Url::parse(&self.source()).ok();
            let both = own.as_ref().zip(url.as_ref());
            self.has_guests |= !both.is_some_and(|(own, url)| is_same_site(own, url));
        }
        let Some(mut url) = url else { return };
        url.set_fragment(None);
        if let Some(trip) = self.trips.iter_mut().find(|trip| trip.id == id) {
            trip.last = url;
            trip.posted |= posted;
            return;
        }
        if self.trips.len() == TRIPS {
            let harmless = self.trips.iter().position(|trip| !trip.posted);
            self.lost_form |= harmless.is_none();
            self.trips.remove(harmless.unwrap_or(0));
        }
        self.trips.push_back(Trip {
            id,
            first: url.clone(),
            last: url,
            posted,
            is_frames,
        });
    }

    /// How a download that ended up at `address` was asked for. The first address comes first: the
    /// last can be signed for a short time. None when a form may have led there.
    pub fn way_to(&self, address: &str) -> Way {
        let Ok(mut url) = Url::parse(address) else {
            return Way::default();
        };
        url.set_fragment(None);
        let there = || self.trips.iter().filter(|trip| trip.last == url);
        let last = there().next_back();
        let is_top = last.is_some_and(|trip| !trip.is_frames);
        let mut addresses = match last {
            _ if there().any(|trip| trip.posted) => Vec::new(),
            None if self.lost_form => Vec::new(),
            Some(trip) if trip.first != url => vec![trip.first.clone(), url],
            _ => vec![url],
        };
        addresses.retain(|url| matches!(url.scheme(), "http" | "https"));
        Way { addresses, is_top }
    }

    pub fn file_refused(&mut self, mut url: Url) {
        url.set_fragment(None);
        self.refused_file = Some(url);
    }

    /// False for one that another has replaced.
    pub fn navigation_ended(&mut self, navigation: u64) -> bool {
        let is_last = self.navigation == Some(navigation);
        if is_last {
            self.navigation = None;
        }
        is_last
    }

    pub fn source_changed(&mut self) {
        if !self.is_blank() {
            self.asked = None;
        }
    }

    /// Its window is no use any more; what the interface sees stays.
    pub fn lose_view(&mut self) {
        self.lose_view_of(self.url());
    }

    /// The same when its window has already gone elsewhere.
    pub fn lose_view_of(&mut self, address: String) {
        self.asked = Some(address);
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
        let title = match self.core() {
            Some(_) if self.failed => String::new(),
            Some(_) if self.is_blank() && self.asked.is_some() => String::new(),
            Some(core) => text(|to| unsafe { core.DocumentTitle(to) }),
            None => self
                .told
                .as_ref()
                .map(|told| told.title.clone())
                .unwrap_or_default(),
        };
        PageState {
            id: id.into(),
            url: self.url(),
            title,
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

    pub fn show(&mut self, area: &Rounded, holes: &[Rounded], scale: f64) {
        let Some(view) = &self.view else { return };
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
            self.visible = true;
            self.hidden_since = None;
        }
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
    fn a_download_is_asked_for_where_its_link_led_and_never_with_a_form() {
        let mut page = Page::default();
        page.went(1, "https://a.com/get#x", false, false);
        page.went(1, "https://cdn.com/f?signed", false, false);
        page.went(2, "https://a.com/form", true, false);
        page.went(2, "https://a.com/made.zip", false, false);
        let addresses = |page: &Page, last: &str| -> Vec<String> {
            let all = page.way_to(last).addresses.into_iter();
            all.map(String::from).collect()
        };
        assert_eq!(
            addresses(&page, "https://cdn.com/f?signed"),
            ["https://a.com/get", "https://cdn.com/f?signed"]
        );
        assert_eq!(addresses(&page, "https://a.com/made.zip"), [""; 0]);
        let unknown = "https://a.com/other";
        assert_eq!(addresses(&page, unknown), [unknown]);
        assert_eq!(addresses(&page, "blob:https://a.com/x"), [""; 0]);
        for id in 3..100 {
            page.went(id, "https://a.com/", false, true);
        }
        assert_eq!(page.trips.len(), TRIPS);
        assert_eq!(addresses(&page, "https://a.com/made.zip"), [""; 0]);
        page.went(100, "https://a.com/made.zip", false, false);
        assert_eq!(addresses(&page, "https://a.com/made.zip"), [""; 0]);
        for id in 101..200 {
            page.went(id, "https://a.com/sent", true, true);
        }
        assert_eq!(addresses(&page, unknown), [""; 0], "a form went missing");
        assert_eq!(addresses(&page, "https://a.com/"), [""; 0]);
    }

    #[test]
    fn who_sent_a_download_is_known_only_without_frames_of_others() {
        let mut page = Page::default();
        assert!(!page.has_guests);
        page.went(1, "about:srcdoc", false, true);
        assert!(!page.has_guests);
        page.went(2, "https://b.com/", false, false);
        assert!(!page.has_guests && page.way_to("https://b.com/").is_top);
        page.went(3, "https://b.com/frame", false, true);
        assert!(page.has_guests && !page.way_to("https://b.com/frame").is_top);
        page.content_loading(false);
        assert!(!page.has_guests);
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
