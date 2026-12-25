use std::collections::HashSet;
use std::iter;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use feresa_protocol::{
    FileAskParams, FileAsked, FileRead, FileReadParams, FileSearchParams, FileWriteParams,
    FileWritten, FilesExistParams, FilesFolderParams, FilesNamedParams, FolderListing, RpcError,
    SessionId,
};
use ignore::{WalkBuilder, WalkState};

use super::folders::session_of;
use crate::router::{Ctx, blocking, not_found, unavailable};
use crate::session_files;

const MAX_RESULTS: u32 = 1000;
/// Enough for very large repositories; past it a search answers with what it has seen.
const MAX_WALKED: usize = 200_000;
/// Long enough for the next keys of a word, too short to miss a file made meanwhile for long.
const LISTED_FOR: Duration = Duration::from_secs(2);

pub(super) async fn search(ctx: Ctx, params: FileSearchParams) -> Result<Vec<String>, RpcError> {
    let session = ctx.core.session(&params.session_id).await?;
    let workdir = if params.works_in {
        session.folder().to_owned()
    } else {
        session.workdir
    };
    let limit = params.limit.min(MAX_RESULTS) as usize;
    let core = ctx.core;
    blocking(move || {
        let root = Path::new(&workdir);
        find(
            &core.files_listed,
            root,
            &params.query,
            limit,
            params.works_in,
        )
    })
    .await?
}

pub(super) async fn exist(ctx: Ctx, params: FilesExistParams) -> Result<Vec<bool>, RpcError> {
    let workdir = ctx.core.session(&params.session_id).await?.workdir;
    blocking(move || {
        let root = Path::new(&workdir);
        params
            .paths
            .iter()
            .map(|path| {
                let path = Path::new(path);
                let inside = path
                    .components()
                    .all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
                inside && root.join(path).exists()
            })
            .collect()
    })
    .await
}

async fn folder_of(ctx: &Ctx, id: &SessionId) -> Result<PathBuf, RpcError> {
    Ok(PathBuf::from(ctx.core.session_here(id).await?.folder()))
}

pub(super) async fn folder(ctx: Ctx, params: FilesFolderParams) -> Result<FolderListing, RpcError> {
    let root = folder_of(&ctx, &params.session_id).await?;
    blocking(move || session_files::folder(&root, &params.folder)).await?
}

pub(super) async fn named(
    ctx: Ctx,
    params: FilesNamedParams,
) -> Result<Vec<Option<String>>, RpcError> {
    let root = folder_of(&ctx, &params.session_id).await?;
    let find = move |path: &String| session_files::named(&root, path).ok();
    blocking(move || params.paths.iter().map(find).collect()).await
}

pub(super) async fn read(ctx: Ctx, params: FileReadParams) -> Result<FileRead, RpcError> {
    let root = folder_of(&ctx, &params.session_id).await?;
    blocking(move || session_files::read(&root, &params.path, params.known.as_deref())).await?
}

pub(super) async fn write(ctx: Ctx, params: FileWriteParams) -> Result<FileWritten, RpcError> {
    let (session, _working) = ctx.core.work_in(&params.session_id).await?;
    let root = PathBuf::from(session.folder());
    let FileWriteParams {
        path,
        text,
        version,
        ..
    } = params;
    let version =
        blocking(move || session_files::write(&root, &path, &text, version.as_deref())).await??;
    Ok(FileWritten { version })
}

pub(super) async fn ask(ctx: Ctx, params: FileAskParams) -> Result<FileAsked, RpcError> {
    let id = session_of(&ctx.core, params.thread_id.clone()).await?;
    let (session, _working) = ctx.core.work_in(&id).await?;
    let root = PathBuf::from(session.folder());
    let path = blocking(move || session_files::named(&root, &params.path)).await??;
    let asked = FileAsked {
        session_id: id,
        thread_id: params.thread_id,
        path,
        line: params.line,
        message: params.message,
    };
    if !ctx.core.browser.open_file(&asked) {
        return Err(unavailable(
            "Feresa's window is closed, so nothing was opened. Tell the owner in your answer which file and line, and what to do there.",
        ));
    }
    Ok(asked)
}

/// Files under `root` whose path, with `/` between folders, holds the query's characters in
/// order, ignoring case; best match first. `with_ignored` adds the files git ignores, such as
/// `.env`, but not what is in a folder it ignores.
fn find(
    listed: &FilesListed,
    root: &Path,
    query: &str,
    limit: usize,
    with_ignored: bool,
) -> Result<Vec<String>, RpcError> {
    let root = dunce::simplified(root);
    if !root.is_dir() {
        return Err(not_found(format!(
            "This session's folder {} is missing. It may have been moved or deleted.",
            root.display()
        )));
    }
    let query: Vec<char> = query
        .replace('\\', "/")
        .chars()
        .flat_map(char::to_lowercase)
        .collect();
    let paths = listed.paths(root, with_ignored);
    let mut found: Vec<(u32, &str)> = paths
        .iter()
        .filter_map(|path| Some((score(&query, path)?, path.as_str())))
        .collect();
    let best_first = |(a_score, a): &(u32, &str), (b_score, b): &(u32, &str)| {
        b_score
            .cmp(a_score)
            .then(a.len().cmp(&b.len()))
            .then(a.cmp(b))
    };
    if limit < found.len() {
        found.select_nth_unstable_by(limit, best_first);
        found.truncate(limit);
    }
    found.sort_unstable_by(best_first);
    Ok(found.into_iter().map(|(_, path)| path.to_owned()).collect())
}

