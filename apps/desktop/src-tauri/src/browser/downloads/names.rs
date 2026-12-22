//! What a downloaded file may be called, and how it gets there without taking another's place.

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use std::{fs, process, thread};

use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_HIDDEN, MOVEFILE_WRITE_THROUGH, MoveFileExW, SetFileAttributesW,
};

use crate::browser::fetch;

/// WebView2 writes straight into the file's name, so what is not whole yet stays in here.
const WORK: &str = ".feresa-downloads";
/// Long enough for `WORK`, its folder and a number in the name.
const WORK_ROOM: usize = 45;
const LONGEST_PATH: usize = 259;
const LONGEST_ENDING: usize = 20;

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

const TRIES: u32 = 40;
const TRY_EVERY: Duration = Duration::from_millis(250);

/// The name in this folder for a new file: never one that is there, being downloaded or `taken`.
pub fn free_name(folder: &Path, name: &str, taken: &[PathBuf]) -> PathBuf {
    let target = shortened(folder, &safe_name(name));
    let is_free = |path: &PathBuf| {
        let there = [path.clone(), with(path, ".part"), with(path, ".part.json")];
        !there.iter().any(|path| path.symlink_metadata().is_ok()) && !is_among(path, taken)
    };
    (0..)
        .map(|number| numbered(&target, number))
        .find(is_free)
        .unwrap_or(target)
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
        return "download".into();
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
        let fits = fetch::fits(&path) && length + WORK_ROOM <= LONGEST_PATH;
        if fits || stem.chars().count() <= 1 {
            return path;
        }
        stem.pop();
    }
}

/// `setup.zip`, `setup (1).zip`, `setup (2).zip`.
fn numbered(path: &Path, number: u32) -> PathBuf {
    if number == 0 {
        return path.to_owned();
    }
    let mut name = path.file_stem().unwrap_or_default().to_owned();
    name.push(format!(" ({number})"));
    if let Some(extension) = path.extension() {
        name.push(".");
        name.push(extension);
    }
    path.with_file_name(name)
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

/// A folder of its own for one download of WebView2's.
pub fn make_work_folder(folder: &Path) -> io::Result<PathBuf> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let all = folder.join(WORK);
    fs::create_dir_all(&all)?;
    let path = wide(&all);
    // SAFETY: the path ends with a zero and outlives the call.
    unsafe { SetFileAttributesW(path.as_ptr(), FILE_ATTRIBUTE_HIDDEN) };
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let own = all.join(format!("{}-{number}", process::id()));
    // One of an ended Feresa that had this process's number.
    let _ = fs::remove_dir_all(&own);
    fs::create_dir(&own)?;
    Ok(own)
}

/// `WORK` itself goes with the last folder in it.
pub fn remove_work_folder(own: &Path) {
    let _ = patiently(|| match fs::remove_dir_all(own) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    });
    if let Some(all) = own.parent() {
        let _ = fs::remove_dir(all);
    }
}

/// What a Feresa left behind that ended in the middle of WebView2's downloads.
pub fn clear_left_behind(folder: &Path) {
    for entry in fs::read_dir(folder.join(WORK))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name();
        let process = name.to_str().and_then(|name| name.split_once('-'));
        if let Some(process) = process.and_then(|(process, _)| process.parse().ok())
            && process != process::id()
            && crate::update::wait_for_exit(process, Duration::ZERO)
        {
            remove_work_folder(&entry.path());
        }
    }
}

/// Moves a finished file to its name, or the next free number of it. Never over another file.
pub fn move_into_place(file: &Path, target: &Path) -> io::Result<PathBuf> {
    let from = wide(file);
    patiently(|| {
        for number in 0.. {
            let path = numbered(target, number);
            // SAFETY: both paths end with a zero and outlive the call.
            let moved =
                unsafe { MoveFileExW(from.as_ptr(), wide(&path).as_ptr(), MOVEFILE_WRITE_THROUGH) };
            if moved != 0 {
                return Ok(path);
            }
            let err = io::Error::last_os_error();
            let code = err.raw_os_error().unwrap_or_default() as u32;
            if ![ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS].contains(&code) {
                return Err(err);
            }
        }
        unreachable!("some number is free")
    })
}

/// A virus scanner can hold a new file for a while.
fn patiently<T>(mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for _ in 1..TRIES {
        match attempt() {
            Err(err) if err.kind() != io::ErrorKind::NotFound => thread::sleep(TRY_EVERY),
            done => return done,
        }
    }
    attempt()
}

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

#[cfg(test)]
mod tests {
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
    fn a_long_name_keeps_its_ending() {
        let folder = tempfile::tempdir().unwrap();
        let name = name_in(folder.path(), &format!("{}.zip", "é".repeat(400)), &[]);
        assert!(name.ends_with("é.zip") && name.chars().count() > 50);
        assert!(fetch::fits(&folder.path().join(name)));
    }

    #[test]
    fn a_finished_file_never_replaces_another() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let work = make_work_folder(folder).unwrap();
        let (file, target) = (work.join("a.zip"), folder.join("a.zip"));
        fs::write(&file, "new").unwrap();
        fs::write(&target, "old").unwrap();
        let there = move_into_place(&file, &target).unwrap();
        assert_eq!(there, folder.join("a (1).zip"));
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert_eq!(fs::read(&there).unwrap(), b"new");
        remove_work_folder(&work);
        assert!(!folder.join(WORK).exists());
    }

    #[test]
    fn only_what_an_ended_feresa_left_is_cleared() {
        let folder = tempfile::tempdir().unwrap();
        let own = make_work_folder(folder.path()).unwrap();
        // Process numbers are multiples of four.
        let left = own.with_file_name("4294967291-0");
        let other = own.with_file_name("holiday");
        for path in [&left, &other] {
            fs::create_dir(path).unwrap();
            fs::write(path.join("x"), "x").unwrap();
        }
        clear_left_behind(folder.path());
        assert!(own.exists() && other.exists() && !left.exists());
    }
}
