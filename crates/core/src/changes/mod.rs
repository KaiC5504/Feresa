//! What a session changed against its base: a worktree session's branch point, or `HEAD`
//! for a session in the project folder.

mod parse;

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use feresa_protocol::{
    ChangedFile, Changes, DiffLine, FileChange, FileDiff, Hunk, LineKind, RpcError, Session,
};

use self::parse::Limit;
use crate::git;
use crate::handlers::blocking;
use crate::router::{bad_request, internal};

const LIMIT: Limit = Limit {
    lines: 5_000,
    bytes: 2 * 1024 * 1024,
};
/// Untracked files past this size are listed without counting their lines.
const MAX_COUNTED_BYTES: u64 = 1024 * 1024;
/// A NUL byte this early marks a binary file, as git itself decides.
const BINARY_SNIFF_BYTES: u64 = 8 * 1024;

pub(crate) async fn list(session: &Session) -> Result<Changes, RpcError> {
    Ok(match listed(session).await? {
        Some((base, entries)) => Changes {
            is_git: true,
            base: base.name,
            files: entries.into_iter().map(|entry| entry.file).collect(),
        },
        None => Changes {
            is_git: false,
            base: String::new(),
            files: Vec::new(),
        },
    })
}

pub(crate) async fn diff(session: &Session, path: &str) -> Result<FileDiff, RpcError> {
    let dir = PathBuf::from(&session.workdir);
    let scan = scan(session).await?.ok_or_else(not_listed)?;
    if scan.untracked.iter().any(|untracked| untracked == path) {
        let (file, path) = (in_folder(&dir, path), path.to_owned());
        return blocking(move || untracked_diff(&file, path))
            .await?
            .map_err(|err| internal(err.into()));
    }
    let file = scan
        .tracked
        .into_iter()
        .find(|file| file.path == path)
        .ok_or_else(not_listed)?;
    let mut args = vec![
        "-c",
        "core.quotepath=off",
        "--literal-pathspecs",
        "diff",
        "-M",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--default-prefix",
        "-U3",
        scan.base.rev.as_str(),
        "--",
        file.path.as_str(),
    ];
    args.extend(file.old_path.as_deref());
    let out = git::run(&dir, &args).await.map_err(internal)?;
    let found = parse::parse(&String::from_utf8_lossy(&out), LIMIT)
        .into_iter()
        .find(|diff| diff.path == file.path);
    Ok(found.unwrap_or_else(|| FileDiff {
        path: file.path,
        old_path: file.old_path,
        change: file.change,
        added: file.added,
        removed: file.removed,
        hunks: Vec::new(),
        truncated: false,
    }))
}

/// The hunks of one file's patch as GitHub sends it (hunks only, no headers), kept within the
/// same limit as a diff here, and whether they were cut.
pub(crate) fn patch_hunks(patch: &str) -> (Vec<Hunk>, bool) {
    let text = format!("diff --git a/f b/f\n{patch}\n");
    parse::parse(&text, LIMIT)
        .into_iter()
        .next()
        .map(|diff| (diff.hunks, diff.truncated))
        .unwrap_or_default()
}

