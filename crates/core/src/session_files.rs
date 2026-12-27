//! The files of the folder a session works in, as the owner opens and edits them in a tab.

mod text;

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use feresa_protocol::{FileContent, FileRead, FolderEntry, FolderListing, RpcError};
use ignore::WalkBuilder;
use sha2::{Digest, Sha256};

use self::text::Decoded;
use crate::paths::{loses_an_end, plain};
use crate::router::{bad_request, conflict, internal, not_found, unavailable};

/// The most rows of one folder; a folder this full is nobody's to read through.
const MAX_ENTRIES: usize = 5_000;
/// The most a file may hold to be opened as text, or as a picture.
const MAX_BYTES: u64 = 10 * 1024 * 1024;

/// What Run is offered for, as in the window's `files/names.ts`.
const RUNS: [&str; 4] = ["cmd", "bat", "ps1", "exe"];

/// Windows starts no program with a longer path, whatever the PC allows for files.
const LONGEST_RUN: usize = 259;

const OUTSIDE: &str = "That file is not in this session's folder.";
const GONE: &str = "That file is no longer there.";

/// `path` as the session's folder names it, and where it is. It need not exist, but what of it
/// does must lie in `root` once every link on the way is followed.
fn place(root: &Path, path: &str) -> Result<(String, PathBuf), RpcError> {
    let outside = || bad_request(OUTSIDE);
    // Not simplified before they are compared: a long path or a name such as `aux` never is.
    let root = fs::canonicalize(root).map_err(|_| {
        unavailable("This session's folder is missing. It may have been moved or deleted.")
    })?;
    let given = Path::new(path);
    // Only asking Windows about a path on a server sends the owner's sign-in there.
    let on_server = path.len() > 1 && path.chars().take(2).all(|c| matches!(c, '/' | '\\'));
    let absolute = given.is_absolute();
    let plain = given.components().all(|part| match part {
        // A colon names a stream inside a file, or a drive.
        Component::Normal(name) => !name.to_string_lossy().contains(':'),
        Component::CurDir => true,
        _ => absolute,
    });
    if on_server || !plain {
        return Err(outside());
    }
    let full = to_the_letter(&root, given);
    let (mut there, mut missing) = (full.as_path(), Vec::new());
    let there = loop {
        match fs::canonicalize(there) {
            Ok(found) => break found,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                // Writing through a link that leads nowhere makes a file wherever it points.
                if fs::symlink_metadata(there).is_ok_and(|found| found.is_symlink()) {
                    return Err(bad_request(
                        "That is a link to something that is not there.",
                    ));
                }
                missing.push(there.file_name().ok_or_else(outside)?.to_owned());
                there = there.parent().ok_or_else(outside)?;
            }
            Err(err) => return Err(unreadable(err)),
        }
    };
    let full = missing
        .iter()
        .rev()
        .fold(there, |path, name| path.join(name));
    let inside = full.strip_prefix(&root).map_err(|_| outside())?;
    let name = inside.to_str().ok_or_else(outside)?.replace('\\', "/");
    Ok((name, dunce::simplified(&full).to_owned()))
}

/// `given` from `root`, which starts with `\\?\`, as every path here then does: without it Windows
/// drops a dot or a space at the end of a name, and `it./a.txt` is the file of `it`.
#[cfg(windows)]
fn to_the_letter(root: &Path, given: &Path) -> PathBuf {
    let mut full = root.to_owned();
    for part in given.components() {
        match part {
            Component::Prefix(drive) => {
                full = PathBuf::from(format!(r"\\?\{}", drive.as_os_str().display()));
            }
            // Windows looks for a `..` itself in such a path.
            Component::ParentDir => {
                full.pop();
            }
            Component::CurDir => {}
            Component::RootDir | Component::Normal(_) => full.push(part),
        }
    }
    full
}

#[cfg(not(windows))]
fn to_the_letter(root: &Path, given: &Path) -> PathBuf {
    root.join(given)
}

fn unreadable(err: io::Error) -> RpcError {
    match err.kind() {
        io::ErrorKind::NotFound => not_found(GONE),
        io::ErrorKind::PermissionDenied => {
            bad_request("The file is protected, or another program holds it.")
        }
        _ => bad_request(format!("The file could not be read: {err}.")),
    }
}

