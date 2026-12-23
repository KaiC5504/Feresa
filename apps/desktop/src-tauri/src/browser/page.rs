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
use super::changes::Files;
use super::claude::Work;
use super::cookies::is_same_site;
use super::files::Servers;
use super::find::Finder;
use super::tools::{self, Tools};
use super::view::{Name, flag, text};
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

/// Enough to know the one that became a download, among those of its frames.
const TRIPS: usize = 32;

/// The way of a navigation, of the page or a frame. The browser also goes to addresses that nobody
/// else can read, which are None.
struct Trip {
    id: u64,
    first: Option<Url>,
    last: Option<Url>,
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

/// What a page was asked to open.
#[derive(Clone)]
pub struct Asked {
    pub id: String,
    pub url: Url,
    /// The owner typed or picked this address, which may then be a file on a server.
    pub typed: bool,
    pub scroll: Option<f64>,
}

#[derive(Default)]
pub struct Page {
    /// None once the browser's process has died, until the page is made again.
    pub view: Option<WebView>,
    pub servers: Servers,
    pub opener: Option<String>,
    /// What the shell was asked to load, until a document has taken the page over.
    asked: Option<String>,
    /// Set until a document comes or its navigation ends, and only for a first try: a browser that
    /// dies meanwhile is asked for it once more.
    pub on_its_way: Option<Asked>,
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
    /// The browser paints it, also while Claude works in it and nobody sees it.
    pub visible: bool,
    /// It is where the owner can see it.
    pub is_seen: bool,
    pub work: Work,
    pub tools: Tools,
    /// What the local page that shows was made from.
    pub files: Files,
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

    pub fn forget_address(&mut self) {
        self.asked = Some(BLANK.into());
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
        self.on_its_way = None;
        self.navigation = None;
        self.left_blank = refused;
        self.failed = refused;
        if !self.is_blank() || self.is_open_to_others {
            self.navigation = Some(ASKED);
            let _ = self.navigate(BLANK);
        }
    }

    /// Whether going to `address` loads the same document again.
    pub fn is_at(&self, address: &str) -> bool {
        let shown = Url::parse(&self.source()).ok();
        let next = Url::parse(address).ok();
        shown
            .zip(next)
            .is_some_and(|(shown, next)| whole(&shown) == whole(&next))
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
        if !is_blank {
            self.on_its_way = None;
        }
        self.has_guests = false;
        self.has_shown |= !is_blank;
        self.is_open_to_others = is_blank && !self.left_blank;
        self.failed = if is_blank {
            self.left_blank
        } else {
            is_error_page || is_refused
        };
        self.watched = Watched::default();
        self.work.new_document();
        if is_error_page {
            // Nothing more comes, and the word that it ended can stay away on a busy computer.
            self.navigation = None;
        }
    }

    /// It was opened for an address and has shown nothing yet. One that a script fills instead has no
    /// address.
    pub fn is_for_a_file(&self) -> bool {
        let asked = self.asked.as_deref();
        !self.has_shown && self.is_blank() && asked.is_some_and(|asked| !is_blank(asked))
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
        let url = url.as_ref().map(whole);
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
        let url = Some(url);
        let there = || self.trips.iter().filter(|trip| trip.last == url);
        let last = there().next_back();
        let is_top = last.is_some_and(|trip| !trip.is_frames);
        let addresses = match last {
            _ if there().any(|trip| trip.posted) => [None, None],
            None if self.lost_form => [None, None],
            Some(trip) if trip.first != url => [trip.first.clone(), url],
            _ => [url, None],
        };
        let mut addresses: Vec<Url> = addresses.into_iter().flatten().collect();
        addresses.retain(|url| matches!(url.scheme(), "http" | "https"));
        Way { addresses, is_top }
    }

    pub fn file_refused(&mut self, url: &Url) {
        self.refused_file = Some(whole(url));
    }

    /// False for one that another has replaced.
    pub fn navigation_ended(&mut self, navigation: u64) -> bool {
        let is_last = self.navigation == Some(navigation);
        if is_last {
            self.navigation = None;
            self.on_its_way = None;
        }
        is_last
    }

