//! The folders of another device, for picking where files land.

use std::path::PathBuf;
use std::sync::Arc;

use feresa_protocol::{DeviceFolders, DeviceFoldersParams, DevicePlace, DevicePlaceKind, RpcError};

use super::no_answer;
use crate::Core;
use crate::moves::wire::{Answer, Ask, Reply};
use crate::paths;
use crate::router::{bad_request, unavailable};

pub(crate) async fn ask(
    core: &Arc<Core>,
    params: DeviceFoldersParams,
) -> Result<DeviceFolders, RpcError> {
    let asked = core
        .devices
        .ask(&params.device_id, Ask::Folders { path: params.path });
    match asked.await {
        Ok(Answer::Folders(folders)) => Ok(folders),
        Ok(Answer::Refused(why)) => Err(bad_request(why)),
        Ok(other) => {
            let name = core.devices.name_of(&params.device_id);
            Err(unavailable(Reply::Answer(other).refusal(&name)))
        }
        Err(err) => {
            tracing::warn!("the folders of a device got no answer: {err}");
            let name = core.devices.name_of(&params.device_id);
            Err(unavailable(no_answer(&name, &err)))
        }
    }
}

pub(crate) async fn of_this_device(path: Option<String>) -> Answer {
    let listed = tokio::task::spawn_blocking(move || list(path.map(PathBuf::from)));
    match listed.await {
        Ok(Ok(folders)) => Answer::Folders(folders),
        Ok(Err(why)) => Answer::Refused(why),
        Err(err) => {
            tracing::error!("listing a folder for another device failed: {err}");
            Answer::Refused("That folder could not be opened.".into())
        }
    }
}

fn list(path: Option<PathBuf>) -> Result<DeviceFolders, String> {
    let places: Vec<DevicePlace> = places();
    let start = || {
        let downloads = places
            .iter()
            .find(|it| it.kind == DevicePlaceKind::Downloads);
        downloads
            .or(places.first())
            .map(|it| PathBuf::from(&it.path))
    };
    let path = path.or_else(start).ok_or("There is no folder to show.")?;
    if !path.is_absolute() {
        return Err(format!("{} is not a full path.", path.display()));
    }
    let inside = std::fs::read_dir(&path)
        .map_err(|err| format!("{} could not be opened: {err}", path.display()))?;
    let mut folders: Vec<String> = inside
        .flatten()
        .filter(|entry| entry.metadata().is_ok_and(|about| is_shown_folder(&about)))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.ends_with(['.', ' ']))
        .collect();
    folders.sort_by_key(|name| name.to_lowercase());
    Ok(DeviceFolders {
        path: path.display().to_string(),
        folders,
        places,
        drives: drives(),
    })
}

#[cfg(windows)]
fn is_shown_folder(about: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;
    about.is_dir() && about.file_attributes() & FILE_ATTRIBUTE_HIDDEN == 0
}

#[cfg(not(windows))]
fn is_shown_folder(about: &std::fs::Metadata) -> bool {
    about.is_dir()
}

fn places() -> Vec<DevicePlace> {
    use DevicePlaceKind::{Desktop, Documents, Downloads, Home};
    [Home, Desktop, Documents, Downloads]
        .into_iter()
        .filter_map(|kind| {
            let path = paths::place(kind).filter(|it| it.is_dir())?;
            let path = path.to_str()?.to_owned();
            Some(DevicePlace { kind, path })
        })
        .collect()
}

#[cfg(windows)]
fn drives() -> Vec<String> {
    use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    use windows_sys::Win32::System::WindowsProgramming::DRIVE_CDROM;
    // SAFETY: takes nothing and only answers a number.
    let there = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|n| there & (1 << n) != 0)
        .map(|n| format!("{}:\\", char::from(b'A' + n)))
        .filter(|drive| {
            let name: Vec<u16> = drive.encode_utf16().chain([0]).collect();
            // SAFETY: the name ends with a zero and is there for the call.
            unsafe { GetDriveTypeW(name.as_ptr()) != DRIVE_CDROM }
        })
        .collect()
}

#[cfg(not(windows))]
fn drives() -> Vec<String> {
    vec!["/".into()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_shows_the_folders_in_it() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["b", "A", "c.d"] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
        }
        std::fs::write(dir.path().join("file"), "").unwrap();
        let listed = list(Some(dir.path().to_owned())).unwrap();
        assert_eq!(listed.folders, ["A", "b", "c.d"]);
        assert!(!listed.places.is_empty() && !listed.drives.is_empty());
        assert!(list(Some("relative".into())).is_err());
        assert!(list(Some(dir.path().join("none"))).is_err());
        assert!(!list(None).unwrap().path.is_empty());
    }
}
