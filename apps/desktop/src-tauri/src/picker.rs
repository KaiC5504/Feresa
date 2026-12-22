use std::collections::{HashMap, HashSet};
use std::fs::{self, FileType, Metadata};
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::State;
use tauri::async_runtime::spawn_blocking;

use crate::dropped::Dropped;

/// Looking for `.git` in each folder stops after this, so a slow drive still lists in good time.
const REPOSITORIES_WITHIN: Duration = Duration::from_millis(150);
const CLOSED: &str = "This picker is closed. Open it again.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PickKind {
    #[default]
    Files,
    Folder,
}

/// The picker the page has open, and what it was shown: the only paths it may pick.
#[derive(Default)]
pub struct Picker(Mutex<Shown>);

#[derive(Default)]
struct Shown {
    id: u64,
    open: bool,
    kind: PickKind,
    folders: HashMap<PathBuf, HashSet<PathBuf>>,
}

impl Picker {
    fn open(&self, kind: PickKind) -> u64 {
        let mut shown = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *shown = Shown {
            id: shown.id + 1,
            open: true,
            kind,
            folders: HashMap::new(),
        };
        shown.id
    }

    fn is_open(&self, id: u64) -> bool {
        let shown = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        shown.open && shown.id == id
    }

    /// Nothing is kept for a listing that arrives after its picker closed.
    fn remember(&self, id: u64, listing: &Listing) {
        let mut shown = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if shown.open && shown.id == id {
            let entries = listing.entries.iter().map(|e| e.path.clone()).collect();
            shown.folders.insert(listing.path.clone(), entries);
        }
    }

    /// Closes the picker when every path is one it showed; a refused pick leaves it open.
    fn finish(&self, id: u64, paths: &[PathBuf]) -> Result<PickKind, String> {
        let mut shown = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if !shown.open || shown.id != id {
            return Err(CLOSED.to_string());
        }
        let allowed = match shown.kind {
            PickKind::Folder => paths.len() == 1 && shown.folders.contains_key(&paths[0]),
            PickKind::Files => paths.iter().all(|path| {
                path.parent()
                    .and_then(|folder| shown.folders.get(folder))
                    .is_some_and(|entries| entries.contains(path))
            }),
        };
        if !allowed {
            return Err("Feresa takes only what its picker showed.".to_string());
        }
        let kind = shown.kind;
        shown.open = false;
        shown.folders.clear();
        Ok(kind)
    }

