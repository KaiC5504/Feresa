//! Makes a page's native window and passes on what happens in it.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tauri::{AppHandle, Manager, Url};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_MENU, VK_NUMPAD0, VK_SHIFT,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    WA_CLICKACTIVE, WA_INACTIVE, WM_ACTIVATE, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_NCDESTROY,
    WM_PARENTNOTIFY, WM_POINTERDOWN, WM_RBUTTONDOWN, WM_XBUTTONDOWN,
};
use windows::core::{BOOL, HSTRING, Interface, PWSTR, Result};
use wry::{
    NewWindowResponse, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows,
    WebViewExtWindows,
};

use super::files::{self, Servers};
use super::pages::{asking, downloading, here, window_changed, without_turns};
use super::process::{Process, within_limit};
use super::{PageAction, PageKey, cdp, container, keys, tell_notice, tell_pressed, watch};

/// Left to itself wry turns SmartScreen off. The first two hide Edge's own floating menus. Without
/// the last a file can have its full length before it is whole.
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,ParallelDownloading";
/// A click opens its page within this time.
const CLICK_OPENS_WITHIN: Duration = Duration::from_secs(1);
/// Apart from the subclasses wry and Tauri put on the same window.
const FRONT_ID: usize = 0x4645;
const NOTICE_AGAIN_AFTER: Duration = Duration::from_secs(5);

/// Which page a window's events are about. They are set up once, and a window that goes on without
/// its page gets another name, for the page can be made again under its own.
#[derive(Clone, Default)]
pub struct Name(Rc<RefCell<String>>);

impl Name {
    pub fn new(id: &str) -> Self {
        Self(Rc::new(RefCell::new(id.into())))
    }

    pub fn now(&self) -> String {
        self.0.borrow().clone()
    }

    pub fn change(&self, id: &str) {
        *self.0.borrow_mut() = id.into();
    }
}

/// The page that starts the browser and answers for its cookies. Nobody sees it, and it stays while
/// the others come and go.
pub fn keeper(
    app: &AppHandle,
    folder: PathBuf,
    browser_ended: impl Fn() + 'static,
) -> std::result::Result<WebView, String> {
    let mut context = WebContext::new(Some(folder));
    let builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_additional_browser_args(BROWSER_ARGS);
    let view = build(app, builder, None)?;
    let failed = ProcessFailedEventHandler::create(Box::new(move |_, args| {
        if failure(args) == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
            browser_ended();
        }
        Ok(())
    }));
    // SAFETY: a live page, called on the main thread.
    unsafe { view.webview().add_ProcessFailed(&failed, &mut 0) }.map_err(readable)?;
    Ok(view)
}

pub fn page(
    app: &AppHandle,
    env: &ICoreWebView2Environment,
    name: &Name,
    servers: Servers,
    browser: Option<&Process>,
) -> std::result::Result<WebView, String> {
    let asked = Rc::new(RefCell::new(VecDeque::new()));
    let builder = WebViewBuilder::new()
        .with_environment(env.clone())
        .with_new_window_req_handler(new_windows(app, name, asked.clone()));
    let view = build(app, builder, browser)?;
    let press = Rc::new(Cell::new(None));
    watch_presses(app, view.hwnd(), name, press.clone());
    attach(app, &view, name, servers, asked, press).map_err(readable)?;
    Ok(view)
}

fn build(
    app: &AppHandle,
    builder: WebViewBuilder,
    browser: Option<&Process>,
) -> std::result::Result<WebView, String> {
    let window = app
        .get_webview_window("main")
        .ok_or("Feresa's window is gone.")?;
    let builder = builder
        .with_visible(false)
        .with_focused(false)
        .with_devtools(true)
        .with_hotkeys_zoom(true)
        .with_general_autofill_enabled(false);
    let parent = window.hwnd().map_err(|err| err.to_string())?;
    container::cleared(parent, || {
        within_limit(browser, || builder.build_as_child(&window))
    })
}

fn readable(err: windows::core::Error) -> String {
    err.to_string()
}

pub fn text(read: impl FnOnce(*mut PWSTR) -> Result<()>) -> String {
    let mut text = PWSTR::null();
    match read(&mut text) {
        Ok(()) => take_pwstr(text),
        Err(_) => String::new(),
    }
}