pub(crate) fn folder(root: &Path, folder: &str) -> Result<FolderListing, RpcError> {
    let (_, dir) = place(root, folder)?;
    // What is listed has its path from this one, and is looked up by it.
    let dir = fs::canonicalize(dir).map_err(unreadable)?;
    let kept: Vec<_> = WalkBuilder::new(&dir)
        .max_depth(Some(1))
        .hidden(false)
        .ignore(false)
        .build()
        .flatten()
        .map(|entry| entry.file_name().to_owned())
        .collect();
    let kept: std::collections::HashSet<_> = kept.into_iter().collect();
    let mut entries: Vec<FolderEntry> = fs::read_dir(&dir)
        .map_err(unreadable)?
        .flatten()
        .filter(|entry| entry.file_name() != ".git")
        .map(|entry| FolderEntry {
            name: entry.file_name().to_string_lossy().into_owned(),
            folder: fs::metadata(entry.path()).is_ok_and(|found| found.is_dir()),
            ignored: !kept.contains(&entry.file_name()),
        })
        .collect();
    entries.sort_by_cached_key(|entry| (!entry.folder, entry.name.to_lowercase()));
    let more = entries.len().saturating_sub(MAX_ENTRIES);
    entries.truncate(MAX_ENTRIES);
    Ok(FolderListing {
        entries,
        more: u32::try_from(more).unwrap_or(u32::MAX),
    })
}

/// Whether a link to `path` leads to something in `root`.
pub(crate) fn exists(root: &Path, path: &str) -> bool {
    let inside = Path::new(path)
        .components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
    let Ok(root) = fs::canonicalize(root) else {
        return false;
    };
    inside
        && as_linked(path)
            .iter()
            .any(|path| to_the_letter(&root, Path::new(path)).exists())
}

/// `path` itself, then without the dot of its sentence, which a link in a chat can have at the end.
fn as_linked(path: &str) -> [&str; 2] {
    [path, path.trim_end_matches(['.', ' '])]
}

/// The path of a file that is there, from the session's folder.
pub(crate) fn named(root: &Path, path: &str) -> Result<String, RpcError> {
    for path in as_linked(path) {
        let (name, full) = place(root, path)?;
        if full.is_file() {
            return Ok(name);
        }
    }
    Err(not_found("There is no such file in this session's folder."))
}

/// Where a file is that can be run.
pub(crate) fn program(root: &Path, path: &str) -> Result<PathBuf, RpcError> {
    let (_, full) = place(root, path)?;
    if loses_an_end(&full) {
        return Err(bad_request(
            "Windows starts nothing from a folder whose name ends in a dot or a space.",
        ));
    }
    if !full.is_file() {
        return Err(not_found(GONE));
    }
    let runs = full
        .extension()
        .is_some_and(|kind| RUNS.iter().any(|one| kind.eq_ignore_ascii_case(one)));
    if !runs {
        return Err(bad_request(
            "Only .cmd, .bat, .ps1 and .exe files can be run.",
        ));
    }
    let full = plain(full);
    let script = full
        .extension()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("ps1"));
    let length = full.to_string_lossy().encode_utf16().count();
    if !script && length > LONGEST_RUN {
        return Err(bad_request(format!(
            "Its path has {length} characters, and Windows starts nothing over {LONGEST_RUN}."
        )));
    }
    Ok(full)
}

fn version_of(bytes: &[u8]) -> String {
    let hash = Sha256::digest(bytes);
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn read(root: &Path, path: &str, known: Option<&str>) -> Result<FileRead, RpcError> {
    let (_, full) = place(root, path)?;
    let size = fs::metadata(&full).map_err(unreadable)?;
    if size.is_dir() {
        return Err(bad_request("That is a folder."));
    }
    if size.len() > MAX_BYTES {
        let bytes = size.len();
        return Ok(FileRead {
            version: format!("{bytes} bytes"),
            content: FileContent::TooBig { bytes },
        });
    }
    let bytes = fs::read(&full).map_err(unreadable)?;
    let version = version_of(&bytes);
    let content = if known == Some(version.as_str()) {
        FileContent::Same
    } else if let Some(Decoded { text, .. }) = Decoded::of(&bytes) {
        FileContent::Text {
            text: text::plain_ends(&text),
        }
    } else if let Some(media_type) = picture(&bytes) {
        FileContent::Image {
            media_type: media_type.into(),
            data_base64: STANDARD.encode(&bytes),
        }
    } else {
        FileContent::Other
    };
    Ok(FileRead { version, content })
}

/// Only the kinds the window can show.
fn picture(bytes: &[u8]) -> Option<&'static str> {
    use image::ImageFormat::{Avif, Bmp, Gif, Ico, Jpeg, Png, WebP};
    let format = image::guess_format(bytes).ok()?;
    matches!(format, Avif | Bmp | Gif | Ico | Jpeg | Png | WebP).then(|| format.to_mime_type())
}