/// Puts a file with uncommitted changes back as `HEAD` has it; a file `HEAD` does not have
/// goes to the Recycle Bin.
pub(crate) async fn discard(session: &Session, path: &str) -> Result<(), RpcError> {
    let dir = PathBuf::from(&session.workdir);
    let (_, entries) = listed(session).await?.ok_or_else(not_listed)?;
    let entry = entries
        .into_iter()
        .find(|entry| entry.file.path == path)
        .ok_or_else(not_listed)?;
    if !entry.file.uncommitted {
        return Err(bad_request(
            "That file has no changes that are not committed.",
        ));
    }
    if entry.untracked {
        return to_recycle_bin(&dir, path).await;
    }
    let in_head = git::output(&dir, &["cat-file", "-e", &format!("HEAD:{path}")])
        .await
        .map_err(internal)?
        .status
        .success();
    let mut restore = Vec::new();
    if in_head {
        restore.push(path);
    } else {
        // Restoring from HEAD would delete a file HEAD does not have, for good. `--force`
        // because the file may have been edited since it was staged.
        git::run(
            &dir,
            &[
                "--literal-pathspecs",
                "rm",
                "--cached",
                "--force",
                "--quiet",
                "--",
                path,
            ],
        )
        .await
        .map_err(internal)?;
        to_recycle_bin(&dir, path).await?;
    }
    // A rename committed earlier leaves its old path in neither HEAD nor the index, and git
    // refuses a path it does not know.
    if entry.old_path_uncommitted {
        restore.extend(entry.file.old_path.as_deref());
    }
    if !restore.is_empty() {
        let mut args = vec![
            "--literal-pathspecs",
            "restore",
            "--source=HEAD",
            "--staged",
            "--worktree",
            "--",
        ];
        args.extend(restore);
        git::run(&dir, &args).await.map_err(internal)?;
    }
    Ok(())
}

async fn to_recycle_bin(dir: &Path, path: &str) -> Result<(), RpcError> {
    let file = in_folder(dir, path);
    blocking(move || trash::delete(&file))
        .await?
        .map_err(|err| internal(err.into()))
}

fn not_listed() -> RpcError {
    bad_request("That file is not among this session's changes.")
}

struct Base {
    /// What git compares against.
    rev: String,
    /// What the owner is shown.
    name: String,
}

struct Scan {
    base: Base,
    tracked: Vec<ChangedFile>,
    untracked: Vec<String>,
}

struct Entry {
    file: ChangedFile,
    untracked: bool,
    /// A rename's old path has changes not yet committed too, as a staged rename does.
    old_path_uncommitted: bool,
}

/// Every changed file, by path; `None` when the folder is not a repository.
async fn listed(session: &Session) -> Result<Option<(Base, Vec<Entry>)>, RpcError> {
    let dir = PathBuf::from(&session.workdir);
    let (scan, uncommitted) = tokio::try_join!(scan(session), uncommitted(&dir))?;
    let Some(scan) = scan else {
        return Ok(None);
    };
    let mut entries: Vec<Entry> = scan
        .tracked
        .into_iter()
        .map(|mut file| {
            let old_path_uncommitted = file
                .old_path
                .as_ref()
                .is_some_and(|old| uncommitted.contains(old));
            file.uncommitted = old_path_uncommitted || uncommitted.contains(&file.path);
            Entry {
                file,
                untracked: false,
                old_path_uncommitted,
            }
        })
        .collect();
    let untracked = scan.untracked;
    let untracked = blocking(move || {
        untracked
            .into_iter()
            .map(|path| untracked_file(&dir, path))
            .collect::<Vec<_>>()
    })
    .await?;
    entries.extend(untracked.into_iter().map(|file| Entry {
        file,
        untracked: true,
        old_path_uncommitted: false,
    }));
    entries.sort_by(|a, b| a.file.path.cmp(&b.file.path));
    Ok(Some((scan.base, entries)))
}

async fn scan(session: &Session) -> Result<Option<Scan>, RpcError> {
    let dir = Path::new(&session.workdir);
    if !git::is_repo(dir) {
        return Ok(None);
    }
    let base = base(session).await.map_err(internal)?;
    let diff = [
        "diff",
        "--raw",
        "--numstat",
        "-z",
        "-M",
        "--no-ext-diff",
        "--no-textconv",
        base.rev.as_str(),
    ];
    let (tracked, untracked) = tokio::try_join!(
        git::run(dir, &diff),
        git::run(dir, &["ls-files", "--others", "--exclude-standard", "-z"]),
    )
    .map_err(internal)?;
    Ok(Some(Scan {
        base,
        tracked: tracked_files(&String::from_utf8_lossy(&tracked)),
        untracked: String::from_utf8_lossy(&untracked)
            .split('\0')
            // A nested repository is listed as its folder, ending in `/`.
            .filter(|path| !path.is_empty() && !path.ends_with('/'))
            .map(str::to_owned)
            .collect(),
    }))
}

