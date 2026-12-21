use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Serialize;
use tauri::{DragDropEvent, Manager, State, Window};
use tauri_plugin_dialog::DialogExt;

/// The composer's cap on the images of one message, in file bytes: what still fits a request to
/// the core once written as base64 (`MAX_IMAGES` in `chat/Composer.tsx`).
const MAX_BYTES: u64 = (32 * 1024 * 1024 - 64 * 1024 - 1024 * 1024) / 4 * 3;
/// The page reads a drop straight away; a path still unread after this is no longer offered.
const READ_WITHIN: Duration = Duration::from_secs(60);

/// Paths of recent drops onto the window from outside it, and of files picked with the attach
/// button: the only files the page may read.
#[derive(Default)]
pub struct Dropped(Mutex<Vec<(PathBuf, Instant)>>);

impl Dropped {
    fn remember(&self, paths: &[PathBuf], now: Instant) {
        let mut recent = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        recent.retain(|(_, at)| now.duration_since(*at) < READ_WITHIN);
        recent.extend(paths.iter().map(|path| (path.clone(), now)));
    }

    /// True once for each time `path` was dropped, while the drop is recent.
    fn take(&self, path: &Path, now: Instant) -> bool {
        let mut recent = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        recent.retain(|(_, at)| now.duration_since(*at) < READ_WITHIN);
        match recent.iter().position(|(dropped, _)| dropped == path) {
            Some(index) => {
                recent.swap_remove(index);
                true
            }
            None => false,
        }
    }
}

/// Tauri hands the page the same event after this, so a read the page asks for finds the paths.
pub fn on_drag_drop(window: &Window, event: &DragDropEvent) {
    if let DragDropEvent::Drop { paths, .. } = event {
        window.state::<Dropped>().remember(paths, Instant::now());
    }
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DroppedImage {
    Image {
        media_type: &'static str,
        data_base64: String,
    },
    TooLarge,
    Unsupported,
}

/// A file or folder just dropped or picked, as the composer's chip shows it.
#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DroppedFile {
    Folder,
    File {
        #[serde(skip_serializing_if = "Option::is_none")]
        preview: Option<Preview>,
    },
}

/// An image the webview draws but Claude does not take (SVG, BMP), for the chip's thumbnail.
#[derive(Debug, PartialEq, Serialize)]
pub struct Preview {
    media_type: &'static str,
    data_base64: String,
}

/// Reads an image just dropped on the window, if it is at most `max_bytes` long.
#[tauri::command]
pub async fn read_dropped_image(
    dropped: State<'_, Dropped>,
    path: PathBuf,
    max_bytes: u64,
) -> Result<DroppedImage, String> {
    if !dropped.take(&path, Instant::now()) {
        return Err(NOT_DROPPED.to_string());
    }
    tauri::async_runtime::spawn_blocking(move || read_image(&path, max_bytes.min(MAX_BYTES)))
        .await
        .map_err(|err| format!("Reading the dropped image failed: {err}"))?
}

/// Says whether a path just dropped on the window is a folder, with a thumbnail where one is cheap.
#[tauri::command]
pub async fn describe_dropped(
    dropped: State<'_, Dropped>,
    path: PathBuf,
) -> Result<DroppedFile, String> {
    if !dropped.take(&path, Instant::now()) {
        return Err(NOT_DROPPED.to_string());
    }
    tauri::async_runtime::spawn_blocking(move || describe(&path))
        .await
        .map_err(|err| format!("Reading the dropped file failed: {err}"))?
}

/// The attach button's picker, Windows' own. What is picked counts as dropped, so the page reads
/// it as it reads a drop.
#[tauri::command]
pub async fn pick_files(
    window: Window,
    dropped: State<'_, Dropped>,
) -> Result<Vec<PathBuf>, String> {
    let picked = window
        .dialog()
        .file()
        .set_parent(&window)
        .blocking_pick_files()
        .unwrap_or_default();
    let paths: Vec<PathBuf> = picked
        .into_iter()
        .filter_map(|path| path.into_path().ok())
        .collect();
    dropped.remember(&paths, Instant::now());
    Ok(paths)
}

const NOT_DROPPED: &str = "Feresa reads only a file just dropped on its window.";
/// A preview is read whole and drawn small; a larger file shows its icon instead.
const MAX_PREVIEW: u64 = 8 * 1024 * 1024;

