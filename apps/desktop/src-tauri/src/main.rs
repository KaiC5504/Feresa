#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod browser;
mod core_link;
mod dropped;
mod icons;
mod links;
mod picker;
mod takeover;
mod toast;
mod tray;
mod update;
mod updater;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use tauri::async_runtime::{self, Mutex};
use tauri::plugin::TauriPlugin;
use tauri::utils::config::WindowConfig;
use tauri::webview::NewWindowResponse;
use tauri::{
    AppHandle, Manager, PhysicalRect, RunEvent, State, Url, WebviewWindow, WebviewWindowBuilder,
    WindowEvent, Wry,
};

use crate::core_link::Endpoint;
use crate::takeover::{Predecessor, Shown};
use crate::toast::Notification;

/// A debug build is the dev app, with its own name, identifier and data folder.
const DEV: bool = cfg!(debug_assertions);

/// Asks for the window to be shown once the page has painted a frame, so it never shows blank.
/// The mark stands in for paint timing, which the browser leaves out for a page painted hidden.
const SHOW_AFTER_FIRST_PAINT: &str = r#"
if (window === window.top) {
  addEventListener("DOMContentLoaded", () => {
    requestAnimationFrame(() => requestAnimationFrame(() => {
      performance.mark("feresa-first-paint");
      window.__TAURI_INTERNALS__.invoke("page_painted");
    }));
  }, { once: true });
}
"#;
const SHOW_ANYWAY_AFTER: Duration = Duration::from_secs(3);
/// The window being replaced stays on screen meanwhile, so a window taking over can wait longer.
const TAKE_OVER_ANYWAY_AFTER: Duration = Duration::from_secs(8);

/// The window library pads an undecorated window with an invisible resize border, about this many
/// logical pixels at any scale; room is left for it so the window buttons stay on screen.
const RESIZE_BORDER: f64 = 8.0;

/// Left of any row of screens.
const OFF_SCREEN: (f64, f64) = (-20_000.0, 100.0);

struct CoreLink {
    data_dir: PathBuf,
    core_exe: PathBuf,
    checking: Mutex<()>,
    /// Until the first check: this window was started by an update, which may have swapped the core.
    after_update: AtomicBool,
    /// The core from before the update was put back; every endpoint says so from then on.
    rolled_back: AtomicBool,
}

impl CoreLink {
    async fn endpoint(&self) -> Result<Endpoint, String> {
        // One check at a time, so two callers never start two cores.
        let _checking = self.checking.lock().await;
        let (data_dir, core_exe) = (self.data_dir.clone(), self.core_exe.clone());
        let after_update = self.after_update.swap(false, Ordering::Relaxed);
        let mut endpoint = async_runtime::spawn_blocking(move || {
            if after_update {
                core_link::ensure_core_after_update(
                    &data_dir,
                    &core_exe,
                    DEV,
                    feresa_protocol::PROTOCOL_VERSION,
                )
            } else {
                core_link::ensure_core(&data_dir, &core_exe, DEV)
            }
        })
        .await
        .map_err(|err| format!("checking on the Feresa core failed: {err}"))??;
        if endpoint.rolled_back {
            self.rolled_back.store(true, Ordering::Relaxed);
        }
        endpoint.rolled_back = self.rolled_back.load(Ordering::Relaxed);
        Ok(endpoint)
    }
}

#[tauri::command]
async fn core_endpoint(link: State<'_, Arc<CoreLink>>) -> Result<Endpoint, String> {
    link.endpoint().await
}

/// Uses the opener plugin without registering it, so the page gets no general open permission,
/// and opens the parsed link so what was checked is what opens. Async to keep the shell call off
/// the main thread.
#[tauri::command]
async fn open_external(url: String) -> Result<(), String> {
    let url = links::outside_link(&url)?;
    tauri_plugin_opener::open_url(url.as_str(), None::<&str>)
        .map_err(|err| format!("The link could not be opened: {err}"))
}

/// Until the window first appears: then the window an update replaces, if any.
struct Appearing(StdMutex<Option<Option<Predecessor>>>);

#[tauri::command]
fn page_painted(window: WebviewWindow) {
    if !taking_over(&window) {
        appear(&window);
    }
}

/// The page shows what it is for, not a loading state: what a window taking over waits for, so
/// it replaces the old window's content with the same content.
#[tauri::command]
fn page_ready(window: WebviewWindow) {
    appear(&window);
}

fn taking_over(window: &WebviewWindow) -> bool {
    window
        .try_state::<Appearing>()
        .is_some_and(|appearing| matches!(*appearing.0.lock().unwrap(), Some(Some(_))))
}