    fn close(&self, id: u64) {
        let mut shown = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if shown.id == id {
            shown.open = false;
            shown.folders.clear();
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Opened {
    id: u64,
    places: Vec<Place>,
    drives: Vec<PathBuf>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Place {
    kind: &'static str,
    path: PathBuf,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Listing {
    path: PathBuf,
    entries: Vec<Entry>,
    /// The file a typed path named, when it named a file and not a folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Entry {
    name: String,
    path: PathBuf,
    folder: bool,
    repository: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    modified_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
}

#[tauri::command]
pub async fn picker_open(picker: State<'_, Picker>, kind: PickKind) -> Result<Opened, String> {
    let id = picker.open(kind);
    let (places, drives) = spawn_blocking(|| (places(), drives()))
        .await
        .map_err(|err| format!("The picker could not open: {err}"))?;
    Ok(Opened { id, places, drives })
}

/// Lists a folder, or the folder of a file when `path` names a file.
#[tauri::command]
pub async fn picker_list(
    picker: State<'_, Picker>,
    id: u64,
    path: String,
) -> Result<Listing, String> {
    if !picker.is_open(id) {
        return Err(CLOSED.to_string());
    }
    let listing = spawn_blocking(move || list(&path))
        .await
        .map_err(|err| format!("The folder could not be read: {err}"))??;
    picker.remember(id, &listing);
    Ok(listing)
}

/// Picked files count as dropped, so the page reads them as it reads a drop.
#[tauri::command]
pub fn picker_finish(
    picker: State<'_, Picker>,
    dropped: State<'_, Dropped>,
    id: u64,
    paths: Vec<PathBuf>,
) -> Result<(), String> {
    if picker.finish(id, &paths)? == PickKind::Files {
        dropped.remember(&paths, Instant::now());
    }
    Ok(())
}

#[tauri::command]
pub fn picker_close(picker: State<'_, Picker>, id: u64) {
    picker.close(id);
}

/// A path as typed or pasted, made whole: quotes off, slashes turned, `..` resolved.
fn typed(text: &str) -> Result<PathBuf, String> {
    let text = text.trim().trim_matches('"').trim();
    let whole = || format!("Give the full path of a folder, not {text}.");
    let mut text_path = text.replace('/', "\\");
    // `D:` alone means the current folder on D, not the drive.
    if text_path.len() == 2 && text_path.ends_with(':') {
        text_path.push('\\');
    }
    let path = Path::new(&text_path);
    let known = matches!(
        path.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::UNC(..))
    );
    if !known || !path.is_absolute() {
        return Err(whole());
    }
    let path = std::path::absolute(path).map_err(|_| whole())?;
    // Collecting the parts drops a slash at the end, which would make a second name for one folder.
    Ok(path.components().collect())
}

fn list(text: &str) -> Result<Listing, String> {
    let path = typed(text)?;
    let failed = |err: std::io::Error| format!("{} could not be opened: {err}", path.display());
    let meta = fs::metadata(&path).map_err(failed)?;
    if meta.is_dir() {
        let entries = entries(&path, None).map_err(failed)?;
        return Ok(Listing {
            path,
            entries,
            file: None,
        });
    }
    let (Some(folder), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
    else {
        return Err(format!("{} is not a folder.", path.display()));
    };
    let entries = entries(folder, Some(name)).map_err(failed)?;
    let file = entries
        .iter()
        .find(|entry| same_name(&entry.name, name))
        .map(|entry| entry.path.clone());
    Ok(Listing {
        path: folder.to_path_buf(),
        entries,
        file,
    })
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// What a folder holds, without hidden files, except `asked` when that is one of them.
fn entries(folder: &Path, asked: Option<&str>) -> std::io::Result<Vec<Entry>> {
    let started = Instant::now();
    let mut found = Vec::new();
    for entry in fs::read_dir(folder)?.flatten() {
        // A name that is not valid text cannot be sent to the page.
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Ok(own) = entry.metadata() else { continue };
        if is_hidden(&own) && !asked.is_some_and(|asked| same_name(asked, &name)) {
            continue;
        }
        let path = entry.path();
        let Some(meta) = followed(&path, own.file_type(), own) else {
            continue;
        };
        let folder = meta.is_dir();
        found.push(Entry {
            name,
            folder,
            repository: folder
                && started.elapsed() < REPOSITORIES_WITHIN
                && path.join(".git").exists(),
            modified_ms: modified_ms(&meta),
            size: (!folder).then_some(meta.len()),
            path,
        });
    }
    Ok(found)
}

/// A link counts as what it points to; None when that is gone.
fn followed(path: &Path, kind: FileType, own: Metadata) -> Option<Metadata> {
    if kind.is_symlink() {
        fs::metadata(path).ok()
    } else {
        Some(own)
    }
}

fn is_hidden(meta: &Metadata) -> bool {
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;
    meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0
}

fn modified_ms(meta: &Metadata) -> Option<u64> {
    let since = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    u64::try_from(since.as_millis()).ok()
}

fn places() -> Vec<Place> {
    use windows_sys::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Profile,
        FOLDERID_Screenshots,
    };
    [
        ("home", &FOLDERID_Profile),
        ("desktop", &FOLDERID_Desktop),
        ("documents", &FOLDERID_Documents),
        ("downloads", &FOLDERID_Downloads),
        ("screenshots", &FOLDERID_Screenshots),
    ]
    .into_iter()
    .filter_map(|(kind, id)| Some((kind, known_folder(id)?)))
    .filter(|(_, path)| path.is_dir())
    .map(|(kind, path)| Place { kind, path })
    .collect()
}

/// Where Windows keeps a folder now, which can be OneDrive or another drive.
fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;

    let mut text: windows_sys::core::PWSTR = std::ptr::null_mut();
    // SAFETY: `id` and `text` outlive the call; a null token means the current user.
    let result = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut text) };
    let path = (result == 0 && !text.is_null()).then(|| {
        // SAFETY: on success `text` is a string that ends in a zero.
        let wide = unsafe {
            let len = (0..).take_while(|&i| *text.add(i) != 0).count();
            std::slice::from_raw_parts(text, len)
        };
        PathBuf::from(std::ffi::OsString::from_wide(wide))
    });
    // SAFETY: the shell allocated `text`, or left it null, which this takes too.
    unsafe { CoTaskMemFree(text.cast()) };
    path
}

fn drives() -> Vec<PathBuf> {
    // SAFETY: takes nothing and only reads the drive letters in use.
    let used = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
    drives_in(used)
}

fn drives_in(used: u32) -> Vec<PathBuf> {
    (b'A'..=b'Z')
        .enumerate()
        .filter(|(bit, _)| used & (1 << bit) != 0)
        .map(|(_, letter)| PathBuf::from(format!("{}:\\", char::from(letter))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(path: &Path) -> &str {
        path.to_str().unwrap()
    }

    fn names(listing: &Listing) -> Vec<&str> {
        let mut names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        names.sort_unstable();
        names
    }

    fn hide(path: &Path) {
        let done = std::process::Command::new("attrib")
            .arg("+h")
            .arg(path)
            .status()
            .unwrap();
        assert!(done.success());
    }

    #[test]
    fn lists_folders_and_files_and_marks_repositories() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("sona").join(".git")).unwrap();
        fs::create_dir(dir.path().join("plain")).unwrap();
        fs::write(dir.path().join("notes.txt"), b"12345").unwrap();

        let listing = list(text(dir.path())).unwrap();

        assert_eq!(names(&listing), ["notes.txt", "plain", "sona"]);
        let entry = |name: &str| listing.entries.iter().find(|e| e.name == name).unwrap();
        assert!(entry("sona").folder && entry("sona").repository);
        assert!(entry("plain").folder && !entry("plain").repository);
        assert_eq!(entry("notes.txt").size, Some(5));
        assert_eq!(entry("plain").size, None);
        assert!(entry("notes.txt").modified_ms.is_some());
        assert_eq!(listing.file, None);
    }

    #[test]
    fn hidden_files_are_left_out_and_dot_names_are_not() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".env.example"), b"").unwrap();
        fs::write(dir.path().join("desktop.ini"), b"").unwrap();
        hide(&dir.path().join("desktop.ini"));

