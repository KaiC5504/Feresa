use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use feresa_protocol::DevicePlaceKind;

pub fn app_name(dev: bool) -> &'static str {
    if dev { "Feresa Dev" } else { "Feresa" }
}

pub fn default_data_dir(dev: bool) -> PathBuf {
    let local = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("USERPROFILE").map(|home| Path::new(&home).join("AppData").join("Local"))
        })
        .unwrap_or_else(env::temp_dir);
    local.join(app_name(dev))
}

/// `<data folder> Backups` beside the data folder, never inside it, so the backups outlive it.
pub fn default_backup_dir(data_dir: &Path) -> PathBuf {
    let mut name = data_dir
        .file_name()
        .map_or_else(|| "Feresa".into(), OsStr::to_os_string);
    name.push(" Backups");
    data_dir.with_file_name(name)
}

/// Where the owner has a folder of that kind, which on Windows can be moved.
#[cfg(windows)]
pub(crate) fn place(kind: DevicePlaceKind) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Profile,
        SHGetKnownFolderPath,
    };

    let id = match kind {
        DevicePlaceKind::Home => FOLDERID_Profile,
        DevicePlaceKind::Desktop => FOLDERID_Desktop,
        DevicePlaceKind::Documents => FOLDERID_Documents,
        DevicePlaceKind::Downloads => FOLDERID_Downloads,
    };
    let mut text = std::ptr::null_mut();
    // SAFETY: `id` and `text` are there for the call, and no user's token means this one's.
    let answered = unsafe { SHGetKnownFolderPath(&id, 0, std::ptr::null_mut(), &mut text) };
    let path = (answered == 0 && !text.is_null()).then(|| {
        // SAFETY: Windows gave a text that ends with a zero.
        let wide = unsafe {
            let len = (0..).take_while(|at| *text.add(*at) != 0).count();
            std::slice::from_raw_parts(text, len)
        };
        PathBuf::from(OsString::from_wide(wide))
    });
    // SAFETY: the text is this caller's to free, also when it is null.
    unsafe { CoTaskMemFree(text.cast()) };
    path
}

#[cfg(not(windows))]
pub(crate) fn place(kind: DevicePlaceKind) -> Option<PathBuf> {
    let home = env::var_os("HOME").map(PathBuf::from)?;
    Some(match kind {
        DevicePlaceKind::Home => home,
        DevicePlaceKind::Desktop => home.join("Desktop"),
        DevicePlaceKind::Documents => home.join("Documents"),
        DevicePlaceKind::Downloads => home.join("Downloads"),
    })
}

/// The bytes that are free for this program on the drive of a folder that exists.
#[cfg(windows)]
pub fn free_space(folder: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let mut name: Vec<u16> = folder.as_os_str().encode_wide().collect();
    // Windows wants it to end so for a folder of a network drive.
    name.extend([u16::from(b'\\'), 0]);
    let mut free = 0;
    // SAFETY: the name ends with a zero, `free` is there for the call, and the others may be null.
    let answered = unsafe {
        GetDiskFreeSpaceExW(
            name.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    match answered {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(free),
    }
}

/// Elsewhere what does not fit fails as it is written.
#[cfg(not(windows))]
pub fn free_space(_: &Path) -> io::Result<u64> {
    Ok(u64::MAX)
}

/// Without the `\\?\` that a long path or one on a server still has: PowerShell finds nothing
/// beside a script it runs from such a path, and `cmd` not even the script.
pub(crate) fn plain(path: PathBuf) -> PathBuf {
    let Some(rest) = path.to_str().and_then(|text| text.strip_prefix(r"\\?\")) else {
        return path;
    };
    match rest.strip_prefix(r"UNC\") {
        Some(on_server) => format!(r"\\{on_server}").into(),
        None => rest.into(),
    }
}

/// Whether Windows takes `path` for another one: it drops these ends unless the path starts with
/// `\\?\`.
pub(crate) fn loses_an_end(path: &Path) -> bool {
    path.components().any(|part| match part {
        Component::Normal(name) => name.to_string_lossy().ends_with(['.', ' ']),
        _ => false,
    })
}

/// A folder as a project stores it.
pub(crate) struct ProjectFolder {
    /// Canonical, without the `\\?\` prefix unless the path needs it (over 260 characters).
    pub path: String,
    pub name: String,
    /// The canonical path lower-cased, since Windows treats paths that differ only in case as one.
    pub key: String,
}

pub(crate) enum FolderError {
    NotAbsolute,
    NotFound,
    NotAFolder,
    NotUnicode,
    Unreadable(io::Error),
}

pub(crate) fn project_folder(path: &str) -> Result<ProjectFolder, FolderError> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return Err(FolderError::NotAbsolute);
    }
    let metadata = fs::metadata(path).map_err(|err| match err.kind() {
        io::ErrorKind::NotFound => FolderError::NotFound,
        _ => FolderError::Unreadable(err),
    })?;
    if !metadata.is_dir() {
        return Err(FolderError::NotAFolder);
    }
    let canonical = dunce::canonicalize(path).map_err(FolderError::Unreadable)?;
    let text = canonical
        .to_str()
        .ok_or(FolderError::NotUnicode)?
        .to_owned();
    let name = match canonical.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => text.clone(),
    };
    Ok(ProjectFolder {
        key: text.to_lowercase(),
        path: text,
        name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_drive_says_what_is_free() {
        assert!(free_space(&env::temp_dir()).unwrap() > 0);
        assert!(free_space(Path::new(r"C:\no such folder")).is_err());
    }

    #[test]
    fn a_plain_path_has_no_prefix() {
        for (from, to) in [
            (r"\\?\UNC\nas\work\it.cmd", r"\\nas\work\it.cmd"),
            (r"\\?\C:\work\it.cmd", r"C:\work\it.cmd"),
            (r"C:\work\it.cmd", r"C:\work\it.cmd"),
        ] {
            assert_eq!(plain(from.into()), Path::new(to));
        }
    }

    #[test]
    fn data_dir_names() {
        assert!(default_data_dir(true).ends_with("Feresa Dev"));
        assert!(default_data_dir(false).ends_with("Feresa"));
        assert_eq!(app_name(true), "Feresa Dev");
        assert_eq!(app_name(false), "Feresa");
    }

    #[test]
    fn backups_sit_beside_the_data_folder() {
        let local = Path::new(r"C:\Users\me\AppData\Local");
        assert_eq!(
            default_backup_dir(&local.join("Feresa")),
            local.join("Feresa Backups")
        );
        assert_eq!(
            default_backup_dir(&local.join("Feresa Dev")),
            local.join("Feresa Dev Backups")
        );
        assert_eq!(
            default_backup_dir(Path::new(r"D:\scratch\data\")),
            Path::new(r"D:\scratch\data Backups")
        );
    }
}