/// The files of the folder searched last, so that each key typed in a search does not walk it anew.
#[derive(Default)]
pub(crate) struct FilesListed {
    last: Mutex<Option<Listed>>,
}

struct Listed {
    root: PathBuf,
    with_ignored: bool,
    at: Instant,
    paths: Arc<Vec<String>>,
}

impl FilesListed {
    fn paths(&self, root: &Path, with_ignored: bool) -> Arc<Vec<String>> {
        // Held through the walk: the next key waits for this one's rather than making its own.
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = &*last
            && known.root == root
            && known.with_ignored == with_ignored
            && known.at.elapsed() < LISTED_FOR
        {
            return known.paths.clone();
        }
        let at = Instant::now();
        let paths = Arc::new(walk(root, with_ignored));
        *last = Some(Listed {
            root: root.to_owned(),
            with_ignored,
            at,
            paths: paths.clone(),
        });
        paths
    }
}

fn walk(root: &Path, with_ignored: bool) -> Vec<String> {
    let walked = AtomicUsize::new(0);
    let (send, receive) = mpsc::channel();
    WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .filter_entry(|entry| entry.file_name() != ".git")
        .build_parallel()
        .run(|| {
            let (send, walked) = (send.clone(), &walked);
            Box::new(move |entry| {
                if walked.fetch_add(1, Ordering::Relaxed) >= MAX_WALKED {
                    return WalkState::Quit;
                }
                if let Ok(entry) = entry
                    && let Some(kind) = entry.file_type()
                    && (kind.is_file() || kind.is_dir() && with_ignored)
                {
                    let _ = send.send((kind.is_dir(), entry.into_path()));
                }
                WalkState::Continue
            })
        });
    drop(send);
    let (folders, mut files): (Vec<_>, Vec<_>) = receive.into_iter().partition(|(dir, _)| *dir);
    if with_ignored {
        let walked: HashSet<PathBuf> = files.iter().map(|(_, path)| path.clone()).collect();
        let ignored = folders
            .iter()
            .filter_map(|(_, folder)| std::fs::read_dir(folder).ok())
            .flat_map(Iterator::flatten)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .filter(|entry| entry.file_name() != ".git")
            .map(|entry| (false, entry.path()))
            .filter(|(_, path)| !walked.contains(path));
        files.extend(ignored);
    }
    files
        .iter()
        .filter_map(|(_, path)| path.strip_prefix(root).ok()?.to_str())
        .map(|path| path.replace('\\', "/"))
        .collect()
}

/// How well `query` (lower case) matches `path`, or `None` when it is not a subsequence.
/// Matched from the end, so a match in the file name beats one in the folders; runs of
/// characters and starts of words count extra.
fn score(query: &[char], path: &str) -> Option<u32> {
    let name_start = path.rfind('/').map_or(0, |i| i + 1);
    let mut wanted = query.len();
    let mut score = 0;
    let mut ran_on = false;
    let mut left = path.char_indices().rev().peekable();
    while wanted > 0 {
        let (i, char) = left.next()?;
        let is_wanted = if char.is_ascii() {
            char.to_ascii_lowercase() == query[wanted - 1]
        } else {
            char.to_lowercase().eq(iter::once(query[wanted - 1]))
        };
        if !is_wanted {
            ran_on = false;
            continue;
        }
        score += if ran_on { 5 } else { 1 };
        let word_start = left.peek().is_none_or(|(_, before)| {
            matches!(before, '/' | '_' | '-' | '.' | ' ')
                || (char.is_uppercase() && before.is_lowercase())
        });
        if word_start {
            score += 3;
        }
        if i >= name_start {
            score += 2;
        }
        ran_on = true;
        wanted -= 1;
    }
    Some(score)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lower(query: &str) -> Vec<char> {
        query.chars().flat_map(char::to_lowercase).collect()
    }

    #[test]
    fn a_match_in_the_file_name_beats_one_in_the_folders() {
        let query = lower("main");
        let in_name = score(&query, "src/main.rs").unwrap();
        let in_folder = score(&query, "src/domain/manifest.txt").unwrap();
        assert!(in_name > in_folder, "{in_name} vs {in_folder}");
        assert_eq!(score(&query, "README.md"), None);
        assert_eq!(score(&lower(""), "anything"), Some(0));
    }

    #[test]
    fn letters_in_a_row_and_starts_of_words_count_extra() {
        // A letter is 1, one right before the last found 4 more, a word's start 3, the name 2.
        assert_eq!(score(&lower("ab"), "ab"), Some(3 + 7 + 3));
        assert_eq!(score(&lower("ab"), "axb"), Some(3 + 3 + 3));
        assert_eq!(score(&lower("fb"), "fooBar"), Some(6 + 6));
        assert_eq!(score(&lower("é"), "É/x"), Some(4));
        assert_eq!(score(&lower("abc"), "ab"), None);
    }

    #[test]
    fn a_walk_is_used_for_the_next_key_and_only_for_that_folder() {
        let (one, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(one.path().join("a.txt"), "").unwrap();
        let listed = FilesListed::default();
        let first = listed.paths(one.path(), false);
        assert_eq!(*first, ["a.txt"]);
        assert!(listed.paths(other.path(), false).is_empty());
        std::fs::write(one.path().join("b.txt"), "").unwrap();
        assert_eq!(listed.paths(one.path(), false).len(), 2);
    }
}