/// Shows the window once its page has painted, or takes over from the window it replaces. Only
/// the first call counts, so a window closed to the tray meanwhile is not shown again.
fn appear(window: &WebviewWindow) {
    let Some(from) = window
        .try_state::<Appearing>()
        .and_then(|appearing| appearing.0.lock().unwrap().take())
    else {
        return;
    };
    match from {
        Some(from) => take_over(window, from),
        None => show(window),
    }
}

fn take_over(window: &WebviewWindow, from: Predecessor) {
    if !no_focus()
        && let Ok(hwnd) = window.hwnd()
        && takeover::show_in_place(hwnd.0 as isize, from.hwnd) == Shown::Front
    {
        // Shown in front already; this tells the window library, and the old window covers the
        // frame it takes.
        let _ = window.show();
        let _ = window.set_focus();
    }
    // Also for one that came up behind: nothing else says that it shows now.
    browser::window_changed();
    takeover::signal_ready(from.pid);
    let app = window.app_handle().clone();
    thread::spawn(move || {
        if !update::wait_for_exit(from.pid, Duration::from_secs(60)) {
            eprintln!("the window being replaced is still running");
        }
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            // Both waited for the old window, which held the single-instance lock and the tray.
            if let Err(err) = handle.plugin(single_instance()) {
                eprintln!("cannot take the single-instance lock: {err}");
            }
            if let Err(err) = tray::build(&handle, app_name()) {
                eprintln!("cannot make the tray icon: {err}");
            }
            if let Some(updates) = handle.try_state::<updater::Updates>() {
                tray::set_update_ready(&handle, updates.offered());
            }
        });
        browser::predecessor_gone(&app);
        // Last, as the cleanup may wait for a file another program holds.
        if let Some(updates) = app.try_state::<updater::Updates>() {
            updates.predecessor_gone();
        }
    });
}

fn single_instance() -> TauriPlugin<Wry> {
    tauri_plugin_single_instance::init(|app, _args, _cwd| {
        if let Some(window) = app.get_webview_window("main") {
            reveal(&window);
        }
    })
}

#[tauri::command]
async fn notify(app: AppHandle, n: Notification) -> Result<(), String> {
    if off_screen() {
        return Ok(());
    }
    toast::show(&app, toast::app_id(DEV), n)
}

#[tauri::command]
fn exit_app(app: AppHandle) {
    app.exit(0);
}

/// Windows' "Hide pointer while typing" mouse setting.
#[tauri::command]
fn hides_pointer_while_typing() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETMOUSEVANISH, SystemParametersInfoW};

    let mut on = 0i32;
    let read = unsafe { SystemParametersInfoW(SPI_GETMOUSEVANISH, 0, (&raw mut on).cast(), 0) };
    read != 0 && on != 0
}

/// Brings the window back from hidden, minimised or behind others; a no-focus run only shows it.
pub(crate) fn reveal(window: &WebviewWindow) {
    let _ = window.unminimize();
    let _ = window.show();
    if !no_focus() {
        let _ = window.set_focus();
    }
    browser::window_changed();
}

fn show(window: &WebviewWindow) {
    // A no-focus window is up from the start, and `show` and `set_focus` would bring it forward.
    if no_focus() || window.is_visible().unwrap_or(false) {
        return;
    }
    let _ = window.show();
    let _ = window.set_focus();
    browser::window_changed();
}

fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

fn no_focus() -> bool {
    env_var("FERESA_NO_FOCUS").as_deref() == Some("1")
}

/// For checks that run while the owner works: the window lies beyond every screen, and no
/// notification shows or sounds.
fn off_screen() -> bool {
    no_focus() && env_var("FERESA_OFF_SCREEN").as_deref() == Some("1")
}

/// Feresa opens maximized, except for a window taking over from an update, which gets the old
/// window's place instead: made maximized, it would stay so under a restored placement.
///
/// A no-focus run is for tests on a PC in use. The window library honours "not focused" only when
/// it shows the window as it makes it, and a window shown behind its back is hidden again at its
/// next change to the window, so the window is shown as made, bottom right of the main screen.
fn window_config(
    mut config: WindowConfig,
    no_focus: bool,
    off_screen: bool,
    taking_over: bool,
    work_area: Option<(PhysicalRect<i32, u32>, f64)>,
) -> WindowConfig {
    if !no_focus {
        config.maximized = !taking_over;
        return config;
    }
    config.visible = true;
    config.focus = false;
    if off_screen {
        // Else Windows brings it to the front when the owner closes the window in front.
        config.focusable = false;
        config.center = false;
        (config.x, config.y) = (Some(OFF_SCREEN.0), Some(OFF_SCREEN.1));
    } else if let Some((area, scale)) = work_area {
        let left = f64::from(area.position.x) / scale;
        let top = f64::from(area.position.y) / scale;
        let right = left + f64::from(area.size.width) / scale;
        let bottom = top + f64::from(area.size.height) / scale;
        config.center = false;
        config.x = Some((right - config.width - RESIZE_BORDER).max(left));
        config.y = Some((bottom - config.height).max(top));
    }
    config
}

