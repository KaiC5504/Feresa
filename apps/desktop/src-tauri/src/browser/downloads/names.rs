//! What a downloaded file may be called, and how it gets there without taking another's place.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use super::work;
use crate::browser::fetch::{self, numbered};

const LONGEST_PATH: usize = 259;
const LONGEST_ENDING: usize = 20;
const NAMELESS: &str = "download";
/// Each brings the name nearer to one that fits and is safe.
const TRIES: usize = 10;

/// Explorer reads these by itself when it only shows their folder, and can be led to a server by
/// them. The last is ours: a page could hand Feresa an unfinished download of its own making.
const READ_BY_ITSELF: [&str; 8] = [
    ".lnk",
    ".scf",
    ".url",
    ".local",
    ".library-ms",
    ".searchconnector-ms",
    ".part",
    ".part.json",
];

/// The name in this folder for a new file: never one that is there, being downloaded or `taken`.
pub fn free_name(folder: &Path, name: &str, taken: &[PathBuf]) -> PathBuf {
    let target = safe_path(folder, name);
    let is_free = |path: &PathBuf| {
        let there = [path.clone(), with(path, ".part"), with(path, ".part.json")];
        !there.iter().any(|path| path.symlink_metadata().is_ok()) && !is_among(path, taken)
    };
    (0..)
        .map(|number| numbered(&target, number))
        .find(is_free)
        .unwrap_or(target)
}

/// Making a name shorter can bring an ending back that was not safe, so what will be written is
/// looked at again.
fn safe_path(folder: &Path, name: &str) -> PathBuf {
    let mut name = safe_name(name);
    for _ in 0..TRIES {
        let path = shortened(folder, &name);
        let written = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let safe = safe_name(&written);
        if safe == written {
            return path;
        }
        name = safe;
    }
    folder.join(NAMELESS)
}

/// Windows tells no difference between `A.zip` and `a.zip`.
pub fn is_among(path: &Path, others: &[PathBuf]) -> bool {
    let same = |other: &PathBuf| {
        other.to_string_lossy().to_lowercase() == path.to_string_lossy().to_lowercase()
    };
    others.iter().any(same)
}

fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let plain: String = last
        .chars()
        .map(|c| if is_refused(c) { '_' } else { c })
        .collect();
    let mut name = plain.trim_start().trim_end_matches([' ', '.']).to_string();
    if name.is_empty() {
        return NAMELESS.into();
    }
    if is_device(&name) || name.eq_ignore_ascii_case("desktop.ini") {
        name.insert(0, '_');
    }
    let lower = name.to_lowercase();
    let is_class = lower
        .rsplit('.')
        .next()
        .is_some_and(|it| it.starts_with('{'));
    if is_class || READ_BY_ITSELF.iter().any(|ending| lower.ends_with(ending)) {
        name.push_str(".download");
    }
    name
}

/// What Windows does not take in a name, and marks that hide a part of it or turn it around.
fn is_refused(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\u{ad}' | '\u{61c}' | '\u{200b}'
                ..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}'
        )
}

fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_uppercase();
    let numbered = |of: &str| {
        let number = stem.strip_prefix(of);
        number.is_some_and(|it| it.chars().count() == 1 && it.chars().all(is_port))
    };
    ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str())
        || numbered("COM")
        || numbered("LPT")
}

fn is_port(c: char) -> bool {
    c.is_ascii_digit() || matches!(c, '¹' | '²' | '³')
}

/// Takes letters off the name, not its ending, until every path made of it is one Windows takes.
fn shortened(folder: &Path, name: &str) -> PathBuf {
    let dot = name
        .rfind('.')
        .filter(|at| *at > 0 && name.len() - at <= LONGEST_ENDING);
    let (stem, ending) = name.split_at(dot.unwrap_or(name.len()));
    let mut stem = stem.to_string();
    loop {
        let path = folder.join(format!("{}{ending}", stem.trim_end()));
        let length = path.as_os_str().encode_wide().count();
        let fits = fetch::fits(&path) && length + work::ROOM <= LONGEST_PATH;
        if fits || stem.chars().count() <= 1 {
            return path;
        }
        stem.pop();
    }
}