async fn base(session: &Session) -> anyhow::Result<Base> {
    let dir = Path::new(&session.workdir);
    if let Some(worktree) = &session.worktree {
        let found = git::output(dir, &["merge-base", "HEAD", worktree.base.as_str()]).await?;
        if found.status.success() {
            return Ok(Base {
                rev: String::from_utf8_lossy(&found.stdout).trim().to_owned(),
                name: worktree.base.clone(),
            });
        }
        tracing::warn!(
            "no common commit with {} in {}; showing changes against HEAD",
            worktree.base,
            session.workdir
        );
    }
    let head = git::output(dir, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]).await?;
    let rev = if head.status.success() {
        "HEAD".to_owned()
    } else {
        // A repository with no commits yet: against the empty tree every file counts as added.
        let empty_tree = git::run(dir, &["hash-object", "-t", "tree", "--stdin"]).await?;
        String::from_utf8_lossy(&empty_tree).trim().to_owned()
    };
    Ok(Base {
        rev,
        name: "HEAD".to_owned(),
    })
}

/// Paths with changes not yet committed, a rename's both paths among them.
async fn uncommitted(dir: &Path) -> Result<HashSet<String>, RpcError> {
    if !git::is_repo(dir) {
        return Ok(HashSet::new());
    }
    let out = git::run(
        dir,
        &["status", "--porcelain=v1", "-z", "--untracked-files=no"],
    )
    .await
    .map_err(internal)?;
    let out = String::from_utf8_lossy(&out);
    let mut fields = out.split('\0').filter(|field| !field.is_empty());
    let mut paths = HashSet::new();
    while let Some(record) = fields.next() {
        let status = record.get(..2).unwrap_or_default();
        paths.extend(record.get(3..).map(str::to_owned));
        // A rename or copy is followed by the path it came from.
        if status.contains(['R', 'C']) {
            paths.extend(fields.next().map(str::to_owned));
        }
    }
    Ok(paths)
}

/// Reads `git diff --raw --numstat -z -M`: every raw record first, then the numstat records
/// in the same order.
fn tracked_files(out: &str) -> Vec<ChangedFile> {
    let mut fields = out.split('\0').filter(|field| !field.is_empty());
    let mut files = Vec::new();
    let mut counted = 0;
    while let Some(field) = fields.next() {
        if let Some(raw) = field.strip_prefix(':') {
            let status = raw.rsplit(' ').next().unwrap_or_default();
            let Some(first) = fields.next() else { break };
            let (path, old_path) = if status.starts_with(['R', 'C']) {
                let Some(second) = fields.next() else { break };
                (second.to_owned(), Some(first.to_owned()))
            } else {
                (first.to_owned(), None)
            };
            let change = match status.as_bytes().first() {
                Some(b'A') => FileChange::Added,
                Some(b'D') => FileChange::Deleted,
                Some(b'R') => FileChange::Renamed,
                Some(b'C') => FileChange::Added,
                _ => FileChange::Modified,
            };
            files.push(ChangedFile {
                path,
                old_path: old_path.filter(|_| change == FileChange::Renamed),
                change,
                added: 0,
                removed: 0,
                binary: false,
                uncommitted: false,
            });
            continue;
        }
        let mut parts = field.splitn(3, '\t');
        let (added, removed, path) = (parts.next(), parts.next(), parts.next());
        // A rename's numstat names its paths in the next two fields.
        if path == Some("") {
            fields.next();
            fields.next();
        }
        let Some(file) = files.get_mut(counted) else {
            break;
        };
        counted += 1;
        match (
            added.and_then(|n| n.parse().ok()),
            removed.and_then(|n| n.parse().ok()),
        ) {
            (Some(added), Some(removed)) => {
                file.added = added;
                file.removed = removed;
            }
            _ => file.binary = true,
        }
    }
    files
}