    /// Its browser died. Gives what has to be asked for once more, and looks as if it still loads.
    pub fn browser_died(&mut self) -> Option<Asked> {
        self.lose_view();
        let asked = self.on_its_way.take()?;
        self.will_load(&asked.url);
        self.scroll_to = asked.scroll;
        self.gone = false;
        Some(asked)
    }

    /// Its window is no use any more; what the interface sees stays.
    pub fn lose_view(&mut self) {
        self.lose_view_of(self.address());
    }

    /// The same when its window has already gone elsewhere.
    pub fn lose_view_of(&mut self, address: String) {
        self.asked = Some(address);
        // No other page reaches the window it gets next.
        self.is_open_to_others = false;
        self.fetching_icon = false;
        self.view = None;
        self.finder = None;
        self.frames.clear();
        self.navigation = None;
        self.visible = false;
        self.is_seen = false;
        self.work.lose_view();
        self.tools.lose_view();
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
            self.work.is_on,
            self.downloading,
            self.watched.playing || self.is_playing_sound(),
            self.watched.typed,
            opener_is_open,
        )
    }

    /// Typed text would be lost with the document, and Claude reloads what it works on itself.
    pub fn takes_reload(&self) -> bool {
        !self.watched.typed && !self.work.is_on && !self.hung && !self.is_loading()
    }

    /// Shows the files that changed, unless `watched`, looked for just now, has typed text.
    pub fn reload_changed(&mut self, watched: Option<Watched>) {
        let Some(watched) = watched else { return };
        self.looked(Some(watched));
        if !watched.typed
            && self.takes_reload()
            && let Some(core) = self.core()
            && self.files.take_changes()
        {
            // SAFETY: a live page, called on the main thread.
            let _ = unsafe { core.Reload() };
        }
    }

    pub fn is_loading(&self) -> bool {
        self.navigation.is_some()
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
            loading: self.is_loading(),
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

    /// True when the owner could not see it until now.
    pub fn show(&mut self, area: &Rounded, holes: &[Rounded], scale: f64, is_joined: bool) -> bool {
        let mut cut = Cut::new(area, holes, scale);
        cut.is_round = self.tools.screen.is_some();
        cut.is_joined = is_joined && !cut.is_round;
        self.lay(area, cut, scale);
        self.draw_screen(area);
        let is_new = self.visible && !self.is_seen;
        if is_new && let Some(view) = &self.view {
            let raise = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            let _ = unsafe { SetWindowPos(view.hwnd(), Some(HWND_TOP), 0, 0, 0, 0, raise) };
            self.is_seen = true;
        }
        is_new
    }

    /// The interface gives a phone's page an area of the phone's own shape.
    fn draw_screen(&mut self, area: &Rounded) {
        let wanted = self.tools.screen.map(|screen| {
            let (width, height) = (f64::from(screen.width), f64::from(screen.height));
            (
                screen,
                (area.width / width).min(area.height / height).max(0.01),
            )
        });
        if self.tools.drawn != wanted
            && let Some(core) = self.core()
        {
            tools::draw(&core, wanted);
            self.tools.drawn = wanted;
            self.set_mouse();
        }
    }

    /// The owner's mouse touches a phone's page. Not while Claude works there, whose clicks the
    /// browser would never answer, nor to pick an element, which a touch does not.
    pub fn set_mouse(&self) {
        if let Some(core) = self.core() {
            let touches = self.tools.drawn.is_some() && !self.work.is_on && !self.tools.picks;
            tools::mouse_is_touch(&core, touches);
        }
    }

    /// Out of the owner's sight, yet as live as in front: a hidden page paints nothing.
    pub fn work_unseen(&mut self, area: &Rounded, scale: f64) {
        self.lay(area, Cut::unseen(area, scale), scale);
        self.is_seen = false;
    }

    fn lay(&mut self, area: &Rounded, cut: Cut, scale: f64) {
        let Some(view) = &self.view else {
            return;
        };
        let at = area.in_pixels(scale);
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
            self.moved();
            self.visible = true;
            self.hidden_since = None;
        }
    }

