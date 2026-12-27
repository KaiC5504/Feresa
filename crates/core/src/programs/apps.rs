//! Tells the window which apps with a tab the chats' commands run, so that it lays their windows
//! over it.

use std::fs::File;
use std::io::Read;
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

/// The app a program is, also a game under a name of its own.
pub(super) fn app_at(file: &str) -> Option<AppKind> {
    app_of(file).or_else(|| is_exported(file).then_some(AppKind::Godot))
}

/// Godot's exporter puts a game in a program that has a section for it, also when the game then lies
/// in a file beside it.
fn is_exported(file: &str) -> bool {
    const HEAD: u64 = 4096;
    const SECTION: usize = 40;
    let mut head = Vec::new();
    let read = File::open(file).and_then(|file| file.take(HEAD).read_to_end(&mut head));
    let number = |at: usize, long: usize| {
        let bytes = head.get(at..at.checked_add(long)?)?;
        Some(
            bytes
                .iter()
                .rev()
                .fold(0, |all, it| all << 8 | usize::from(*it)),
        )
    };
    let sections = || {
        let signature = number(0x3c, 4)?;
        if head.get(signature..signature.checked_add(4)?)? != b"PE\0\0" {
            return None;
        }
        let (count, optional) = (number(signature + 6, 2)?, number(signature + 20, 2)?);
        head.get(signature + 24 + optional..)
            .map(|all| all.as_chunks::<SECTION>().0.iter().take(count))
    };
    read.is_ok() && sections().is_some_and(|mut all| all.any(|it| it.starts_with(b"pck\0\0\0\0\0")))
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

    /// The start of a program with these sections.
    fn program(sections: &[&str]) -> Vec<u8> {
        const SIGNATURE: usize = 0x80;
        const OPTIONAL: usize = 240;
        let mut head = vec![0; SIGNATURE + 24 + OPTIONAL];
        head[..2].copy_from_slice(b"MZ");
        head[0x3c] = SIGNATURE as u8;
        head[SIGNATURE..SIGNATURE + 4].copy_from_slice(b"PE\0\0");
        head[SIGNATURE + 6] = sections.len() as u8;
        head[SIGNATURE + 20] = OPTIONAL as u8;
        for name in sections {
            let mut section = [0; 40];
            section[..name.len()].copy_from_slice(name.as_bytes());
            head.extend(section);
        }
        head
    }

    #[test]
    fn a_game_exported_under_its_own_name_is_known_by_what_is_in_it() {
        let folder = tempfile::tempdir().unwrap();
        let at = |name: &str, bytes: &[u8]| {
            let file = folder.path().join(name);
            std::fs::write(&file, bytes).unwrap();
            app_at(file.to_str().unwrap())
        };
        let game = program(&[".text", ".rdata", "pck", ".rsrc"]);
        assert_eq!(at("Kites.exe", &game), Some(AppKind::Godot));
        assert_eq!(
            at("blender.exe", &program(&[".text", ".pck", "pck2"])),
            None
        );
        // What stands after the last section is none.
        let mut after = program(&[".text"]);
        after.extend(&game[game.len() - 80..]);
        assert_eq!(at("after.exe", &after), None);
        assert_eq!(at("cut.exe", &game[..0x90]), None);
        assert_eq!(at("empty.exe", b""), None);
        let far = [&game[..0x3c], &[0xff; 4], &game[0x40..]].concat();
        assert_eq!(at("far.exe", &far), None);
        assert_eq!(app_at(r"Q:\nowhere\Kites.exe"), None);
    }
}