fn name_of(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// At most `limit` bytes of the file; None when it is longer, even if it grew since it was measured.
fn read_at_most(path: &Path, len: u64, limit: u64) -> std::io::Result<Option<Vec<u8>>> {
    if len > limit {
        return Ok(None);
    }
    let mut bytes = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= limit).then_some(bytes))
}

fn describe(path: &Path) -> Result<DroppedFile, String> {
    let meta =
        fs::metadata(path).map_err(|err| format!("{} could not be read: {err}", name_of(path)))?;
    if meta.is_dir() {
        return Ok(DroppedFile::Folder);
    }
    let preview = preview_type(path).and_then(|media_type| {
        let bytes = read_at_most(path, meta.len(), MAX_PREVIEW).ok()??;
        looks_like(media_type, &bytes).then(|| Preview {
            media_type,
            data_base64: STANDARD.encode(&bytes),
        })
    });
    Ok(DroppedFile::File { preview })
}

fn preview_type(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "svg" => Some("image/svg+xml"),
        "bmp" => Some("image/bmp"),
        _ => None,
    }
}

/// A file whose bytes do not match its name shows its icon, not a broken picture.
fn looks_like(media_type: &str, bytes: &[u8]) -> bool {
    if media_type == "image/bmp" {
        return bytes.starts_with(b"BM");
    }
    let head = &bytes[..bytes.len().min(4096)];
    head.windows(4).any(|window| window == b"<svg")
}

fn read_image(path: &Path, limit: u64) -> Result<DroppedImage, String> {
    let name = name_of(path);
    let failed = |err: std::io::Error| format!("{name} could not be read: {err}");
    let meta = fs::metadata(path).map_err(failed)?;
    if !meta.is_file() {
        return Err(format!("{name} is a folder, not an image."));
    }
    let Some(bytes) = read_at_most(path, meta.len(), limit).map_err(failed)? else {
        return Ok(DroppedImage::TooLarge);
    };
    let Some(media_type) = media_type(&bytes) else {
        return Ok(DroppedImage::Unsupported);
    };
    Ok(DroppedImage::Image {
        media_type,
        data_base64: STANDARD.encode(&bytes),
    })
}