pub fn flag(read: impl FnOnce(*mut BOOL) -> Result<()>) -> bool {
    let mut flag = BOOL::default();
    read(&mut flag).is_ok() && flag.as_bool()
}

fn failure(args: Option<ICoreWebView2ProcessFailedEventArgs>) -> COREWEBVIEW2_PROCESS_FAILED_KIND {
    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND_UNKNOWN_PROCESS_EXITED;
    if let Some(args) = args {
        let _ = unsafe { args.ProcessFailedKind(&mut kind) };
    }
    kind
}

/// `tells!(view, name, refresh; add_X with XEventHandler, …)`: events that change what the interface
/// was told, and how it hears of it.
macro_rules! tells {
    ($view:expr, $name:expr, $how:ident; $($add:ident with $handler:ident),+ $(,)?) => {$({
        let name = $name.clone();
        $view.$add(&$handler::create(Box::new(move |_, _| {
            let id = name.now();
            here(move |pages| pages.$how(&id));
            Ok(())
        })), &mut 0)?;
    })+};
}

fn attach(
    app: &AppHandle,
    view: &WebView,
    name: &Name,
    servers: Servers,
    asked: Rc<RefCell<VecDeque<NewWindow>>>,
    press: Rc<Cell<Option<Press>>>,
) -> Result<()> {
    let (page, controller) = (view.webview(), view.controller());
    // SAFETY: a live page, called on the main thread, as are its events.
    unsafe {
        let settings = page.Settings()?;
        settings.SetIsWebMessageEnabled(false)?;
        settings.SetAreHostObjectsAllowed(false)?;
        settings
            .cast::<ICoreWebView2Settings4>()?
            .SetIsPasswordAutosaveEnabled(false)?;
        settings
            .cast::<ICoreWebView2Settings8>()?
            .SetIsReputationCheckingRequired(true)?;
        // A page could make itself a title bar that drags Feresa's window.
        settings
            .cast::<ICoreWebView2Settings9>()?
            .SetIsNonClientRegionSupportEnabled(false)?;
        files::guard(app, &page, &view.environment(), name, servers)?;
        files::forbid_saving(&page)?;
        asking::listen(&page, name)?;
        downloading::listen(&page, name)?;

        tells!(page, name, changed;
            add_SourceChanged with SourceChangedEventHandler,
            add_HistoryChanged with HistoryChangedEventHandler,
            add_DocumentTitleChanged with DocumentTitleChangedEventHandler,
        );
        tells!(page, name, refresh;
            add_ContainsFullScreenElementChanged with ContainsFullScreenElementChangedEventHandler,
        );
        let page_8 = page.cast::<ICoreWebView2_8>()?;
        tells!(page_8, name, refresh;
            add_IsDocumentPlayingAudioChanged with IsDocumentPlayingAudioChangedEventHandler,
        );

        for is_frame in [false, true] {
            let own = name.clone();
            let starting = NavigationStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut navigation = 0;
                args.NavigationId(&mut navigation)?;
                let address = text(|to| args.Uri(to));
                let headers = args.RequestHeaders()?;
                // Only a form that is sent has one.
                let posted = flag(|to| headers.Contains(&HSTRING::from("Content-Type"), to));
                let id = own.now();
                here(move |pages| {
                    pages.went(&id, navigation, &address, posted, is_frame);
                    if !is_frame {
                        pages.navigation_started(&id, navigation);
                    }
                });
                Ok(())
            }));
            if is_frame {
                page.add_FrameNavigationStarting(&starting, &mut 0)?;
            } else {
                page.add_NavigationStarting(&starting, &mut 0)?;
            }
        }
        let own = name.clone();
        let completed = NavigationCompletedEventHandler::create(Box::new(move |_, args| {
            let mut navigation = 0;
            if let Some(args) = args {
                args.NavigationId(&mut navigation)?;
            }
            let id = own.now();
            here(move |pages| pages.navigation_ended(&id, navigation));
            Ok(())
        }));
        page.add_NavigationCompleted(&completed, &mut 0)?;
        let own = name.clone();
        let content = ContentLoadingEventHandler::create(Box::new(move |_, args| {
            let is_error_page = args.is_some_and(|args| flag(|to| args.IsErrorPage(to)));
            let id = own.now();
            here(move |pages| pages.content_loading(&id, is_error_page));
            Ok(())
        }));
        page.add_ContentLoading(&content, &mut 0)?;
        let own = name.clone();
        let zoomed = ZoomFactorChangedEventHandler::create(Box::new(move |_, _| {
            let id = own.now();
            here(move |pages| pages.zoomed_by_owner(&id));
            Ok(())
        }));
        controller.add_ZoomFactorChanged(&zoomed, &mut 0)?;

        let own = name.clone();
        let icons = page.cast::<ICoreWebView2_15>()?;
        let icon = FaviconChangedEventHandler::create(Box::new(move |_, _| {
            let id = own.now();
            here(move |pages| pages.fetch_icon(&id));
            Ok(())
        }));
        icons.add_FaviconChanged(&icon, &mut 0)?;

        let own = name.clone();
        let failed = ProcessFailedEventHandler::create(Box::new(move |_, args| {
            let id = own.now();
            // The keeper tells when the whole browser is gone.
            match failure(args) {
                COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => {
                    here(move |pages| pages.page_failed(&id, false));
                }
                COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => {
                    here(move |pages| pages.page_failed(&id, true));
                }
                _ => {}
            }
            Ok(())
        }));
        page.add_ProcessFailed(&failed, &mut 0)?;

        let own = name.clone();
        let closed = WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
            let id = own.now();
            here(move |pages| pages.closed_itself(&id));
            Ok(())
        }));
        page.add_WindowCloseRequested(&closed, &mut 0)?;

        for got in [true, false] {
            let own = name.clone();
            let focus = FocusChangedEventHandler::create(Box::new(move |_, _| {
                let id = own.now();
                here(move |pages| pages.keyboard_moved(&id, got));
                Ok(())
            }));
            if got {
                controller.add_GotFocus(&focus, &mut 0)?;
            } else {
                controller.add_LostFocus(&focus, &mut 0)?;
            }
        }
        controller.add_AcceleratorKeyPressed(&pressed_keys(name), &mut 0)?;

        let window = NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
            let by_owner = args
                .as_ref()
                .is_some_and(|args| flag(|to| args.IsUserInitiated(to)));
            let middle = press.get().is_some_and(|press| {
                press.button == WM_MBUTTONDOWN && press.at.elapsed() < CLICK_OPENS_WITHIN
            });
            asked.borrow_mut().push_back(NewWindow {
                by_owner,
                from: args.and_then(|args| source_of(&args)).unwrap_or_default(),
                behind: middle || (is_down(VK_CONTROL) && !is_down(VK_SHIFT)),
            });
            Ok(())
        }));
        page.add_NewWindowRequested(&window, &mut 0)?;
    }
    watch_frames(&page, name)
}

