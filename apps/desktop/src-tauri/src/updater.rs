//! The page's commands for an update, over the shell's own side of it.

use std::path::PathBuf;
use std::sync::Arc;

use feresa_shell::update::Ready;
use feresa_shell::updates::Updates;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::tray;

pub const READY_EVENT: &str = "feresa://update";

pub fn watch(app: &AppHandle, data_dir: PathBuf, install_dir: PathBuf, taking_over: bool) {
    let handle = app.clone();
    let updates = Updates::watching(data_dir, install_dir, None, taking_over, move |ready| {
        tray::set_update_ready(&handle, ready.is_some());
        let _ = handle.emit(READY_EVENT, ready);
    });
    app.manage(updates);
}

#[tauri::command]
pub fn update_status(updates: State<'_, Arc<Updates>>) -> Option<Ready> {
    updates.offered()
}

/// Runs `work` off the main thread, so the window never stops answering while files are hashed,
/// renamed or waited for.
async fn off_main<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&AppHandle, &Updates) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let updates = app.state::<Arc<Updates>>();
        work(&app, &updates)
    })
    .await
    .map_err(|err| format!("The update step failed: {err}"))?
}

#[tauri::command]
pub async fn update_swap(app: AppHandle, with_core: bool, seamless: bool) -> Result<bool, String> {
    off_main(app, move |_, updates| updates.swap(with_core, seamless)).await
}

#[tauri::command]
pub async fn update_undo(app: AppHandle) -> Result<(), String> {
    off_main(app, |_, updates| updates.undo()).await
}

#[tauri::command]
pub async fn update_relaunch(app: AppHandle, take_over: bool) -> Result<(), String> {
    off_main(app, move |app, updates| {
        let window = app.get_webview_window("main");
        let hwnd = window.as_ref().and_then(|w| w.hwnd().ok());
        let replaced = hwnd.filter(|_| take_over).map(|hwnd| hwnd.0 as isize);
        updates.relaunch(replaced, || {
            if let Some(window) = &window {
                let _ = window.hide();
            }
        })?;
        app.exit(0);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn update_settled(app: AppHandle) -> Result<(), String> {
    off_main(app, |_, updates| {
        updates.settled();
        Ok(())
    })
    .await
}
