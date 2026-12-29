//! Puts the extension in a folder for the owner to load, and tells Chrome which program it may start.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::ptr;

use serde_json::json;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};

use super::EXTENSION;
use crate::icons::{self, Ink};
use crate::places;
use crate::wide;

/// Regular and semibold, as the window has them.
const GEIST: (&[u8], &[u8]) = (
    include_bytes!("../../../../../apps/desktop/src/styles/fitted/geist-latin-400.woff2"),
    include_bytes!("../../../../../apps/desktop/src/styles/fitted/geist-latin-600.woff2"),
);

const PROGRAM: &str = "app.feresa.cookies";
const DEV_PROGRAM: &str = "dev.feresa.cookies";

pub fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join("chrome-extension")
}

/// The name the extension asks Chrome for.
pub fn program_name(dev: bool) -> &'static str {
    if dev { DEV_PROGRAM } else { PROGRAM }
}

/// Gives the folder to load in Chrome.
pub fn set_up(data_dir: &Path, program: &Path) -> io::Result<PathBuf> {
    let host = write(data_dir, program, places::DEV, icons::apps_ink())?;
    register(program_name(places::DEV), &host)?;
    Ok(folder(data_dir))
}

/// Brings what an earlier build wrote up to date, once the owner has set it up.
pub fn renew(data_dir: &Path, program: &Path) -> io::Result<()> {
    if folder(data_dir).join("manifest.json").exists() {
        set_up(data_dir, program)?;
    }
    Ok(())
}

/// Gives the file that describes the program to Chrome.
pub(super) fn write(data_dir: &Path, program: &Path, dev: bool, ink: Ink) -> io::Result<PathBuf> {
    let folder = folder(data_dir);
    fs::create_dir_all(&folder)?;
    let name = program_name(dev);
    let popup = include_str!("extension/popup.js").replace(PROGRAM, name);
    let put = |file: &str, content: &[u8]| keep(&folder.join(file), content);
    put("popup.html", include_bytes!("extension/popup.html"))?;
    put("popup.css", include_bytes!("extension/popup.css"))?;
    put("popup.js", popup.as_bytes())?;
    let (regular, bold) = GEIST;
    put("geist-400.woff2", regular)?;
    put("geist-600.woff2", bold)?;
    for size in [16, 20, 24, 32, 48, 96] {
        put(&format!("logo-{size}.png"), icons::logo(size, ink))?;
    }
    // Last, as `renew` goes by it.
    put("manifest.json", include_bytes!("extension/manifest.json"))?;

    let host = data_dir.join("browser").join("from-chrome.json");
    fs::create_dir_all(data_dir.join("browser"))?;
    let described = json!({
        "name": name,
        "description": "Takes the cookies that Feresa's extension copies.",
        "path": program,
        "type": "stdio",
        "allowed_origins": [EXTENSION],
    });
    keep(&host, &serde_json::to_vec_pretty(&described)?)?;
    Ok(host)
}

fn keep(path: &Path, content: &[u8]) -> io::Result<()> {
    if fs::read(path).is_ok_and(|there| there == content) {
        return Ok(());
    }
    fs::write(path, content)
}

fn register(name: &str, host: &Path) -> io::Result<()> {
    let key = wide(format!(
        r"Software\Google\Chrome\NativeMessagingHosts\{name}"
    ));
    let path = wide(&*host.to_string_lossy());
    // SAFETY: the key and the path are NUL-terminated, and the byte count is the path's own.
    let status = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            ptr::null(),
            REG_SZ,
            path.as_ptr().cast(),
            (path.len() * 2) as u32,
        )
    };
    match status {
        0 => Ok(()),
        _ => Err(io::Error::from_raw_os_error(status as i32)),
    }
}