    pub fn hide(&mut self) {
        if let Some(view) = &self.view {
            let _ = view.set_visible(false);
        }
        self.visible = false;
        self.is_seen = false;
        self.hidden_since = Some(Instant::now());
    }

    pub fn is_suspended(&self) -> bool {
        self.core()
            .and_then(|core| core.cast::<ICoreWebView2_3>().ok())
            .is_some_and(|core| flag(|to| unsafe { core.IsSuspended(to) }))
    }

    fn may_sleep(&self) -> bool {
        let long_hidden = self
            .hidden_since
            .is_some_and(|since| since.elapsed() >= SUSPEND_AFTER);
        long_hidden && !self.watched.playing && !self.downloading
    }

    pub fn suspend_if_forgotten(&self) {
        if !self.may_sleep() || self.is_playing_sound() || self.is_suspended() {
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
pub fn told(address: String) -> String {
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
    claude: bool,
    downloading: bool,
    playing: bool,
    typed: bool,
    opener_is_open: bool,
) -> Option<Holds> {
    let reasons = [
        (claude, Holds::Claude),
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
            first_reason(true, true, true, true, true),
            Some(Holds::Claude)
        );
        for (reasons, first) in [
            ([true, true, true, true], Some(Holds::Downloading)),
            ([false, true, true, true], Some(Holds::Playing)),
            ([false, false, true, true], Some(Holds::Typed)),
            ([false, false, false, true], Some(Holds::Popup)),
            ([false; 4], None),
        ] {
            let [downloading, playing, typed, opener] = reasons;
            assert_eq!(
                first_reason(false, downloading, playing, typed, opener),
                first
            );
        }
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
    fn a_form_counts_also_at_an_address_only_the_browser_can_read() {
        let mut page = Page::default();
        page.went(1, "http://xn--a.example/form", true, false);
        page.went(1, "https://a.com/made.zip", false, false);
        assert_eq!(page.way_to("https://a.com/made.zip").addresses, []);
        page.went(2, "http://xn--a.example/get", false, false);
        page.went(2, "https://a.com/plain.zip", false, false);
        let plain = Url::parse("https://a.com/plain.zip").unwrap();
        assert_eq!(page.way_to(plain.as_str()).addresses, [plain]);
        assert_eq!(page.way_to("http://xn--a.example/get"), Way::default());
        page.went(3, "http://xn--a.example/frame", false, true);
        assert!(page.has_guests);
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
    fn a_page_on_its_way_is_asked_for_once_more_when_its_browser_dies() {
        let asked = Asked {
            id: "p".into(),
            url: Url::parse("https://a.example/#b").unwrap(),
            typed: true,
            scroll: Some(40.0),
        };
        let on_its_way = || {
            let mut page = Page::new(None, Servers::default(), None);
            page.on_its_way = Some(asked.clone());
            page.will_load(&asked.url);
            page
        };
        let mut page = on_its_way();
        let again = page.browser_died().expect("asked once more");
        assert_eq!((again.url, again.typed), (asked.url.clone(), true));
        let state = page.state("p", false);
        assert_eq!((state.gone, state.loading), (false, true));
        assert_eq!(page.scroll(), 40.0);
        assert!(page.browser_died().is_none(), "not for ever");
        assert!(page.state("p", false).gone);

        let mut there = on_its_way();
        there.navigation_ended(ASKED);
        assert!(there.browser_died().is_none(), "it waits for a reload");
        assert!(there.gone);
    }

    #[test]
    fn a_hidden_page_sleeps_only_once_its_download_has_ended() {
        let mut page = Page {
            hidden_since: Instant::now().checked_sub(SUSPEND_AFTER),
            downloading: true,
            ..Page::default()
        };
        assert!(!page.may_sleep());
        page.downloading = false;
        assert!(page.may_sleep());
        page.hidden_since = Some(Instant::now());
        assert!(!page.may_sleep());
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
