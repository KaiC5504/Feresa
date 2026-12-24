//! The folders of files that the window's builds run from, one a build, beside the data.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::update::DESKTOP_EXE;

/// Tells the window where Feresa's own programs are.
pub const INSTALL_DIR: &str = "--install-dir=";
const FOLDER: &str = "window";
/// Written last: a folder without it is still being filled. It holds the name of the window's
/// program, everything but the interface, when whoever filled the folder knew it.
const WHOLE: &str = "whole";
const GOING: &str = ".old";

pub fn folder(data_dir: &Path, name: &str) -> PathBuf {
    data_dir.join(FOLDER).join(name)
}

pub fn exe(data_dir: &Path, name: &str) -> PathBuf {
    folder(data_dir, name).join(DESKTOP_EXE)
}

pub fn is_whole(data_dir: &Path, name: &str) -> bool {
    let folder = folder(data_dir, name);
    folder.join(WHOLE).is_file() && folder.join(DESKTOP_EXE).is_file()
}

/// Two builds with the same one differ in their interface alone. Unknown for an older build.
pub fn program(folder: &Path) -> Option<String> {
    let name = fs::read_to_string(folder.join(WHOLE)).ok()?;
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

fn made(folder: &Path) -> Option<SystemTime> {
    fs::metadata(folder.join(WHOLE)).ok()?.modified().ok()
}

/// Deletes the builds from before `own`, the folder this window runs from. Newer ones wait for
/// their update.
pub fn remove_older(own: &Path) {
    let (Some(all), Some(own_made)) = (own.parent(), made(own)) else {
        return;
    };
    let Ok(entries) = fs::read_dir(all) else {
        return;
    };
    for folder in entries.flatten().map(|entry| entry.path()) {
        let name = folder.file_name().unwrap_or_default().to_string_lossy();
        if name.ends_with(GOING) {
            let _ = fs::remove_dir_all(&folder);
        } else if folder != own && made(&folder).is_some_and(|made| made < own_made) {
            // Windows refuses this while a program runs from it, and then nothing of it goes.
            let going = folder.with_file_name(format!("{name}{GOING}"));
            if fs::rename(&folder, &going).is_ok() {
                let _ = fs::remove_dir_all(going);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn only_whole_builds_from_before_this_one_go() {
        let data = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let build = |name: &str, age: Option<u64>| {
            let folder = folder(data.path(), name);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join(DESKTOP_EXE), "").unwrap();
            if let Some(age) = age {
                let whole = fs::File::create(folder.join(WHOLE)).unwrap();
                whole.set_modified(now - Duration::from_secs(age)).unwrap();
            }
            folder
        };
        let own = build("own", Some(100));
        let (old, newer) = (build("old", Some(200)), build("newer", Some(1)));
        let (filling, going) = (build("filling", None), build("gone.old", None));
        assert!(is_whole(data.path(), "own") && !is_whole(data.path(), "filling"));

        // Its files are open, as a running program's are.
        let running = fs::File::open(old.join(DESKTOP_EXE)).unwrap();
        remove_older(&own);
        assert!(old.join(DESKTOP_EXE).is_file() && !going.exists());

        drop(running);
        remove_older(&own);
        assert!(!old.exists());
        assert!(own.exists() && newer.exists() && filling.exists());
    }
}