fn is_down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: reads this thread's own key state, which the page's window shares.
    unsafe { GetKeyState(i32::from(key.0)) < 0 }
}

fn pressed_keys(name: &Name) -> ICoreWebView2AcceleratorKeyPressedEventHandler {
    let own = name.clone();
    AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let (mut kind, mut key) = (COREWEBVIEW2_KEY_EVENT_KIND::default(), 0);
        let mut status = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
        // SAFETY: the arguments of a running event.
        unsafe {
            args.KeyEventKind(&mut kind)?;
            args.VirtualKey(&mut key)?;
            args.PhysicalKeyStatus(&mut status)?;
        }
        if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN {
            return Ok(());
        }
        let (ctrl, shift, alt) = (is_down(VK_CONTROL), is_down(VK_SHIFT), is_down(VK_MENU));
        let first = !status.WasKeyDown.as_bool();
        let page = own.now();
        if let Some(code) = keys::feresas(status.ScanCode, ctrl, shift, alt) {
            unsafe { args.SetHandled(true)? };
            if first {
                let key = PageKey {
                    page,
                    code,
                    ctrl,
                    shift,
                    alt,
                };
                here(move |pages| pages.key_pressed(key));
            }
        } else if ctrl && !alt && (key == u32::from(b'0') || key == u32::from(VK_NUMPAD0.0)) {
            // WebView2 would go back to the site's remembered zoom, not to 100 %.
            unsafe { args.SetHandled(true)? };
            if first {
                here(move |pages| pages.act(&page, PageAction::ZoomReset));
            }
        }
        Ok(())
    }))
}

