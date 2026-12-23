use feresa_shell::icons::{self, Ink};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};

use crate::icons::main_screen_scale;

pub const QUIT_EVENT: &str = "feresa://quit";
pub const UPDATE_EVENT: &str = "feresa://update-asked";

const TRAY_ID: &str = "main";

fn icon_for(scale: f64, ink: Ink) -> tauri::Result<Image<'static>> {
    Image::from_bytes(icons::tray(scale, ink))
}

/// Puts the drawing for a scale and ink on the tray. False when it could not; a tray not made yet
/// counts as done, since it is drawn as it is made.
pub fn show_icon(app: &AppHandle, scale: f64, ink: Ink) -> bool {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return true;
    };
    match icon_for(scale, ink).and_then(|icon| tray.set_icon(Some(icon))) {
        Ok(()) => true,
        Err(err) => {
            eprintln!("cannot set the tray icon: {err}");
            false
        }
    }
}

pub fn build(app: &AppHandle, tooltip: &str) -> tauri::Result<()> {
    let menu = menu(app, false)?;
    let tray = TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon_for(main_screen_scale(app), icons::taskbar_ink())?)
        .tooltip(tooltip)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => reveal(app),
            "quit" => quit_asked(app),
            "update" => update_asked(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                reveal(tray.app_handle());
            }
        });
    tray.build(app)?;
    Ok(())
}

/// "Update Feresa" is there only while a staged build is ready.
fn menu(app: &AppHandle, update_ready: bool) -> tauri::Result<Menu<tauri::Wry>> {
    let open = MenuItem::with_id(app, "open", "Open Feresa", true, None::<&str>)?;
    let update = MenuItem::with_id(app, "update", "Update Feresa", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Feresa", true, None::<&str>)?;
    if update_ready {
        Menu::with_items(app, &[&open, &update, &quit])
    } else {
        Menu::with_items(app, &[&open, &quit])
    }
}

pub fn set_update_ready(app: &AppHandle, ready: bool) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    match menu(app, ready) {
        Ok(menu) => {
            let _ = tray.set_menu(Some(menu));
        }
        Err(err) => eprintln!("cannot change the tray menu: {err}"),
    }
}

/// The page asks first when the core must restart, then swaps the programs.
fn update_asked(app: &AppHandle) {
    reveal(app);
    if let Err(err) = app.emit(UPDATE_EVENT, ()) {
        eprintln!("cannot ask the page to update: {err}");
    }
}

fn reveal(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        crate::reveal(&window);
    }
}

/// The page decides: it asks first when agents are still working, then stops the core and exits.
fn quit_asked(app: &AppHandle) {
    reveal(app);
    if let Err(err) = app.emit(QUIT_EVENT, ()) {
        eprintln!("cannot ask the page to quit: {err}");
    }
}