fn with(path: &Path, ending: &str) -> PathBuf {
    let mut path = path.as_os_str().to_owned();
    path.push(ending);
    path.into()
}

/// Whether the fast downloader still has files under this name.
pub fn has_parts(target: &Path) -> bool {
    with(target, ".part").exists() || with(target, ".part.json").exists()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn name_in(folder: &Path, name: &str, taken: &[PathBuf]) -> String {
        let path = free_name(folder, name, taken);
        assert_eq!(path.parent(), Some(folder), "{name}");
        path.file_name().unwrap().to_str().unwrap().into()
    }

    #[test]
    fn a_taken_name_gets_a_number() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        assert_eq!(name_in(folder, "a.zip", &[]), "a.zip");
        fs::write(folder.join("A.zip"), "x").unwrap();
        assert_eq!(name_in(folder, "a.zip", &[]), "a (1).zip");
        let running = [folder.join("a (1).ZIP")];
        assert_eq!(name_in(folder, "a.zip", &running), "a (2).zip");
        fs::write(folder.join("b.part"), "x").unwrap();
        fs::write(folder.join("c.part.json"), "x").unwrap();
        assert_eq!(name_in(folder, "b", &[]), "b (1)");
        assert_eq!(name_in(folder, "c", &[]), "c (1)");
    }

    #[test]
    fn a_name_cannot_leave_the_folder() {
        let folder = tempfile::tempdir().unwrap();
        for (name, safe) in [
            (r"..\x.exe", "x.exe"),
            ("../../x.exe", "x.exe"),
            (r"C:\Windows\x.exe", "x.exe"),
            ("C:x", "C_x"),
            ("x.exe:stream", "x.exe_stream"),
            ("con.txt", "_con.txt"),
            ("COM1", "_COM1"),
            ("nul .txt", "_nul.txt"),
            ("company.txt", "company.txt"),
            ("x.exe.", "x.exe"),
            ("x.exe . .", "x.exe"),
            ("..", "download"),
            ("", "download"),
            ("a\u{202e}gpj.exe", "a_gpj.exe"),
        ] {
            assert_eq!(name_in(folder.path(), name, &[]), safe, "{name:?}");
        }
    }

    #[test]
    fn a_page_cannot_hand_over_a_file_that_is_read_by_itself() {
        let folder = tempfile::tempdir().unwrap();
        for name in [
            "x.lnk",
            "x.SCF",
            "x.library-ms",
            "x.zip.part",
            "x.zip.part.json",
            "x.{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
        ] {
            let safe = name_in(folder.path(), name, &[]);
            assert_eq!(safe, format!("{name}.download"));
        }
        assert_eq!(name_in(folder.path(), "desktop.ini", &[]), "_desktop.ini");
    }

    #[test]
    fn a_name_that_is_made_shorter_stays_safe() {
        let folder = tempfile::tempdir().unwrap();
        for hidden in [
            "photo.lnk",
            "x.library-ms",
            "x.part",
            "x.part.json",
            "con",
            "a.",
        ] {
            for gap in [" ".repeat(200), ".".repeat(200), " .".repeat(100)] {
                for ending in ["b".repeat(25), format!("{}.zip", "b".repeat(25))] {
                    let name = format!("{hidden}{gap}.{ending}");
                    let written = name_in(folder.path(), &name, &[]);
                    assert_eq!(safe_name(&written), written, "{hidden}");
                    assert!(!written.ends_with(".lnk"), "{written}");
                }
            }
        }
    }

    #[test]
    fn a_long_name_keeps_its_ending() {
        let folder = tempfile::tempdir().unwrap();
        let name = name_in(folder.path(), &format!("{}.zip", "é".repeat(400)), &[]);
        assert!(name.ends_with("é.zip") && name.chars().count() > 50);
        assert!(fetch::fits(&folder.path().join(name)));
    }
}
