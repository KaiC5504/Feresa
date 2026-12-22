use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, Metadata};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::State;
use tauri::async_runtime::spawn_blocking;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_RECALL_ON_OPEN,
};

use crate::dropped::Dropped;

/// No more folders are asked for a `.git` after this, so a slow drive still lists in good time.
const REPOSITORIES_WITHIN: Duration = Duration::from_millis(150);
/// A place that has not answered by then, such as one on a sleeping network drive, is shown unasked.
const PLACES_WITHIN: Duration = Duration::from_millis(100);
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
    spellings: Spellings,
}

/// How this picker writes the names the disk cannot be asked for: a network share, and a folder whose
/// parent may not be listed. The first spelling seen stands for all.
#[derive(Clone, Default)]
struct Spellings(Arc<Mutex<HashMap<String, PathBuf>>>);

impl Spellings {
    fn settle(&self, path: PathBuf) -> PathBuf {
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let key = path.to_string_lossy().to_lowercase();
        known.entry(key).or_insert(path).clone()
    }
}

impl Picker {
    fn open(&self, kind: PickKind) -> u64 {
        let mut shown = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *shown = Shown {
            id: shown.id + 1,
            open: true,
            kind,
            ..Shown::default()
        };
        shown.id
    }

    /// The spellings of the picker `id`, while it is open.
    fn spellings(&self, id: u64) -> Option<Spellings> {
        let shown = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        (shown.open && shown.id == id).then(|| shown.spellings.clone())
    }

    /// Adds to what a folder showed before: a file ticked then may be missing now, and still holds.
    /// Nothing is kept for a listing that arrives after its picker closed.
    fn remember(&self, id: u64, listing: &Listing) {
        let mut shown = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if shown.open && shown.id == id {
            let entries = shown.folders.entry(listing.path.clone()).or_default();
            entries.extend(listing.entries.iter().map(|e| e.path.clone()));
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
    let spellings = picker.spellings(id).ok_or(CLOSED)?;
    let listing = spawn_blocking(move || list(&path, &spellings))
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
    let mut text_path = without_verbatim(&text.replace('/', "\\"));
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

/// `\\?\D:\x` and `\\?\UNC\nas\share` as people write them; the core keeps a project on a network
/// drive, or with a very long path, in that form.
fn without_verbatim(path: &str) -> String {
    match path.strip_prefix(r"\\?\") {
        Some(rest) => match rest.strip_prefix(r"UNC\") {
            Some(share) => format!(r"\\{share}"),
            None => rest.to_string(),
        },
        None => path.to_string(),
    }
}

/// Without this Windows can put up its own box about an empty card reader or disc drive.
pub fn without_error_boxes<T>(work: impl FnOnce() -> T) -> T {
    use windows_sys::Win32::System::Diagnostics::Debug::{
        SEM_FAILCRITICALERRORS, SetThreadErrorMode,
    };
    let mut before = 0;
    // SAFETY: `before` outlives the call, and the mode is this thread's alone.
    unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, &mut before) };
    let done = work();
    // SAFETY: puts back the mode read above; a null pointer asks for nothing.
    unsafe { SetThreadErrorMode(before, std::ptr::null_mut()) };
    done
}

/// `path` with the capitals and the long names the disk itself uses. The page tells files apart by
/// their path, so one file must not come to it under two.
fn as_on_disk(path: &Path, spellings: &Spellings) -> PathBuf {
    let mut whole = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(name) => {
                let asked = whole.join(name);
                whole = match name_on_disk(&asked, name) {
                    Some(own) => whole.join(own),
                    None => spellings.settle(asked),
                };
            }
            Component::Prefix(prefix) => match prefix.kind() {
                Prefix::Disk(letter) => {
                    whole.push(format!("{}:", char::from(letter.to_ascii_uppercase())));
                }
                _ => whole = spellings.settle(PathBuf::from(prefix.as_os_str())),
            },
            _ => whole.push(part),
        }
    }
    whole
}

