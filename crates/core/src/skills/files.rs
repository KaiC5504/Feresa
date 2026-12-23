//! A skill's files, read whole, and the fingerprint that stands for exactly those files.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

const MAX_FILES: usize = 400;
const MAX_BYTES: usize = 20 * 1024 * 1024;
/// A git clone's own data, and what Python writes beside a script it ran. Neither is ever copied,
/// installed or part of the fingerprint.
const LEFT_OUT: [&str; 2] = [".git", "__pycache__"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SkillFileData {
    /// With `/` between folders.
    pub path: String,
    pub data: Vec<u8>,
}

/// Every file of the skill in `root`, by path, or why it cannot be shown in full.
pub(super) fn read(root: &Path) -> Result<Vec<SkillFileData>, String> {
    let meta = fs::symlink_metadata(root).map_err(|err| cannot_read(root, &err))?;
    if !meta.is_dir() {
        return Err(format!("{} is not a folder.", root.display()));
    }
    let mut files = Vec::new();
    let mut left = MAX_BYTES;
    let mut folders = vec![(root.to_path_buf(), String::new())];
    while let Some((folder, prefix)) = folders.pop() {
        let entries = fs::read_dir(&folder).map_err(|err| cannot_read(&folder, &err))?;
        for entry in entries {
            let entry = entry.map_err(|err| cannot_read(&folder, &err))?;
            let full = entry.path();
            let name = entry
                .file_name()
                .into_string()
                .ok()
                .filter(|name| !name.contains(char::is_control))
                .ok_or_else(|| format!("{} has a name that cannot be shown.", full.display()))?;
            let path = format!("{prefix}{name}");
            let kind = entry.file_type().map_err(|err| cannot_read(&full, &err))?;
            if kind.is_symlink() {
                return Err(format!(
                    "{path} is a link to somewhere else. A skill may hold only files of its own."
                ));
            }
            if kind.is_dir() {
                if !LEFT_OUT.iter().any(|out| name.eq_ignore_ascii_case(out)) {
                    folders.push((full, format!("{path}/")));
                }
                continue;
            }
            let size = entry.metadata().map_err(|err| cannot_read(&full, &err))?;
            if files.len() == MAX_FILES || size.len() > left as u64 {
                return Err(format!(
                    "The skill is too big to review: at most {MAX_FILES} files and {} MB.",
                    MAX_BYTES / 1024 / 1024
                ));
            }
            let data = fs::read(&full).map_err(|err| cannot_read(&full, &err))?;
            left = left.saturating_sub(data.len());
            files.push(SkillFileData { path, data });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

fn cannot_read(path: &Path, err: &io::Error) -> String {
    format!("Cannot read {}: {err}.", path.display())
}

/// The lock's `guard.py` and `pin.ps1` compute the same. Line ends count as one kind, since git
/// may change them when a project's skill is checked out elsewhere.
pub(super) fn fingerprint(files: &[SkillFileData]) -> String {
    let mut lines: Vec<String> = files
        .iter()
        .map(|file| {
            let content = hex(&Sha256::digest(unix_lines(&file.data)));
            hex(&Sha256::digest(format!("{}\0{content}", file.path)))
        })
        .collect();
    lines.sort_unstable();
    hex(&Sha256::digest(lines.join("\n")))
}

pub(super) fn unix_lines(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut bytes = data.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        if byte != b'\r' || bytes.peek() != Some(&b'\n') {
            out.push(byte);
        }
    }
    out
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Writes the files under `root`, each name with `suffix` after it.
pub(super) fn write(root: &Path, files: &[SkillFileData], suffix: &str) -> io::Result<()> {
    fs::create_dir_all(root)?;
    for file in files {
        let path = root.join(format!("{}{suffix}", file.path));
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::write(path, &file.data)?;
    }
    Ok(())
}

/// Fine when the folder is not there; a link is removed, not what it leads to.
pub(super) fn remove(folder: &Path) -> io::Result<()> {
    match fs::remove_dir_all(folder) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// Puts the files at `target`. What was there is kept in `backup`, and is back in place when the
/// new files cannot be put there.
pub(super) fn install(
    files: &[SkillFileData],
    target: &Path,
    id: &str,
    backup: &Path,
) -> io::Result<()> {
    let skills = target.parent().unwrap_or(target);
    // Beside the skills folder, not in it: Claude Code would find a half-written skill there.
    let beside = skills.parent().unwrap_or(skills);
    let (new, old) = (
        beside.join(format!(".feresa-new-{id}")),
        beside.join(format!(".feresa-old-{id}")),
    );
    remove(&new)?;
    let put = || -> io::Result<()> {
        fs::create_dir_all(skills)?;
        write(&new, files, "")?;
        if fs::symlink_metadata(target).is_err() {
            return fs::rename(&new, target);
        }
        remove(backup)?;
        copy_all(target, backup)?;
        fs::rename(target, &old)?;
        if let Err(err) = fs::rename(&new, target) {
            let _ = fs::rename(&old, target);
            return Err(err);
        }
        if let Err(err) = remove(&old) {
            tracing::warn!("{} stays behind: {err}", old.display());
        }
        Ok(())
    };
    put().inspect_err(|_| {
        let _ = remove(&new);
    })
}

fn copy_all(from: &Path, to: &Path) -> io::Result<()> {
    let mut folders: Vec<(PathBuf, PathBuf)> = vec![(from.into(), to.into())];
    while let Some((from, to)) = folders.pop() {
        fs::create_dir_all(&to)?;
        for entry in fs::read_dir(&from)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let to = to.join(entry.file_name());
            if kind.is_dir() {
                folders.push((entry.path(), to));
            } else if kind.is_file() {
                fs::copy(entry.path(), to)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, data: &str) -> SkillFileData {
        SkillFileData {
            path: path.into(),
            data: data.into(),
        }
    }

    /// The lock's own test holds the same files and the same value.
    #[test]
    fn the_fingerprint_is_the_one_the_lock_computes() {
        let files = [
            file("SKILL.md", "---\nname: pdf-tables\n---\n\nRead a PDF.\n"),
            file("scripts/größe.py", "print('ü')\r\n"),
            file("scripts/a b.txt", ""),
        ];
        assert_eq!(
            fingerprint(&files),
            "91d4825eee23621c34a01346badcf5e0b813be08e8a9bc914410befc45ab9f94"
        );
    }

    #[test]
    fn any_change_but_line_ends_changes_the_fingerprint() {
        let one = |path: &str, data: &str| fingerprint(&[file(path, data)]);
        let base = one("a", "x\ny\n");
        assert_eq!(base, one("a", "x\r\ny\r\n"));
        for other in [one("a", "x\ny"), one("a", "x\ry\n"), one("A", "x\ny\n")] {
            assert_ne!(base, other);
        }
        let one_more = fingerprint(&[file("a", "x\ny\n"), file("b", "")]);
        assert_ne!(base, one_more);
    }

    #[test]
    fn a_clones_own_data_and_pythons_are_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let files = [
            file("SKILL.md", "x"),
            file(".git/config", "y"),
            file("scripts/__pycache__/a.pyc", "z"),
            file("scripts/a.py", "w"),
        ];
        write(dir.path(), &files, "").unwrap();
        let read = read(dir.path()).unwrap();
        let paths: Vec<_> = read.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["SKILL.md", "scripts/a.py"]);
    }

    #[test]
    fn installing_over_a_skill_keeps_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let claude = dir.path().join("claude");
        let (target, backup) = (claude.join("skills").join("x"), dir.path().join("old"));
        let first = [file("SKILL.md", "1"), file("gone", "")];
        install(&first, &target, "s-1", &backup).unwrap();
        assert!(!backup.exists());
        install(&[file("SKILL.md", "2")], &target, "s-2", &backup).unwrap();
        assert_eq!(read(&target).unwrap(), [file("SKILL.md", "2")]);
        assert_eq!(read(&backup).unwrap(), first);
        let left: Vec<_> = fs::read_dir(claude)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, ["skills"]);
    }
}
