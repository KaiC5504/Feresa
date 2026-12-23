//! The page's commands for the file picker and for files dropped on the window.

use std::path::PathBuf;
use std::time::Instant;

use feresa_shell::dropped::{Dropped, DroppedFile, DroppedImage};
use feresa_shell::picker::{Listing, Opened, PickKind, Picker};
use tauri::async_runtime::spawn_blocking;
use tauri::{AppHandle, DragDropEvent, Manager, State, Window};

/// Tauri hands the page the same event after this, so a read the page asks for finds the paths.
pub fn on_drag_drop(window: &Window, event: &DragDropEvent) {
    if let DragDropEvent::Drop { paths, .. } = event {
        window.state::<Dropped>().remember(paths, Instant::now());
    }
}

/// Off the main thread, which a slow drive must not hold up.
async fn aside<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&AppHandle) -> T + Send + 'static,
) -> Result<T, String> {
    spawn_blocking(move || work(&app))
        .await
        .map_err(|err| format!("The files could not be read: {err}"))
}

#[tauri::command]
pub async fn read_dropped_image(
    app: AppHandle,
    path: PathBuf,
    max_bytes: u64,
) -> Result<DroppedImage, String> {
    aside(app, move |app| {
        app.state::<Dropped>().read_image(&path, max_bytes)
    })
    .await?
}

#[tauri::command]
pub async fn describe_dropped(app: AppHandle, path: PathBuf) -> Result<DroppedFile, String> {
    aside(app, move |app| app.state::<Dropped>().describe(&path)).await?
}

#[tauri::command]
pub async fn picker_open(app: AppHandle, kind: PickKind) -> Result<Opened, String> {
    aside(app, move |app| app.state::<Picker>().opened(kind)).await
}

#[tauri::command]
pub async fn picker_list(app: AppHandle, id: u64, path: String) -> Result<Listing, String> {
    aside(app, move |app| app.state::<Picker>().list(id, &path)).await?
}

#[tauri::command]
pub fn picker_finish(
    picker: State<'_, Picker>,
    dropped: State<'_, Dropped>,
    id: u64,
    paths: Vec<PathBuf>,
) -> Result<(), String> {
    picker.picked(id, &paths, &dropped)
}

#[tauri::command]
pub fn picker_close(picker: State<'_, Picker>, id: u64) {
    picker.close(id);
}