fn name_on_disk(path: &Path, asked: &OsStr) -> Option<OsString> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{
        FindClose, FindFirstFileW, FindNextFileW, WIN32_FIND_DATAW,
    };

    // Without the prefix Windows refuses a path longer than 260 characters.
    let text = path.to_str()?;
    let verbatim = match text.strip_prefix(r"\\") {
        Some(share) => format!(r"\\?\UNC\{share}"),
        None => format!(r"\\?\{text}"),
    };
    let wide: Vec<u16> = verbatim.encode_utf16().chain([0]).collect();
    // SAFETY: plain numbers, for which all zeros is a value.
    let mut found: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
    // SAFETY: `wide` ends in a zero, and both outlive the call.
    let search = unsafe { FindFirstFileW(wide.as_ptr(), &mut found) };
    if search == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut first = None;
    loop {
        let len = found.cFileName.iter().take_while(|&&c| c != 0).count();
        let name = OsString::from_wide(&found.cFileName[..len]);
        // A folder can tell capitals apart, as WSL's do, and then holds both.
        let exact = name == asked;
        if exact || first.is_none() {
            first = Some(name);
        }
        // SAFETY: `search` is open, and `found` outlives the call.
        if exact || unsafe { FindNextFileW(search, &mut found) } == 0 {
            break;
        }
    }
    // SAFETY: opened above, and closed once.
    unsafe { FindClose(search) };
    // Windows drops a dot or space at the end when it opens a path; a short name still works.
    first.filter(|name| !name.to_string_lossy().ends_with(['.', ' ']))
}

fn list(text: &str, spellings: &Spellings) -> Result<Listing, String> {
    without_error_boxes(|| list_folder_of(typed(text)?, spellings))
}

fn list_folder_of(path: PathBuf, spellings: &Spellings) -> Result<Listing, String> {
    let failed = |err: std::io::Error| format!("{} could not be opened: {err}", path.display());
    let meta = fs::metadata(&path).map_err(failed)?;
    let path = as_on_disk(&path, spellings);
    let failed = |err: std::io::Error| format!("{} could not be opened: {err}", path.display());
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
        .find(|entry| entry.name == name)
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
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        // A name that is not valid text cannot be sent to the page.
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        // Windows drops a dot or space at the end when it opens a file, and would open another one.
        if name.ends_with(['.', ' ']) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if has(&meta, FILE_ATTRIBUTE_HIDDEN) && !asked.is_some_and(|asked| same_name(asked, &name))
        {
            continue;
        }
        let path = entry.path();
        // A link says itself whether it leads to a folder; asking its target can wait on a network.
        let link = meta.file_type().is_symlink();
        let folder = has(&meta, FILE_ATTRIBUTE_DIRECTORY);
        found.push(Entry {
            name,
            folder,
            repository: folder
                && !link
                && !has(&meta, FILE_ATTRIBUTE_RECALL_ON_OPEN)
                && started.elapsed() < REPOSITORIES_WITHIN
                && path.join(".git").exists(),
            modified_ms: modified_ms(&meta),
            size: (!folder && !link).then_some(meta.len()),
            path,
        });
    }
    Ok(found)
}

fn has(meta: &Metadata, attribute: u32) -> bool {
    meta.file_attributes() & attribute != 0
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
    let known = [
        ("home", &FOLDERID_Profile),
        ("desktop", &FOLDERID_Desktop),
        ("documents", &FOLDERID_Documents),
        ("downloads", &FOLDERID_Downloads),
        ("screenshots", &FOLDERID_Screenshots),
    ]
    .into_iter()
    .filter_map(|(kind, id)| {
        Some(Place {
            kind,
            path: known_folder(id)?,
        })
    })
    .collect();
    still_there(known, PLACES_WITHIN, Path::is_dir)
}

