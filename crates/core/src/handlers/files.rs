use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use feresa_protocol::{
    FileAskParams, FileAsked, FileRead, FileReadParams, FileSearchParams, FileWriteParams,
    FileWritten, FilesExistParams, FilesFolderParams, FilesNamedParams, FolderListing, RpcError,
    SessionId,
};
use ignore::WalkBuilder;

use super::folders::session_of;
use crate::router::{Ctx, blocking, not_found, unavailable};
use crate::session_files;

const MAX_RESULTS: u32 = 1000;
/// Enough for very large repositories; past it a search answers with what it has seen.
const MAX_WALKED: usize = 200_000;

pub(super) async fn search(ctx: Ctx, params: FileSearchParams) -> Result<Vec<String>, RpcError> {
    let session = ctx.core.session(&params.session_id).await?;
    let workdir = if params.works_in {
        session.folder().to_owned()
    } else {
        session.workdir
    };
    let limit = params.limit.min(MAX_RESULTS) as usize;
    blocking(move || find(Path::new(&workdir), &params.query, limit, params.works_in)).await?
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
    let walker = WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .filter_entry(|entry| entry.file_name() != ".git")
        .build();
    let (mut files, mut folders) = (Vec::new(), Vec::new());
    for entry in walker.take(MAX_WALKED).flatten() {
        match entry.file_type() {
            Some(kind) if kind.is_file() => files.push(entry.into_path()),
            Some(kind) if kind.is_dir() && with_ignored => folders.push(entry.into_path()),
            _ => {}
        }
    }
    if with_ignored {
        let walked: HashSet<&Path> = files.iter().map(PathBuf::as_path).collect();
        let ignored: Vec<PathBuf> = folders
            .iter()
            .filter_map(|folder| std::fs::read_dir(folder).ok())
            .flat_map(Iterator::flatten)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .filter(|entry| entry.file_name() != ".git")
            .map(|entry| entry.path())
            .filter(|path| !walked.contains(path.as_path()))
            .collect();
        files.extend(ignored);
    }
    let mut found: Vec<(u32, String)> = Vec::new();
    for path in files {
        let Some(path) = path.strip_prefix(root).ok().and_then(|path| path.to_str()) else {
            continue;
        };
        let path = path.replace('\\', "/");
        if let Some(score) = score(&query, &path) {
            found.push((score, path));
        }
    }
    found.sort_by(|(a_score, a), (b_score, b)| {
        b_score
            .cmp(a_score)
            .then(a.len().cmp(&b.len()))
            .then(a.cmp(b))
    });
    Ok(found
        .into_iter()
        .take(limit)
        .map(|(_, path)| path)
        .collect())
}

/// How well `query` (lower case) matches `path`, or `None` when it is not a subsequence.
/// Matched from the end, so a match in the file name beats one in the folders; runs of
/// characters and starts of words count extra.
fn score(query: &[char], path: &str) -> Option<u32> {
    let chars: Vec<char> = path.chars().collect();
    let name_start = chars.iter().rposition(|c| *c == '/').map_or(0, |i| i + 1);
    let mut wanted = query.len();
    let mut score = 0;
    let mut previous: Option<usize> = None;
    for i in (0..chars.len()).rev() {
        if wanted == 0 {
            break;
        }
        if !chars[i]
            .to_lowercase()
            .eq(std::iter::once(query[wanted - 1]))
        {
            continue;
        }
        score += 1;
        if previous == Some(i + 1) {
            score += 4;
        }
        let word_start = i == 0
            || matches!(chars[i - 1], '/' | '_' | '-' | '.' | ' ')
            || (chars[i].is_uppercase() && chars[i - 1].is_lowercase());
        if word_start {
            score += 3;
        }
        if i >= name_start {
            score += 2;
        }
        previous = Some(i);
        wanted -= 1;
    }
    (wanted == 0).then_some(score)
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
}
