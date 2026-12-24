//! What a session changed against its base: a worktree session's branch point, or `HEAD`
//! for a session in the project folder.

mod parse;

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Cursor, Read};
use std::path::{Path, PathBuf};

use feresa_protocol::{
    ChangedFile, Changes, DiffLine, FileChange, FileDiff, Hunk, LineKind, RpcError, Session,
};

use self::parse::Limit;
use crate::router::{bad_request, blocking, internal};
use crate::{git, worktrees};

const LIMIT: Limit = Limit {
    lines: 5_000,
    bytes: 2 * 1024 * 1024,
};
/// The most of one file's patch read from git: the text kept, and room for the file's header and
/// for a sign, a line end and a hunk header with every line.
const MAX_PATCH_BYTES: usize = LIMIT.bytes + LIMIT.lines * 160 + 64 * 1024;
/// Untracked files past this size are listed without counting their lines.
const MAX_COUNTED_BYTES: u64 = 1024 * 1024;
/// A NUL byte this early marks a binary file, as git itself decides.
const BINARY_SNIFF_BYTES: u64 = 8_000;

pub(crate) async fn list(session: &Session) -> Result<Changes, RpcError> {
    Ok(match listed(session).await? {
        Some((base, entries, _)) => Changes {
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
    let dir = PathBuf::from(session.folder());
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
    let (mut out, more) = git::run_up_to(&dir, &args, MAX_PATCH_BYTES)
        .await
        .map_err(internal)?;
    if more {
        // The last line may be cut short.
        let whole = out.iter().rposition(|byte| *byte == b'\n');
        out.truncate(whole.map_or(0, |end| end + 1));
    }
    let hunks = parse::parse(&String::from_utf8_lossy(&out), LIMIT)
        .into_iter()
        .find(|diff| diff.path == file.path);
    Ok(match hunks {
        Some(diff) if !more => diff,
        // The patch did not say how much it adds and removes in all; the list did.
        cut => FileDiff {
            path: file.path,
            old_path: file.old_path,
            change: file.change,
            added: file.added,
            removed: file.removed,
            hunks: cut.map(|diff| diff.hunks).unwrap_or_default(),
            truncated: more,
        },
    })
}

/// How `new` differs from `old`, two files outside any repository; without `new` the file is
/// deleted. Both are shown under `name`.
pub(crate) async fn between(
    dir: &Path,
    old: &Path,
    new: Option<&Path>,
    name: &str,
) -> anyhow::Result<FileDiff> {
    let Some(new) = new else {
        let (old, name) = (old.to_owned(), name.to_owned());
        let mut diff = tokio::task::spawn_blocking(move || untracked_diff(&old, name)).await??;
        diff.change = FileChange::Deleted;
        (diff.added, diff.removed) = (0, diff.added);
        for hunk in &mut diff.hunks {
            (hunk.old_start, hunk.new_start) = (hunk.new_start, 0);
            (hunk.old_lines, hunk.new_lines) = (hunk.new_lines, 0);
            for line in &mut hunk.lines {
                line.kind = LineKind::Del;
            }
        }
        return Ok(diff);
    };
    let (old, new) = (old.to_string_lossy(), new.to_string_lossy());
    let args = [
        "diff",
        "--no-index",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--ignore-cr-at-eol",
        "--default-prefix",
        "-U3",
        "--",
        &old,
        &new,
    ];
    let out = git::output(dir, &args).await?;
    // 1 says that they differ.
    anyhow::ensure!(
        matches!(out.status.code(), Some(0 | 1)),
        "git cannot compare them: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    let found = parse::parse(&String::from_utf8_lossy(&out.stdout), LIMIT);
    let empty = FileDiff {
        path: String::new(),
        old_path: None,
        change: FileChange::Modified,
        added: 0,
        removed: 0,
        hunks: Vec::new(),
        truncated: false,
    };
    Ok(FileDiff {
        path: name.to_owned(),
        old_path: None,
        change: FileChange::Modified,
        ..found.into_iter().next().unwrap_or(empty)
    })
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

/// Puts a file with uncommitted changes back as `HEAD` has it, under the name `HEAD` has it by; a
/// file `HEAD` does not have goes to the Recycle Bin.
pub(crate) async fn discard(session: &Session, path: &str) -> Result<(), RpcError> {
    let dir = PathBuf::from(session.folder());
    let (_, entries, status) = listed(session).await?.ok_or_else(not_listed)?;
    let entry = entries
        .iter()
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
    let (mut restore, mut remove) = (Vec::new(), Vec::new());
    for path in &entry.uncommitted {
        match in_head(&dir, path).await? {
            Some(InHead::File) => restore.push(path.as_str()),
            Some(InHead::Submodule) => {
                return Err(bad_request(format!(
                    "{path} is a submodule. Discard its changes in its own folder."
                )));
            }
            None => remove.push(path.as_str()),
        }
    }
    let leaving: HashSet<PathBuf> = remove.iter().map(|path| in_folder(&dir, path)).collect();
    let places: Vec<PathBuf> = restore.iter().map(|path| in_folder(&dir, path)).collect();
    let root = dir.clone();
    let blocked = blocking(move || {
        places
            .into_iter()
            .find(|place| in_the_way(&root, place, &leaving))
    })
    .await?;
    if let Some(place) = blocked {
        return Err(bad_request(format!(
            "Something else now stands where {} was. Move it away first, then discard.",
            place.strip_prefix(&dir).unwrap_or(&place).display()
        )));
    }
    for path in &restore {
        // The file there now is a new one, ignored or not, that git would write over.
        if status.left_index.contains(*path) {
            to_recycle_bin(&dir, path).await?;
        }
    }
    for path in remove {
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
        // What stands where a file went missing is not that file.
        if !status.gone.contains(path) {
            to_recycle_bin(&dir, path).await?;
        }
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

enum InHead {
    File,
    Submodule,
}

/// What `HEAD` has by that name; a folder is nothing.
async fn in_head(dir: &Path, path: &str) -> Result<Option<InHead>, RpcError> {
    let found = git::output(
        dir,
        &["--literal-pathspecs", "ls-tree", "-z", "HEAD", "--", path],
    )
    .await
    .map_err(internal)?;
    if !found.status.success() {
        return Ok(None);
    }
    Ok(match found.stdout.split(|byte| *byte == b' ').next() {
        None | Some(b"" | b"040000") => None,
        Some(b"160000") => Some(InHead::Submodule),
        Some(_) => Some(InHead::File),
    })
}

/// Whether putting a file back at `place` would destroy something git does not know it by: a
/// folder there, or a file where one of its folders was. `leaving` is on its way out already.
/// Git takes a junction for the folder it leads to, and would empty that one.
fn in_the_way(root: &Path, place: &Path, leaving: &HashSet<PathBuf>) -> bool {
    let is_dir = |path: &Path| fs::metadata(path).map(|found| found.is_dir());
    let is_link = fs::symlink_metadata(place).is_ok_and(|found| found.is_symlink());
    let folders = place.ancestors().skip(1);
    folders
        .take_while(|folder| *folder != root)
        .any(|folder| is_dir(folder).is_ok_and(|dir| !dir) && !leaving.contains(folder))
        || (is_dir(place).unwrap_or(false) && (is_link || holds_other(place, leaving)))
}

/// Whether `folder` holds a file not in `leaving`; one that cannot be read may.
fn holds_other(folder: &Path, leaving: &HashSet<PathBuf>) -> bool {
    let Ok(mut inside) = fs::read_dir(folder) else {
        return true;
    };
    inside.any(|found| {
        let Ok(found) = found else { return true };
        match found.file_type() {
            Ok(kind) if kind.is_dir() => holds_other(&found.path(), leaving),
            _ => !leaving.contains(&found.path()),
        }
    })
}

/// Does nothing when no file is there.
async fn to_recycle_bin(dir: &Path, path: &str) -> Result<(), RpcError> {
    let file = in_folder(dir, path);
    blocking(move || match fs::symlink_metadata(&file) {
        Ok(found) if found.is_dir() => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => trash::delete(&file),
    })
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
    /// A commit the branch started from, which `HEAD` may have moved on from.
    behind_head: bool,
}

struct Scan {
    base: Base,
    tracked: Vec<ChangedFile>,
    untracked: Vec<String>,
}

struct Entry {
    file: ChangedFile,
    untracked: bool,
    /// Every path whose uncommitted changes make up this one, which discarding it puts back.
    uncommitted: Vec<String>,
}

/// What is not committed yet, as `git status` has it.
#[derive(Default)]
struct Status {
    /// A rename's both paths among them.
    paths: HashSet<String>,
    /// Paths that are no longer in the folder, though `HEAD` or the index has them.
    gone: HashSet<String>,
    /// Paths `HEAD` has and the index does not, so a file there now is a new one.
    left_index: HashSet<String>,
    /// Staged renames, from and to.
    renames: Vec<(String, String)>,
}

impl Status {
    /// The uncommitted paths behind `file`. `committed` holds the renames between the base and
    /// `HEAD`, by old path, and `listed` the paths of all changed files. A path the list leaves
    /// out, having come and gone since the base, belongs to the file it was or became.
    fn behind(
        &self,
        file: &ChangedFile,
        committed: &HashMap<String, String>,
        listed: &HashSet<String>,
    ) -> Vec<String> {
        let mut paths = vec![file.path.clone()];
        paths.extend(file.old_path.clone());
        let left = match file.change {
            FileChange::Deleted => Some(&file.path),
            _ => file.old_path.as_ref(),
        };
        paths.extend(
            left.and_then(|left| committed.get(left))
                .filter(|moved| self.gone.contains(*moved))
                .cloned(),
        );
        for path in paths.clone() {
            for (from, to) in &self.renames {
                if *from == path && self.gone.contains(to) {
                    paths.push(to.clone());
                }
                if *to == path && !listed.contains(from) {
                    paths.push(from.clone());
                }
            }
        }
        let mut seen = HashSet::new();
        paths.retain(|path| self.paths.contains(path) && seen.insert(path.clone()));
        paths
    }
}

/// Every changed file, by path; `None` when the folder is not a repository.
async fn listed(session: &Session) -> Result<Option<(Base, Vec<Entry>, Status)>, RpcError> {
    let dir = PathBuf::from(session.folder());
    let (scan, status) = tokio::try_join!(scan(session), status(&dir))?;
    let Some(scan) = scan else {
        return Ok(None);
    };
    let committed = if status.gone.is_empty() || !scan.base.behind_head {
        HashMap::new()
    } else {
        committed_renames(&dir, &scan.base.rev).await?
    };
    let listed: HashSet<String> = scan.tracked.iter().map(|file| file.path.clone()).collect();
    let mut entries: Vec<Entry> = scan
        .tracked
        .into_iter()
        .map(|mut file| {
            let uncommitted = status.behind(&file, &committed, &listed);
            file.uncommitted = !uncommitted.is_empty();
            Entry {
                file,
                untracked: false,
                uncommitted,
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
        uncommitted: Vec::new(),
    }));
    entries.sort_by(|a, b| a.file.path.cmp(&b.file.path));
    Ok(Some((scan.base, entries, status)))
}

async fn scan(session: &Session) -> Result<Option<Scan>, RpcError> {
    let dir = Path::new(session.folder());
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
    let dir = Path::new(session.folder());
    let compared = match (&session.worktree, &session.works_in) {
        (Some(worktree), _) => Some(worktree.base.clone()),
        (None, Some(_)) => worktrees::known_base(Path::new(&session.workdir)).await?,
        (None, None) => None,
    };
    if let Some(compared) = compared {
        let found = git::output(dir, &["merge-base", "HEAD", &compared]).await?;
        if found.status.success() {
            return Ok(Base {
                rev: String::from_utf8_lossy(&found.stdout).trim().to_owned(),
                name: compared,
                behind_head: true,
            });
        }
        tracing::warn!(
            "no common commit with {} in {}; showing changes against HEAD",
            compared,
            session.folder()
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
        behind_head: false,
    })
}

async fn status(dir: &Path) -> Result<Status, RpcError> {
    if !git::is_repo(dir) {
        return Ok(Status::default());
    }
    let out = git::run(
        dir,
        &[
            // The owner's own setting may turn renames off, or copies on.
            "-c",
            "status.renames=true",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=no",
        ],
    )
    .await
    .map_err(internal)?;
    Ok(read_status(&String::from_utf8_lossy(&out)))
}

fn read_status(out: &str) -> Status {
    let mut fields = out.split('\0').filter(|field| !field.is_empty());
    let mut status = Status::default();
    while let Some(record) = fields.next() {
        let (Some(code), Some(path)) = (record.get(..2), record.get(3..)) else {
            continue;
        };
        // `DD`, `DU` and `UD` are conflicts, where the file may still be there.
        if matches!(code, "D " | " D" | "MD" | "TD" | "AD" | "RD") {
            status.gone.insert(path.to_owned());
        }
        if code.starts_with('D') {
            status.left_index.insert(path.to_owned());
        }
        // A rename is followed by the path it came from.
        if code.contains('R')
            && let Some(from) = fields.next()
        {
            status.gone.insert(from.to_owned());
            status.left_index.insert(from.to_owned());
            status.paths.insert(from.to_owned());
            status.renames.push((from.to_owned(), path.to_owned()));
        }
        status.paths.insert(path.to_owned());
    }
    status
}

/// Files renamed between `base` and `HEAD`, by their old path.
async fn committed_renames(dir: &Path, base: &str) -> Result<HashMap<String, String>, RpcError> {
    let out = git::run(
        dir,
        &[
            "diff",
            "--name-status",
            "-z",
            "-M",
            "--diff-filter=R",
            base,
            "HEAD",
        ],
    )
    .await
    .map_err(internal)?;
    let out = String::from_utf8_lossy(&out);
    let mut fields = out.split('\0').filter(|field| !field.is_empty());
    let mut renames = HashMap::new();
    while let (Some(_), Some(from), Some(to)) = (fields.next(), fields.next(), fields.next()) {
        renames.insert(from.to_owned(), to.to_owned());
    }
    Ok(renames)
}

/// Reads `git diff --raw --numstat -z -M`: every raw record first, then the numstat records,
/// which name their files too.
fn tracked_files(out: &str) -> Vec<ChangedFile> {
    let mut fields = out.split('\0').filter(|field| !field.is_empty());
    let mut files: Vec<ChangedFile> = Vec::new();
    let mut at = HashMap::new();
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
            at.insert(path.clone(), files.len());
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
        // A rename's numstat names its old and new paths in the next two fields.
        let path = match path {
            Some("") => fields.nth(1),
            path => path,
        };
        let Some(file) = path
            .and_then(|path| at.get(path))
            .and_then(|&at| files.get_mut(at))
        else {
            continue;
        };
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

/// A file's size and content as git sees them: a symbolic link is the path it points to, never
/// the file there, which can be anywhere on the PC.
fn content(path: &Path) -> io::Result<(u64, Box<dyn Read>)> {
    if fs::symlink_metadata(path)?.is_symlink() {
        let target = fs::read_link(path)?.to_string_lossy().replace('\\', "/");
        return Ok((target.len() as u64, Box::new(Cursor::new(target))));
    }
    let file = File::open(path)?;
    Ok((file.metadata()?.len(), Box::new(file)))
}

/// A file's lines (when it is small enough to count) and whether it is binary.
fn measure(path: &Path) -> io::Result<(u32, bool)> {
    let (size, mut file) = content(path)?;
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
    let mut reader = BufReader::new(content(path)?.1);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_go_to_the_file_they_name() {
        let files = tracked_files(
            ":100644 100644 1 0 M\0a.txt\0:100644 100644 1 0 R090\0old.txt\0new.txt\0\
             :100644 100644 1 0 M\0image.png\0\
             -\t-\timage.png\x005\t6\t\0old.txt\0new.txt\x009\t9\tnobody.txt\x001\t2\ta.txt\0",
        );
        let counts: Vec<_> = files
            .iter()
            .map(|file| (file.path.as_str(), file.added, file.removed, file.binary))
            .collect();
        assert_eq!(
            counts,
            [
                ("a.txt", 1, 2, false),
                ("new.txt", 5, 6, false),
                ("image.png", 0, 0, true),
            ]
        );
    }

    /// A junction, since a symbolic link takes a right a PC may not give.
    #[cfg(windows)]
    #[test]
    fn a_link_reads_as_the_path_it_points_to() {
        let temp = tempfile::tempdir().unwrap();
        let (target, link) = (temp.path().join("target"), temp.path().join("link"));
        fs::create_dir(&target).unwrap();
        let mut mklink = std::process::Command::new("cmd");
        mklink.args(["/c", "mklink", "/J"]).arg(&link).arg(&target);
        let made = feresa_agents::spawn_alone_std(&mut mklink)
            .unwrap()
            .wait()
            .unwrap();
        assert!(made.success());

        assert_eq!(measure(&link).unwrap(), (1, false));
        let diff = untracked_diff(&link, "link".into()).unwrap();
        let text = &diff.hunks[0].lines[0].text;
        assert!(text.ends_with("/target"), "{text}");
    }
}
