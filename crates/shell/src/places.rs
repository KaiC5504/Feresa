//! Which Feresa this is, and where it keeps its things.

use std::path::{Path, PathBuf};

/// A debug build is the dev app, with its own name, identifier and data folder.
pub const DEV: bool = cfg!(debug_assertions);

pub fn app_name() -> &'static str {
    if DEV { "Feresa Dev" } else { "Feresa" }
}

pub fn app_id(dev: bool) -> &'static str {
    if dev {
        "dev.feresa.desktop"
    } else {
        "app.feresa.desktop"
    }
}

pub fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

pub fn data_dir() -> PathBuf {
    if let Some(dir) = env_var("FERESA_DATA_DIR") {
        return dir.into();
    }
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    local.join(app_name())
}

/// Beside the data folder, never inside it, as the core has it for the database's backups.
pub fn backup_dir(data_dir: &Path) -> PathBuf {
    if let Some(dir) = env_var("FERESA_BACKUP_DIR") {
        return dir.into();
    }
    let mut name = data_dir.file_name().unwrap_or_default().to_os_string();
    name.push(" Backups");
    data_dir.with_file_name(name)
}

/// A run with a data folder of its own keeps out of the owner's downloads too.
pub fn downloads_dir() -> PathBuf {
    use windows_sys::Win32::UI::Shell::FOLDERID_Downloads;

    let usual = || crate::picker::known_folder(&FOLDERID_Downloads);
    let own = env_var("FERESA_DATA_DIR").is_some();
    let usual = if own { None } else { usual() };
    usual.unwrap_or_else(|| data_dir().join("downloads"))
}

/// Windows' "Hide pointer while typing" mouse setting.
pub fn hides_pointer_while_typing() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETMOUSEVANISH, SystemParametersInfoW};

    let mut on = 0i32;
    let read = unsafe { SystemParametersInfoW(SPI_GETMOUSEVANISH, 0, (&raw mut on).cast(), 0) };
    read != 0 && on != 0
}