/// Writes `text` over the file at `version`, or anew where there is none, and answers the new
/// version. The file is written in place, so it keeps its permissions and links.
pub(crate) fn write(
    root: &Path,
    path: &str,
    text: &str,
    version: Option<&str>,
) -> Result<String, RpcError> {
    let (_, full) = place(root, path)?;
    let before = match fs::read(&full) {
        Ok(bytes) => Some(bytes),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(unreadable(err)),
    };
    if before.as_deref().map(version_of).as_deref() != version {
        return Err(conflict("The file changed since it was opened."));
    }
    let bytes = match &before {
        Some(before) => Decoded::of(before)
            .ok_or_else(|| bad_request("That file is not text."))?
            .with(text)
            .map_err(bad_request)?,
        None => text.as_bytes().to_vec(),
    };
    if let (None, Some(folder)) = (&before, full.parent()) {
        fs::create_dir_all(folder).map_err(unwritable)?;
    }
    fs::write(&full, &bytes).map_err(unwritable)?;
    Ok(version_of(&bytes))
}

fn unwritable(err: io::Error) -> RpcError {
    match err.kind() {
        io::ErrorKind::PermissionDenied => {
            bad_request("The file is read-only, or another program holds it.")
        }
        io::ErrorKind::StorageFull => bad_request("The drive is full."),
        _ => internal(err.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn a_folder_with_a_dot_at_its_end_runs_nothing_of_the_one_without() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        for name in ["it", "it."] {
            fs::create_dir(root.join(name)).unwrap();
            fs::write(root.join(name).join("it.cmd"), "").unwrap();
        }
        let shown = dunce::simplified(&root);
        assert!(program(shown, "it/it.cmd").is_ok());
        let refused = program(shown, "it./it.cmd").unwrap_err();
        assert!(refused.message.contains("a dot"), "{}", refused.message);
        assert!(program(&root.join("it."), "it.cmd").is_err());
        // Not every program deletes such a folder by its short name.
        fs::remove_dir_all(root.join("it.")).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_file_in_a_folder_with_a_dot_at_its_end_is_the_one_opened() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        for name in ["it", "it."] {
            fs::create_dir(root.join(name)).unwrap();
            fs::write(root.join(name).join("a.txt"), name).unwrap();
        }
        fs::write(root.join("it").join("other.txt"), "").unwrap();
        let shown = dunce::simplified(&root);
        let text = |path: &str| match read(shown, path, None).unwrap().content {
            FileContent::Text { text } => text,
            _ => panic!("{path} is not text"),
        };
        let absolute = format!(r"{}\x\..\it.\a.txt", shown.display());
        for path in ["it./a.txt", r"it.\a.txt", "./it./a.txt", &absolute] {
            assert_eq!(text(path), "it.", "{path}");
            assert_eq!(named(shown, path).unwrap(), "it./a.txt", "{path}");
        }
        assert_eq!(text("it/a.txt"), "it");
        assert_eq!(folder(shown, "it.").unwrap().entries.len(), 1);
        assert!(read(shown, "it./other.txt", None).is_err());

        let known = read(shown, "it./a.txt", None).unwrap().version;
        write(shown, "it./a.txt", "new", Some(&known)).unwrap();
        write(shown, "it./made.txt", "made", None).unwrap();
        assert_eq!(text("it./a.txt"), "new");
        assert_eq!(text("it/a.txt"), "it");
        assert!(!root.join("it").join("made.txt").exists());
        // Not every program deletes such a folder by its short name.
        fs::remove_dir_all(root.join("it.")).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_name_with_a_dot_at_its_end_is_not_taken_for_the_one_without() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let shown = dunce::simplified(&root);
        fs::create_dir(root.join("alone.")).unwrap();
        fs::write(root.join("alone.").join("a.txt"), "").unwrap();
        fs::create_dir(root.join("both")).unwrap();
        fs::write(root.join("both."), "").unwrap();
        let listed: Vec<_> = folder(shown, "")
            .unwrap()
            .entries
            .into_iter()
            .map(|entry| (entry.name, entry.folder))
            .collect();
        let there = [("alone.", true), ("both", true), ("both.", false)];
        assert_eq!(listed, there.map(|(name, folder)| (name.into(), folder)));
        assert!(exists(shown, "alone./a.txt"));
        // Not every program deletes these by their short names.
        fs::remove_dir_all(root.join("alone.")).unwrap();
        fs::remove_file(root.join("both.")).unwrap();
    }

    #[test]
    fn a_link_with_the_dot_of_its_sentence_finds_the_file() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.ts"), "").unwrap();
        assert_eq!(named(dir.path(), "a.ts.").unwrap(), "a.ts");
        assert!(named(dir.path(), "b.ts.").is_err());
        assert!(exists(dir.path(), "a.ts."));
        assert!(!exists(dir.path(), "b.ts."));
        assert!(!exists(dir.path(), "../a.ts"));
    }
}