        assert_eq!(names(&list(text(dir.path())).unwrap()), [".env.example"]);

        let asked = list(text(&dir.path().join("desktop.ini"))).unwrap();
        assert_eq!(asked.file, Some(dir.path().join("desktop.ini")));
    }

    #[test]
    fn a_typed_file_opens_its_folder_and_is_named_as_the_disk_names_it() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("Plan.txt"), b"").unwrap();
        let listing = list(&format!("\"{}\\plan.TXT\"", text(dir.path()))).unwrap();
        assert_eq!(listing.path, dir.path());
        assert_eq!(listing.file, Some(dir.path().join("Plan.txt")));
    }

    #[test]
    fn typed_paths_are_made_whole() {
        let whole = |path: &str| typed(path).map(|p| p.to_str().unwrap().to_string());
        assert_eq!(whole("D:").unwrap(), "D:\\");
        assert_eq!(whole(" d:/Repos/Apps/ ").unwrap(), "d:\\Repos\\Apps");
        assert_eq!(whole(r"D:\Repos\Apps\..\Tools").unwrap(), r"D:\Repos\Tools");
        assert_eq!(whole(r"\\nas\share\media").unwrap(), r"\\nas\share\media");
        for not_whole in [
            "",
            "Sona",
            r"\Repos",
            "D:Repos",
            r"\\.\PhysicalDrive0",
            "é:",
        ] {
            assert!(whole(not_whole).is_err(), "{not_whole}");
        }
    }

    #[test]
    fn a_folder_that_is_gone_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("gone");
        let error = list(text(&gone)).unwrap_err();
        assert!(
            error.starts_with(&format!("{} could not be opened", gone.display())),
            "{error}"
        );
    }

    #[test]
    fn only_what_was_shown_can_be_picked() {
        let dir = tempfile::tempdir().unwrap();
        let (seen, inner) = (dir.path().join("seen.txt"), dir.path().join("inner"));
        fs::write(&seen, b"").unwrap();
        fs::create_dir(&inner).unwrap();
        fs::write(inner.join("unseen.txt"), b"").unwrap();
        let picker = Picker::default();
        let id = picker.open(PickKind::Files);
        picker.remember(id, &list(text(dir.path())).unwrap());

        assert!(picker.finish(id, &[inner.join("unseen.txt")]).is_err());
        assert!(
            picker
                .finish(id, &[seen.clone(), PathBuf::from(r"C:\Windows\win.ini")])
                .is_err()
        );
        assert!(
            picker
                .finish(id, &[dir.path().join(r"inner\..\seen.txt")])
                .is_err()
        );
        assert_eq!(
            picker.finish(id, &[seen.clone(), inner]),
            Ok(PickKind::Files)
        );
        assert!(picker.finish(id, &[seen]).is_err(), "a pick closes it");
    }

    #[test]
    fn a_folder_picker_gives_one_folder_it_opened() {
        let dir = tempfile::tempdir().unwrap();
        let inner = dir.path().join("inner");
        fs::create_dir(&inner).unwrap();
        let picker = Picker::default();
        let id = picker.open(PickKind::Folder);
        picker.remember(id, &list(text(dir.path())).unwrap());

        assert!(picker.finish(id, std::slice::from_ref(&inner)).is_err());
        assert!(picker.finish(id, &[]).is_err());
        assert_eq!(
            picker.finish(id, &[dir.path().to_path_buf()]),
            Ok(PickKind::Folder)
        );
    }

    #[test]
    fn a_closed_or_replaced_picker_gives_nothing() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.txt"), b"").unwrap();
        let listing = list(text(dir.path())).unwrap();
        let file = [dir.path().join("a.txt")];
        let picker = Picker::default();

        let first = picker.open(PickKind::Files);
        picker.remember(first, &listing);
        let second = picker.open(PickKind::Files);
        assert!(picker.finish(first, &file).is_err());
        assert!(
            picker.finish(second, &file).is_err(),
            "nothing carries over"
        );

        picker.close(first);
        assert!(picker.is_open(second), "an old picker closes only itself");
        picker.close(second);
        picker.remember(second, &listing);
        assert!(picker.finish(second, &file).is_err());
    }

    #[test]
    fn drive_letters_come_from_the_bits_in_use() {
        assert_eq!(
            drives_in(0b1_1100),
            [r"C:\", r"D:\", r"E:\"].map(PathBuf::from)
        );
        assert!(!drives().is_empty());
    }

    #[test]
    fn home_is_among_the_places() {
        assert!(places().iter().any(|p| p.kind == "home" && p.path.is_dir()));
    }
}
