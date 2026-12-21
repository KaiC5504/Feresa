use std::path::{Component, Path};

use feresa_protocol::{FileSearchParams, FilesExistParams, RpcError, SessionId};
use ignore::WalkBuilder;

use super::blocking;
use crate::router::{Ctx, internal, not_found};
use crate::store::sessions;

const MAX_RESULTS: u32 = 1000;
/// Enough for very large repositories; past it a search answers with what it has seen.
const MAX_WALKED: usize = 200_000;

pub(super) async fn search(ctx: Ctx, params: FileSearchParams) -> Result<Vec<String>, RpcError> {
    let workdir = workdir_of(&ctx, params.session_id).await?;
    let limit = params.limit.min(MAX_RESULTS) as usize;
    blocking(move || find(Path::new(&workdir), &params.query, limit)).await?
}

pub(super) async fn exist(ctx: Ctx, params: FilesExistParams) -> Result<Vec<bool>, RpcError> {
    let workdir = workdir_of(&ctx, params.session_id).await?;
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

async fn workdir_of(ctx: &Ctx, session_id: SessionId) -> Result<String, RpcError> {
    let session = ctx
        .core
        .store
        .call(move |db| sessions::get(db, &session_id))
        .await
        .map_err(internal)?
        .ok_or_else(|| not_found("That session does not exist."))?;
    Ok(session.workdir)
}

/// Files under `root` whose path, with `/` between folders, holds the query's characters in
/// order, ignoring case; best match first.
fn find(root: &Path, query: &str, limit: usize) -> Result<Vec<String>, RpcError> {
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
    let mut found: Vec<(u32, String)> = Vec::new();
    for entry in walker.take(MAX_WALKED).flatten() {
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let Some(path) = entry
            .path()
            .strip_prefix(root)
            .ok()
            .and_then(|path| path.to_str())
        else {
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