fn untracked_file(dir: &Path, path: String) -> ChangedFile {
    let (added, binary) = measure(&in_folder(dir, &path)).unwrap_or_else(|err| {
        tracing::warn!("cannot read {path}: {err}");
        (0, false)
    });
    ChangedFile {
        path,
        old_path: None,
        change: FileChange::Added,
        added,
        removed: 0,
        binary,
        uncommitted: true,
    }
}

/// A file's lines (when it is small enough to count) and whether it is binary.
fn measure(path: &Path) -> io::Result<(u32, bool)> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let mut bytes = Vec::new();
    (&mut file)
        .take(BINARY_SNIFF_BYTES)
        .read_to_end(&mut bytes)?;
    if bytes.contains(&0) {
        return Ok((0, true));
    }
    if size > MAX_COUNTED_BYTES {
        return Ok((0, false));
    }
    file.read_to_end(&mut bytes)?;
    let newlines = bytes.iter().filter(|byte| **byte == b'\n').count();
    let unterminated = bytes.last().is_some_and(|byte| *byte != b'\n');
    Ok(((newlines + usize::from(unterminated)) as u32, false))
}

/// An untracked file shown as all added.
fn untracked_diff(path: &Path, name: String) -> io::Result<FileDiff> {
    let mut diff = FileDiff {
        path: name,
        old_path: None,
        change: FileChange::Added,
        added: 0,
        removed: 0,
        hunks: Vec::new(),
        truncated: false,
    };
    let mut reader = BufReader::new(File::open(path)?);
    if reader
        .fill_buf()?
        .iter()
        .take(BINARY_SNIFF_BYTES as usize)
        .any(|byte| *byte == 0)
    {
        return Ok(diff);
    }
    let mut lines = Vec::new();
    let mut kept_bytes = 0;
    let mut line = Vec::new();
    loop {
        line.clear();
        let room = LIMIT.bytes - kept_bytes;
        // Reading at most just past the room left keeps one huge line from filling memory.
        let read = (&mut reader)
            .take(room as u64 + 2)
            .read_until(b'\n', &mut line)?;
        if read == 0 {
            break;
        }
        let ended = line.ends_with(b"\n") || read < room + 2;
        let text = String::from_utf8_lossy(&line);
        let text = text.strip_suffix('\n').unwrap_or(&text);
        let text = text.strip_suffix('\r').unwrap_or(text);
        if !ended || lines.len() >= LIMIT.lines || text.len() > room {
            diff.truncated = true;
            let last = if ended {
                diff.added += 1;
                None
            } else {
                line.last().copied()
            };
            diff.added += count_lines(&mut reader, last)?;
            break;
        }
        diff.added += 1;
        kept_bytes += text.len();
        lines.push(DiffLine {
            kind: LineKind::Add,
            text: text.to_owned(),
        });
    }
    if diff.added > 0 {
        diff.hunks.push(Hunk {
            old_start: 0,
            old_lines: 0,
            new_start: 1,
            new_lines: diff.added,
            lines,
        });
    }
    Ok(diff)
}

/// Lines in the rest of `reader`, `last` being the byte read just before it.
fn count_lines(reader: &mut impl BufRead, mut last: Option<u8>) -> io::Result<u32> {
    let mut newlines = 0;
    loop {
        let chunk = reader.fill_buf()?;
        let Some(&end) = chunk.last() else { break };
        newlines += chunk.iter().filter(|byte| **byte == b'\n').count();
        last = Some(end);
        let read = chunk.len();
        reader.consume(read);
    }
    Ok((newlines + usize::from(last.is_some_and(|byte| byte != b'\n'))) as u32)
}

/// `path` as git names it, with `/` between folders, inside `dir`.
fn in_folder(dir: &Path, path: &str) -> PathBuf {
    path.split('/')
        .fold(dir.to_path_buf(), |dir, part| dir.join(part))
}
