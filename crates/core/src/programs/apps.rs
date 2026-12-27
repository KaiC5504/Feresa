//! Tells the window which apps with a tab the chats' commands run, so that it lays their windows
//! over it.

use std::sync::Arc;
use std::time::Duration;

use feresa_protocol::{AppKind, AppPrograms};

use super::{follow, words};
use crate::Core;

/// Windows can say that a program ended before it counts as ended.
const LOOKS_AGAIN: Duration = Duration::from_secs(2);

/// The app a program's file is, by its name: `Godot_v4.7.1-stable_win64_console.exe` too.
pub(crate) fn app_of(file: &str) -> Option<AppKind> {
    let name = words::stem(file).to_lowercase();
    // `godotenv` runs a command with the variables of a file.
    (name.starts_with("godot") && name != "godotenv").then_some(AppKind::Godot)
}

pub(crate) async fn keep_telling(core: Arc<Core>) {
    let mut changes = follow::changes();
    loop {
        changes.mark_unchanged();
        let programs = core.programs.apps();
        let any = !programs.is_empty();
        core.browser.tell_apps(AppPrograms { programs });
        let changed = match any {
            true => tokio::time::timeout(LOOKS_AGAIN, changes.changed()).await,
            false => Ok(changes.changed().await),
        };
        if matches!(changed, Ok(Err(_))) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn godot_is_known_by_its_files_name() {
        for file in [
            r"D:\Apps\Godot_v4.7.1-stable_win64.exe",
            r"D:\Apps\Godot_v4.7.1-stable_win64_console.exe",
            r"C:\Users\me\scoop\shims\godot.exe",
            "/usr/bin/godot4",
        ] {
            assert_eq!(app_of(file), Some(AppKind::Godot), "{file}");
        }
        for file in [r"D:\Godot\blender.exe", r"C:\go\bin\godotenv.exe", ""] {
            assert_eq!(app_of(file), None, "{file}");
        }
    }
}