/// Taken from the bytes, not the name: the agent refuses an image whose type does not match them.
fn media_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    fn write(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.path().join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn only_a_dropped_path_is_offered_and_once_per_drop() {
        let dropped = Dropped::default();
        let now = Instant::now();
        let shot = PathBuf::from(r"C:\Users\me\shot.png");
        assert!(!dropped.take(&shot, now));
        dropped.remember(&[shot.clone(), PathBuf::from(r"C:\notes.txt")], now);
        dropped.remember(std::slice::from_ref(&shot), now);
        assert!(!dropped.take(Path::new(r"C:\Users\me\other.png"), now));
        assert!(dropped.take(&shot, now));
        assert!(dropped.take(&shot, now));
        assert!(!dropped.take(&shot, now));
    }

    #[test]
    fn a_drop_is_offered_only_for_a_while() {
        let dropped = Dropped::default();
        let then = Instant::now();
        let shot = PathBuf::from(r"C:\shot.png");
        dropped.remember(std::slice::from_ref(&shot), then);
        assert!(!dropped.take(&shot, then + READ_WITHIN));
    }

    #[test]
    fn the_type_comes_from_the_bytes_not_the_name() {
        let dir = tempfile::tempdir().unwrap();
        let read = |name: &str, bytes: &[u8]| read_image(&write(&dir, name, bytes), MAX_BYTES);
        assert_eq!(
            read("looks.jpg", PNG).unwrap(),
            DroppedImage::Image {
                media_type: "image/png",
                data_base64: STANDARD.encode(PNG),
            }
        );
        for (name, bytes, expected) in [
            ("a.jpeg", &[0xFF, 0xD8, 0xFF, 0xE0][..], "image/jpeg"),
            ("a.gif", b"GIF89a\x01\0", "image/gif"),
            ("a.webp", b"RIFF\x24\0\0\0WEBPVP8 ", "image/webp"),
        ] {
            match read(name, bytes).unwrap() {
                DroppedImage::Image { media_type, .. } => {
                    assert_eq!(media_type, expected, "{name}")
                }
                other => panic!("{name}: {other:?}"),
            }
        }
        assert_eq!(
            read("fake.png", b"not an image").unwrap(),
            DroppedImage::Unsupported
        );
        assert_eq!(
            read("old.png", b"BM\0\0").unwrap(),
            DroppedImage::Unsupported
        );
    }

    #[test]
    fn a_file_over_the_limit_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(&dir, "big.png", PNG);
        let size = PNG.len() as u64;
        assert_eq!(read_image(&path, size - 1).unwrap(), DroppedImage::TooLarge);
        assert!(matches!(
            read_image(&path, size).unwrap(),
            DroppedImage::Image { .. }
        ));
    }

    #[test]
    fn a_folder_or_a_missing_file_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("shots.png");
        fs::create_dir(&folder).unwrap();
        assert_eq!(
            read_image(&folder, MAX_BYTES).unwrap_err(),
            "shots.png is a folder, not an image."
        );
        let missing = read_image(&dir.path().join("gone.png"), MAX_BYTES).unwrap_err();
        assert!(
            missing.starts_with("gone.png could not be read: "),
            "{missing}"
        );
    }

    #[test]
    fn the_cap_is_the_composers() {
        // The composer says "under 24 MB in all".
        assert_eq!(MAX_BYTES, 24_330_240);
    }

    #[test]
    fn the_page_gets_a_tagged_answer() {
        let image = DroppedImage::Image {
            media_type: "image/png",
            data_base64: "iVBORw==".into(),
        };
        assert_eq!(
            serde_json::to_value(image).unwrap(),
            serde_json::json!({ "kind": "image", "media_type": "image/png", "data_base64": "iVBORw==" })
        );
        assert_eq!(
            serde_json::to_value(DroppedImage::TooLarge).unwrap(),
            serde_json::json!({ "kind": "too_large" })
        );
    }

    const SVG: &[u8] = b"<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\"/>";

    #[test]
    fn a_folder_or_a_file_is_described_with_a_thumbnail_only_for_svg_and_bmp() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("docs");
        fs::create_dir(&folder).unwrap();
        assert_eq!(describe(&folder).unwrap(), DroppedFile::Folder);
        let pdf = write(&dir, "slip (2).pdf", b"%PDF-1.7");
        assert_eq!(describe(&pdf).unwrap(), DroppedFile::File { preview: None });
        assert_eq!(
            describe(&write(&dir, "logo.SVG", SVG)).unwrap(),
            DroppedFile::File {
                preview: Some(Preview {
                    media_type: "image/svg+xml",
                    data_base64: STANDARD.encode(SVG),
                }),
            }
        );
        match describe(&write(&dir, "old.bmp", b"BM\0\0\0\0")).unwrap() {
            DroppedFile::File {
                preview: Some(Preview { media_type, .. }),
            } => assert_eq!(media_type, "image/bmp"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_thumbnail_needs_matching_bytes_and_a_small_file() {
        let dir = tempfile::tempdir().unwrap();
        for (name, bytes) in [("fake.bmp", &b"not a bitmap"[..]), ("fake.svg", PNG)] {
            assert_eq!(
                describe(&write(&dir, name, bytes)).unwrap(),
                DroppedFile::File { preview: None },
                "{name}"
            );
        }
        let big = write(&dir, "big.bmp", b"BM");
        File::options()
            .write(true)
            .open(&big)
            .unwrap()
            .set_len(MAX_PREVIEW + 1)
            .unwrap();
        assert_eq!(describe(&big).unwrap(), DroppedFile::File { preview: None });
    }

    #[test]
    fn a_missing_file_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let missing = describe(&dir.path().join("gone.pdf")).unwrap_err();
        assert!(
            missing.starts_with("gone.pdf could not be read: "),
            "{missing}"
        );
    }

    #[test]
    fn the_page_gets_a_tagged_description() {
        assert_eq!(
            serde_json::to_value(DroppedFile::Folder).unwrap(),
            serde_json::json!({ "kind": "folder" })
        );
        assert_eq!(
            serde_json::to_value(DroppedFile::File { preview: None }).unwrap(),
            serde_json::json!({ "kind": "file" })
        );
        let svg = DroppedFile::File {
            preview: Some(Preview {
                media_type: "image/svg+xml",
                data_base64: "PHN2Zz4=".into(),
            }),
        };
        assert_eq!(
            serde_json::to_value(svg).unwrap(),
            serde_json::json!({ "kind": "file", "preview": { "media_type": "image/svg+xml", "data_base64": "PHN2Zz4=" } })
        );
    }
}