/// A page asked for a new window. wry tells its address but not these.
struct NewWindow {
    by_owner: bool,
    /// The address of the frame that asked.
    from: String,
    behind: bool,
}

fn source_of(args: &ICoreWebView2NewWindowRequestedEventArgs) -> Option<String> {
    let args: ICoreWebView2NewWindowRequestedEventArgs3 = args.cast().ok()?;
    // SAFETY: the arguments of a running event.
    let frame = unsafe { args.OriginalSourceFrameInfo() }.ok()?;
    Some(text(|to| unsafe { frame.Source(to) }))
}

/// The answer to each new window: a page of its own that keeps its link to this one.
fn new_windows(
    app: &AppHandle,
    opener: &Name,
    asked: Rc<RefCell<VecDeque<NewWindow>>>,
) -> impl Fn(String, wry::NewWindowFeatures) -> NewWindowResponse + 'static {
    let (app, opener) = (app.clone(), opener.clone());
    let told = Cell::new(None::<Instant>);
    move |url, features| {
        let Some(ask) = asked.borrow_mut().pop_front() else {
            return NewWindowResponse::Deny;
        };
        if !ask.by_owner {
            // A script can ask a hundred times a second.
            if told
                .get()
                .is_none_or(|at| at.elapsed() > NOTICE_AGAIN_AFTER)
            {
                told.set(Some(Instant::now()));
                let from = text(|to| unsafe { features.opener.webview.Source(to) });
                tell_notice(&app, format!("{} tried to open a page.", site_name(&from)));
            }
            return NewWindowResponse::Deny;
        }
        if !is_a_page(&url) {
            let opener = opener.now();
            here(move |pages| pages.asks_program(&opener, &url, &ask.from, true));
            return NewWindowResponse::Deny;
        }
        let name = Name::new(&uuid::Uuid::now_v7().to_string());
        let servers = Servers::default();
        let env = &features.opener.environment;
        let asking = &features.opener.webview;
        let browser = Process::of(asking);
        let made = without_turns(|| page(&app, env, &name, servers.clone(), browser.as_ref()))
            .and_then(|view| {
                // Handed a page after it saw the browser die, WebView2 takes Feresa down as well.
                let is_there = |page| Process::of(page).is_some();
                if is_there(asking) && is_there(&view.webview()) {
                    Ok(view)
                } else {
                    Err("the browser stopped".into())
                }
            });
        match made {
            Ok(view) => {
                let webview = view.webview();
                let opener = opener.now();
                here(move |pages| pages.opened_by(opener, name, url, ask.behind, view, servers));
                NewWindowResponse::Create { webview }
            }
            Err(err) => {
                eprintln!("a page's new window could not be made: {err}");
                NewWindowResponse::Deny
            }
        }
    }
}

/// Another program's address in a new window would leave an empty page behind.
fn is_a_page(url: &str) -> bool {
    match Url::parse(url) {
        Ok(url) => matches!(
            url.scheme(),
            "http" | "https" | "file" | "about" | "blob" | "data"
        ),
        Err(_) => url.is_empty(),
    }
}

fn site_name(url: &str) -> String {
    let url = Url::parse(url).ok();
    let name = url.as_ref().and_then(|url| match url.scheme() {
        "http" | "https" => url.host_str(),
        "file" => Some("A local page"),
        _ => None,
    });
    name.unwrap_or("A page").into()
}

#[derive(Clone, Copy)]
struct Press {
    button: u32,
    at: Instant,
}

struct Presses {
    app: AppHandle,
    page: Name,
    last: Rc<Cell<Option<Press>>>,
}

/// Windows tells every window above the one that was clicked, also across processes. The page's own
/// windows are the browser's.
fn watch_presses(app: &AppHandle, window: HWND, page: &Name, last: Rc<Cell<Option<Press>>>) {
    let presses = Box::new(Presses {
        app: app.clone(),
        page: page.clone(),
        last,
    });
    // SAFETY: the window is this thread's; it frees the box when it is destroyed.
    unsafe {
        let _ = SetWindowSubclass(
            window,
            Some(presses_proc),
            1,
            Box::into_raw(presses) as usize,
        );
    }
}