/// Leaves out the places `there` says are gone within `limit`, asking them all at once.
fn still_there(places: Vec<Place>, limit: Duration, there: fn(&Path) -> bool) -> Vec<Place> {
    let (tell, told) = mpsc::channel();
    for (index, place) in places.iter().enumerate() {
        let (tell, path) = (tell.clone(), place.path.clone());
        std::thread::spawn(move || tell.send((index, there(&path))));
    }
    drop(tell);
    let until = Instant::now() + limit;
    let mut gone = HashSet::new();
    while let Ok((index, there)) =
        told.recv_timeout(until.saturating_duration_since(Instant::now()))
    {
        if !there {
            gone.insert(index);
        }
    }
    places
        .into_iter()
        .enumerate()
        .filter(|(index, _)| !gone.contains(index))
        .map(|(_, place)| place)
        .collect()
}

/// Where Windows keeps a folder now, which can be OneDrive or another drive.
pub fn known_folder(id: &windows_sys::core::GUID) -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath};

    let mut text: windows_sys::core::PWSTR = std::ptr::null_mut();
    // SAFETY: `id` and `text` outlive the call; a null token means the current user.
    let result = unsafe {
        SHGetKnownFolderPath(
            id,
            KF_FLAG_DONT_VERIFY as u32,
            std::ptr::null_mut(),
            &mut text,
        )
    };
    let path = (result == 0 && !text.is_null()).then(|| {
        // SAFETY: on success `text` is a string that ends in a zero.
        let wide = unsafe {
            let len = (0..).take_while(|&i| *text.add(i) != 0).count();
            std::slice::from_raw_parts(text, len)
        };
        PathBuf::from(OsString::from_wide(wide))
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

    /// Windows can give the temp folder by its short name, which no listing answers with.
    fn temp() -> tempfile::TempDir {
        tempfile::tempdir_in(as_on_disk(&std::env::temp_dir(), &Spellings::default())).unwrap()
    }

    fn list(text: &str) -> Result<Listing, String> {
        super::list(text, &Spellings::default())
    }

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
        let dir = temp();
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
        let dir = temp();
        fs::write(dir.path().join(".env.example"), b"").unwrap();
        fs::write(dir.path().join("desktop.ini"), b"").unwrap();
        hide(&dir.path().join("desktop.ini"));

        assert_eq!(names(&list(text(dir.path())).unwrap()), [".env.example"]);

        let asked = list(text(&dir.path().join("desktop.ini"))).unwrap();
        assert_eq!(asked.file, Some(dir.path().join("desktop.ini")));
    }

    #[test]
    fn a_typed_file_opens_its_folder_and_is_named_as_the_disk_names_it() {
        let dir = temp();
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
        assert_eq!(whole(r"\\?\D:\Repos").unwrap(), r"D:\Repos");
        assert_eq!(
            whole(r"\\?\UNC\nas\share\media").unwrap(),
            r"\\nas\share\media"
        );
        for not_whole in [
            r"\\?\Volume{1}\x",
            r"\\?\GLOBALROOT\x",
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
    fn a_folder_typed_in_other_capitals_is_the_same_folder() {
        let dir = temp();
        let inner = dir.path().join("Repos").join("Sona");
        fs::create_dir_all(&inner).unwrap();
        fs::write(inner.join("Plan.txt"), b"").unwrap();
        let other = text(&inner).to_lowercase();

        let listing = list(&other).unwrap();
        assert_eq!(listing.path.as_os_str(), inner.as_os_str());
        assert_eq!(listing, list(text(&inner)).unwrap());

        let listing = list(&format!(r"{other}\PLAN.TXT")).unwrap();
        assert_eq!(listing.path.as_os_str(), inner.as_os_str());
        assert_eq!(listing.file, Some(inner.join("Plan.txt")));
    }

    #[test]
    fn a_very_long_path_keeps_the_disks_capitals_too() {
        let dir = temp();
        let long = (0..6).fold(dir.path().to_path_buf(), |at, _| at.join("Long".repeat(15)));
        fs::create_dir_all(&long).unwrap();
        assert!(long.as_os_str().len() > 260);
        let listing = list(&text(&long).to_lowercase()).unwrap();
        assert_eq!(listing.path.as_os_str(), long.as_os_str());
    }

    #[test]
    fn a_name_that_cannot_be_looked_up_keeps_its_first_spelling() {
        let picker = Picker::default();
        let id = picker.open(PickKind::Files);
        let spelled = |path: &str| {
            let spellings = picker.spellings(id).unwrap();
            as_on_disk(Path::new(path), &spellings).into_os_string()
        };
        // Nothing answers at these, so no name in them can be looked up.
        assert_eq!(
            spelled(r"\\127.0.0.1\No-Share\Films"),
            r"\\127.0.0.1\No-Share\Films"
        );
        assert_eq!(
            spelled(r"\\127.0.0.1\no-share\films\New"),
            r"\\127.0.0.1\No-Share\Films\New"
        );
        assert_eq!(
            spelled(r"\\127.0.0.1\other\Films"),
            r"\\127.0.0.1\other\Films"
        );
    }

    #[test]
    fn a_name_windows_cannot_open_whole_is_not_put_in_its_place() {
        let dir = temp();
        let whole = format!(r"\\?\{}\Dotted folder name.", text(dir.path()));
        fs::create_dir(&whole).unwrap();
        assert_eq!(
            name_on_disk(&dir.path().join("Dotted folder name."), OsStr::new("x")),
            None
        );
        fs::remove_dir(&whole).unwrap();
    }

    #[test]
    fn a_folder_that_is_gone_says_so() {
        let dir = temp();
        let gone = dir.path().join("gone");
        let error = list(text(&gone)).unwrap_err();
        assert!(
            error.starts_with(&format!("{} could not be opened", gone.display())),
            "{error}"
        );
    }

    #[test]
    fn only_what_was_shown_can_be_picked() {
        let dir = temp();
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
    fn a_ticked_file_missing_from_a_later_listing_still_holds() {
        let dir = temp();
        let (hidden, plain) = (dir.path().join("hidden.ini"), dir.path().join("plain.txt"));
        fs::write(&hidden, b"").unwrap();
        fs::write(&plain, b"").unwrap();
        hide(&hidden);
        let picker = Picker::default();
        let id = picker.open(PickKind::Files);
        picker.remember(id, &list(text(&hidden)).unwrap());
        fs::remove_file(&plain).unwrap();
        picker.remember(id, &list(text(dir.path())).unwrap());

        assert_eq!(picker.finish(id, &[hidden, plain]), Ok(PickKind::Files));
    }

    #[test]
    fn a_link_to_a_folder_lists_as_one_even_when_its_target_is_gone() {
        let dir = temp();
        let (target, link) = (dir.path().join("target"), dir.path().join("link"));
        fs::create_dir(&target).unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J", text(&link), text(&target)])
            .output()
            .unwrap();
        assert!(made.status.success());
        fs::remove_dir(&target).unwrap();

        let listing = list(text(dir.path())).unwrap();
        assert_eq!(names(&listing), ["link"]);
        assert!(listing.entries[0].folder);
        assert!(
            list(text(&link))
                .unwrap_err()
                .contains("could not be opened")
        );
    }

    #[test]
    fn a_name_windows_would_open_as_another_is_left_out() {
        let dir = temp();
        fs::write(dir.path().join("foo"), b"").unwrap();
        fs::write(format!(r"\\?\{}\foo.", text(dir.path())), b"").unwrap();
        assert_eq!(names(&list(text(dir.path())).unwrap()), ["foo"]);
        fs::remove_file(format!(r"\\?\{}\foo.", text(dir.path()))).unwrap();
    }

    #[test]
    fn a_place_that_is_gone_is_left_out_and_a_slow_one_is_not_waited_for() {
        let place = |path: &str| Place {
            kind: "home",
            path: PathBuf::from(path),
        };
        let there = |path: &Path| {
            if path == Path::new("slow") {
                std::thread::sleep(Duration::from_secs(5));
            }
            path != Path::new("gone")
        };
        let started = Instant::now();
        let left = still_there(
            vec![place("slow"), place("gone"), place("here")],
            Duration::from_millis(300),
            there,
        );
        assert_eq!(left, [place("slow"), place("here")]);
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn a_folder_picker_gives_one_folder_it_opened() {
        let dir = temp();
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
        let dir = temp();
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
        assert!(
            picker.spellings(second).is_some(),
            "an old picker closes only itself"
        );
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
