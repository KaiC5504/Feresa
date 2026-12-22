//! What a landing will leave on the disk, worked out before it changes anything.

use std::collections::HashSet;
use std::path::Path;

use super::packing::{Bench, Notes};
use super::{Work, differences, files_of, nul_list, paths, tree_of};
use crate::git;

/// The tree of files as they will be here: as they were sent, except that a file with nothing
/// unstaged there gets this repository's line ends when the sent ones would count as a change.
pub(super) async fn tree_here(repo: &Path, work: &Work, notes: &Notes) -> anyhow::Result<String> {
    let sent = tree_of(repo, &work.work).await?;
    let changed: HashSet<_> = notes.changed.iter().collect();
    let mut unlike_staged: Vec<String> = differences(repo, &work.staged, &work.work)
        .await?
        .into_iter()
        .filter(|(kind, path)| *kind == 'M' && !changed.contains(path))
        .map(|(_, path)| path)
        .collect();
    if unlike_staged.is_empty() {
        return Ok(sent);
    }
    let bench = Bench::new(repo).await?;
    let staged = bench.folder_of(&work.staged, &unlike_staged).await?;
    let mut wanted = unlike_staged.clone();
    wanted.extend(named(repo, &sent, ".gitattributes").await?);
    wanted.sort_unstable();
    wanted.dedup();
    let here = bench.folder_of(&work.work, &wanted).await?;
    unlike_staged.retain(|path| only_line_ends(&staged.join(path), &here.join(path)));

    bench
        .own_in(&here, "staged", &["read-tree", &work.staged], &[])
        .await?;
    let differ: HashSet<_> = bench
        .changed_in(&here, "staged")
        .await?
        .into_iter()
        .collect();
    unlike_staged.retain(|path| differ.contains(path));
    if unlike_staged.is_empty() {
        return Ok(sent);
    }
    let list = nul_list(&unlike_staged);
    let args = ["checkout-index", "-f", "-z", "--stdin"];
    bench.own_in(&here, "staged", &args, &list).await?;
    unlike_staged.retain(|path| only_line_ends(&staged.join(path), &here.join(path)));
    let list = nul_list(&unlike_staged);
    bench.raw("here", &["read-tree", &sent], &[]).await?;
    let args = ["update-index", "-z", "--stdin"];
    bench.raw_in(&here, "here", &args, &list).await?;
    bench.write_tree("here").await
}

fn only_line_ends(a: &Path, b: &Path) -> bool {
    let text = |path: &Path| {
        let bytes = std::fs::read(path).ok()?;
        let mut text = Vec::with_capacity(bytes.len());
        for (at, byte) in bytes.iter().enumerate() {
            if *byte != b'\r' || bytes.get(at + 1) != Some(&b'\n') {
                text.push(*byte);
            }
        }
        Some(text)
    };
    text(a).is_some_and(|a| Some(a) == text(b))
}

/// Which of these files git will ignore once `tree` is in the folder.
pub(super) async fn ignored_with(
    repo: &Path,
    tree: &str,
    files: &[String],
) -> anyhow::Result<HashSet<String>> {
    if files.is_empty() {
        return Ok(HashSet::new());
    }
    let bench = Bench::new(repo).await?;
    let rules = named(repo, tree, ".gitignore").await?;
    let folder = bench.folder_of(tree, &rules).await?;
    let args = ["check-ignore", "--no-index", "-z", "--stdin"];
    let said = bench
        .own_output(&folder, "none", &args, &nul_list(files))
        .await?;
    // Exits 1 when none of them is ignored.
    if said.status.code() != Some(1) {
        git::succeeded(repo, &args, said.status, &said.stderr)?;
    }
    Ok(paths(&said.stdout).into_iter().collect())
}

/// The files of this name in a tree, in any folder of it.
async fn named(repo: &Path, tree: &str, name: &str) -> anyhow::Result<Vec<String>> {
    let mut files = files_of(repo, tree).await?;
    files.retain(|path| path.rsplit('/').next() == Some(name));
    Ok(files)
}