/// Where the window's page is served from, by Tauri's own rule: the dev server in a dev build,
/// its `tauri.localhost` scheme otherwise. Tauri keeps its version of this to itself.
fn own_page(dev: bool, dev_url: Option<&Url>, https: bool) -> Url {
    match dev_url {
        Some(url) if dev => url.clone(),
        _ if https => Url::parse("https://tauri.localhost/").unwrap(),
        _ => Url::parse("http://tauri.localhost/").unwrap(),
    }
}

/// WebView2 can follow a link from model output without the chat's click handler (a link dropped
/// on the page, say), so the window never leaves its own page. Links go out through
/// `open_external` only, never from here.
fn stays_on_own_page(url: &Url, own: &Url) -> bool {
    url.origin() == own.origin()
}

fn app_name() -> &'static str {
    if DEV { "Feresa Dev" } else { "Feresa" }
}

fn data_dir() -> PathBuf {
    if let Some(dir) = env_var("FERESA_DATA_DIR") {
        return dir.into();
    }
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    local.join(app_name())
}

/// Beside the data folder, never inside it, as the core has it for the database's backups.
fn backup_dir(data_dir: &Path) -> PathBuf {
    if let Some(dir) = env_var("FERESA_BACKUP_DIR") {
        return dir.into();
    }
    let mut name = data_dir.file_name().unwrap_or_default().to_os_string();
    name.push(" Backups");
    data_dir.with_file_name(name)
}

/// A run with a data folder of its own keeps out of the owner's downloads too.
fn downloads_dir() -> PathBuf {
    use windows_sys::Win32::UI::Shell::FOLDERID_Downloads;

    let usual = || picker::known_folder(&FOLDERID_Downloads);
    let own = env_var("FERESA_DATA_DIR").is_some();
    let usual = if own { None } else { usual() };
    usual.unwrap_or_else(|| data_dir().join("downloads"))
}

fn core_exe() -> PathBuf {
    let beside_app = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("feresa-core.exe")));
    beside_app.unwrap_or_else(|| PathBuf::from("feresa-core.exe"))
}