unsafe extern "system" fn presses_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    let presses = data as *mut Presses;
    unsafe {
        if message == WM_NCDESTROY {
            drop(Box::from_raw(presses));
        } else if message == WM_PARENTNOTIFY {
            let button = (wparam.0 & 0xffff) as u32;
            if matches!(
                button,
                WM_LBUTTONDOWN | WM_MBUTTONDOWN | WM_RBUTTONDOWN | WM_XBUTTONDOWN | WM_POINTERDOWN
            ) {
                (*presses).last.set(Some(Press {
                    button,
                    at: Instant::now(),
                }));
                let page = (*presses).page.now();
                here(move |pages| pages.pressed(&page));
                tell_pressed(&(*presses).app);
            }
        }
        DefSubclassProc(window, message, wparam, lparam)
    }
}

/// Learns when Feresa's window comes to the front and what its interface is measured in.
pub fn watch_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    if let Ok(window) = window.hwnd() {
        // SAFETY: the window is this thread's, and the procedure needs nothing of its own.
        let _ = unsafe { SetWindowSubclass(window, Some(front_proc), FRONT_ID, 0) };
    }
    let _ = window.with_webview(|view| {
        let interface = view.controller();
        if let Ok(interface) = interface.cast::<ICoreWebView2Controller3>() {
            let scaled = RasterizationScaleChangedEventHandler::create(Box::new(|_, _| {
                window_changed();
                Ok(())
            }));
            // SAFETY: a live page, called on the main thread.
            let _ = unsafe { interface.add_RasterizationScaleChanged(&scaled, &mut 0) };
        }
        here(move |pages| pages.interface_is(interface));
    });
}

unsafe extern "system" fn front_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if message == WM_ACTIVATE {
        let how = (wparam.0 & 0xffff) as u32;
        here(move |pages| pages.window_is(how != WA_INACTIVE, how == WA_CLICKACTIVE));
    }
    // SAFETY: passes on what Windows gave.
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

/// Keeps the sessions of the frames that run in processes of their own, for `watch::look`.
fn watch_frames(page: &ICoreWebView2, name: &Name) -> Result<()> {
    for (event, there) in [
        ("Target.attachedToTarget", true),
        ("Target.detachedFromTarget", false),
    ] {
        let (own, view) = (name.clone(), page.clone());
        let handler =
            DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                // SAFETY: the arguments of a running event.
                let told = text(|to| unsafe { args.ParameterObjectAsJson(to) });
                let told: Value = serde_json::from_str(&told).unwrap_or_default();
                if let Some(session) = told["sessionId"].as_str() {
                    if there {
                        attach_frames(&view, session);
                    }
                    let (id, session) = (own.now(), session.to_string());
                    here(move |pages| pages.frame_moved(&id, session, there));
                }
                Ok(())
            }));
        // SAFETY: a live page, called on the main thread.
        unsafe {
            page.GetDevToolsProtocolEventReceiver(&HSTRING::from(event))?
                .add_DevToolsProtocolEventReceived(&handler, &mut 0)?;
        }
    }
    attach_frames(page, "");
    Ok(())
}

fn attach_frames(page: &ICoreWebView2, session: &str) {
    watch::listen(page, session);
    let ask = json!({
        "autoAttach": true,
        "waitForDebuggerOnStart": false,
        "flatten": true,
        "filter": [{ "type": "iframe" }],
    });
    cdp::call_in(page, session, "Target.setAutoAttach", ask, |_| ());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notice_calls_only_a_file_a_local_page() {
        for (url, name) in [
            ("https://a.example:81/b", "a.example"),
            ("http://bank.example:pw@a.example/", "a.example"),
            ("file:///D:/a.html", "A local page"),
            ("http://bank.example:pw@xn--a.example/", "A page"),
            ("about:blank", "A page"),
            ("blob:https://a.example/1", "A page"),
            ("", "A page"),
        ] {
            assert_eq!(site_name(url), name, "{url}");
        }
    }
}