fn main() {
    let taking_over = takeover::predecessor(std::env::args());
    let replacing = update::replaces(std::env::args());
    if taking_over.is_none()
        && let Some(pid) = replacing
        && !update::wait_for_exit(pid, Duration::from_secs(60))
    {
        eprintln!("the window being replaced is still running; this one hands itself over to it");
    }
    // Without its own folder this window cannot tell what to swap, so it offers no updates.
    let install_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from));

    let link = Arc::new(CoreLink {
        data_dir: data_dir(),
        core_exe: core_exe(),
        checking: Mutex::new(()),
        after_update: AtomicBool::new(taking_over.is_some() || replacing.is_some()),
        rolled_back: AtomicBool::new(false),
    });

    toast::register_app_id(toast::app_id(DEV), app_name());
    let mut context = tauri::generate_context!();
    if DEV {
        let config = context.config_mut();
        config.identifier = toast::app_id(DEV).into();
        config.product_name = Some(app_name().into());
    }

    let mut builder = tauri::Builder::default();
    if let Some(install_dir) = install_dir.clone() {
        builder = builder.manage(updater::Updates::new(
            link.data_dir.clone(),
            install_dir,
            taking_over.is_some(),
        ));
    }
    // A window taking over runs beside the one it replaces until it is on screen, so it takes the
    // single-instance lock only once that one has gone.
    if taking_over.is_none() {
        builder = builder.plugin(single_instance());
    }
    builder
        .manage(Appearing(StdMutex::new(Some(taking_over))))
        .manage(link.clone())
        .manage(dropped::Dropped::default())
        .manage(picker::Picker::default())
        .invoke_handler(tauri::generate_handler![
            core_endpoint,
            open_external,
            page_painted,
            page_ready,
            notify,
            exit_app,
            hides_pointer_while_typing,
            dropped::read_dropped_image,
            dropped::describe_dropped,
            picker::picker_open,
            picker::picker_list,
            picker::picker_finish,
            picker::picker_close,
            updater::update_status,
            updater::update_swap,
            updater::update_undo,
            updater::update_relaunch,
            updater::update_settled,
            browser::browser_open,
            browser::browser_go,
            browser::browser_place,
            browser::browser_focus,
            browser::browser_holes,
            browser::browser_still,
            browser::browser_act,
            browser::browser_find,
            browser::browser_end_find,
            browser::browser_close,
            browser::browser_local_pages,
            browser::browser_clear_cookies,
            browser::browser_settle,
            browser::browser_answer,
            browser::browser_permissions,
            browser::browser_set_permission,
            browser::browser_downloads,
            browser::browser_download_act,
            browser::browser_forget_downloads,
            browser::claude::browser_address,
            browser::claude::browser_use,
            browser::claude::browser_rest,
            browser::claude::browser_picture,
            browser::tools::browser_tools,
            browser::tools::browser_tool,
            browser::tools::browser_screen
        ])
        // The shell lives on in the tray so it can show notifications; Quit is in the tray menu.
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                let _ = window.hide();
                browser::window_changed();
            }
            WindowEvent::Resized(_) => browser::window_changed(),
            WindowEvent::Moved(_) => browser::window_moved(),
            WindowEvent::ScaleFactorChanged { .. } => {
                icons::ask_redraw();
                browser::window_changed();
            }
            WindowEvent::Focused(true) => {
                if takeover::tell_on_focus() {
                    let _ = window.show();
                }
                browser::window_changed();
                browser::window_in_front();
            }
            WindowEvent::DragDrop(event) => dropped::on_drag_drop(window, event),
            _ => {}
        })
        .setup(move |app| {
            if taking_over.is_none() {
                tray::build(app.handle(), app_name())?;
            }
            if install_dir.is_some() {
                updater::watch(app.handle().clone());
            }
            // Starts the core while the window and page load; the page's first ask waits for it.
            let warm = link.clone();
            async_runtime::spawn(async move {
                if let Err(err) = warm.endpoint().await {
                    eprintln!("{err}");
                }
            });
            let configured = app
                .config()
                .app
                .windows
                .first()
                .ok_or("tauri.conf.json has no window")?
                .clone();
            let work_area = app
                .primary_monitor()
                .ok()
                .flatten()
                .map(|monitor| (*monitor.work_area(), monitor.scale_factor()));
            let config = window_config(
                configured,
                no_focus(),
                off_screen(),
                taking_over.is_some(),
                work_area,
            );
            let own = own_page(
                tauri::is_dev(),
                app.config().build.dev_url.as_ref(),
                config.use_https_scheme,
            );
            let window = WebviewWindowBuilder::from_config(app.handle(), &config)?
                .title(app_name())
                .focused(!no_focus())
                .data_directory(link.data_dir.join("webview"))
                .initialization_script(SHOW_AFTER_FIRST_PAINT)
                .on_navigation(move |url| stays_on_own_page(url, &own))
                // WebView2's "Open link in new window" menu item and a Ctrl+click both land here.
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .build()?;
            icons::set_window_icon(&window, icons::taskbar_ink());
            icons::follow_display_changes(&window);
            icons::watch(app.handle().clone());
            if let Some(from) = taking_over
                && !no_focus()
                && let Ok(hwnd) = window.hwnd()
            {
                takeover::copy_place(hwnd.0 as isize, from.hwnd);
            }
            // A page that never paints (a script error, say) must not leave the app running unseen.
            let anyway = if taking_over.is_some() {
                TAKE_OVER_ANYWAY_AFTER
            } else {
                SHOW_ANYWAY_AFTER
            };
            thread::spawn(move || {
                thread::sleep(anyway);
                let target = window.clone();
                let _ = window.run_on_main_thread(move || appear(&target));
            });
            Ok(())
        })
        .build(context)
        .expect("Feresa could not start")
        .run(|_, event| match event {
            RunEvent::ExitRequested { api, code, .. }
                if browser::waits_before_exit(code.unwrap_or(0)) =>
            {
                api.prevent_exit();
            }
            RunEvent::Exit => browser::shut(),
            _ => {}
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::{PhysicalPosition, PhysicalSize};

    fn configured() -> WindowConfig {
        let config: tauri::utils::config::Config =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        config.app.windows[0].clone()
    }

    fn area(x: i32, y: i32, width: u32, height: u32) -> PhysicalRect<i32, u32> {
        PhysicalRect {
            position: PhysicalPosition::new(x, y),
            size: PhysicalSize::new(width, height),
        }
    }

    #[test]
    fn a_normal_run_opens_maximized_and_hidden_until_painted() {
        let base = configured();
        assert!(!base.visible && base.center && !base.maximized);
        let config = window_config(
            base.clone(),
            false,
            false,
            false,
            Some((area(0, 0, 2560, 1392), 1.5)),
        );
        assert_eq!(
            config,
            WindowConfig {
                maximized: true,
                ..base
            }
        );
    }

    #[test]
    fn a_window_taking_over_is_not_made_maximized() {
        let base = configured();
        assert_eq!(window_config(base.clone(), false, false, true, None), base);
    }

    #[test]
    fn a_no_focus_run_is_never_maximized() {
        assert!(!window_config(configured(), true, false, false, None).maximized);
    }

    #[test]
    fn a_no_focus_run_is_shown_as_made_unfocused_at_the_bottom_right() {
        let config = window_config(
            configured(),
            true,
            false,
            false,
            Some((area(0, 0, 2560, 1392), 1.5)),
        );
        assert!(config.visible && !config.focus && !config.center);
        assert!((config.x.unwrap() - (2560.0 / 1.5 - 1440.0 - RESIZE_BORDER)).abs() < 1e-9);
        assert!((config.y.unwrap() - (1392.0 / 1.5 - 900.0)).abs() < 1e-9);
    }

    #[test]
    fn an_off_screen_run_lies_beyond_every_screen_also_after_an_update() {
        let work_area = Some((area(-2560, 0, 2560, 1392), 1.5));
        for taking_over in [false, true] {
            let config = window_config(configured(), true, true, taking_over, work_area);
            assert!(config.visible && !config.focus && !config.center && !config.maximized);
            assert!(!config.focusable);
            assert_eq!((config.x, config.y), (Some(-20_000.0), Some(100.0)));
        }
    }

    #[test]
    fn a_window_bigger_than_the_work_area_starts_at_its_top_left() {
        let config = window_config(
            configured(),
            true,
            false,
            false,
            Some((area(0, 48, 1920, 1032), 1.75)),
        );
        assert_eq!(config.x, Some(0.0));
        assert!((config.y.unwrap() - 48.0 / 1.75).abs() < 1e-9);
    }

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn the_built_app_stays_on_its_own_page() {
        let dev_url = url("http://localhost:1420");
        let own = own_page(false, Some(&dev_url), false);
        for allowed in [
            "http://tauri.localhost/",
            "http://tauri.localhost/index.html?a=1#b",
        ] {
            assert!(stays_on_own_page(&url(allowed), &own), "{allowed}");
        }
        for refused in [
            "http://localhost:1420/",
            "https://tauri.localhost/",
            "http://tauri.localhost.example.com/",
            "http://ipc.localhost/",
        ] {
            assert!(!stays_on_own_page(&url(refused), &own), "{refused}");
        }
        assert_eq!(own_page(false, None, true), url("https://tauri.localhost/"));
    }

    #[test]
    fn a_dev_build_stays_on_the_dev_server() {
        let dev_url = url("http://localhost:1420");
        let own = own_page(true, Some(&dev_url), false);
        assert!(stays_on_own_page(
            &url("http://localhost:1420/src/main.tsx"),
            &own
        ));
        for refused in ["http://localhost:1421/", "http://tauri.localhost/"] {
            assert!(!stays_on_own_page(&url(refused), &own), "{refused}");
        }
    }

    #[test]
    fn every_other_page_is_refused() {
        let own = own_page(false, None, false);
        for refused in [
            "https://example.com/",
            "http://example.com/",
            "file:///C:/Users/x/page.html",
            "data:text/html,<p>hi</p>",
            "about:blank",
            "javascript:alert(1)",
        ] {
            assert!(!stays_on_own_page(&url(refused), &own), "{refused}");
        }
    }

    #[test]
    fn the_dev_build_uses_its_own_app_id() {
        assert_eq!(toast::app_id(DEV), "dev.feresa.desktop");
        assert_eq!(toast::app_id(false), "app.feresa.desktop");
        assert_eq!(app_name(), "Feresa Dev");
        let config: tauri::utils::config::Config =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(config.identifier, toast::app_id(false));
    }

    #[test]
    fn without_a_main_screen_a_no_focus_window_is_still_unfocused_and_centred() {
        let config = window_config(configured(), true, false, false, None);
        assert!(config.visible && !config.focus && config.center);
        assert_eq!((config.x, config.y), (None, None));
    }
}
