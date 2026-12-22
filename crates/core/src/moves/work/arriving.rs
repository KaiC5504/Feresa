//! What a landing will leave on the disk, worked out before it changes anything.

use std::collections::HashSet;
use std::path::Path;

use super::packing::{Bench, Notes, Trees};
use super::{differences, files_of, git_dir_of, nul_list, paths};
use crate::git;

/// The tree of files as they will be here: as they were sent, except that a file with nothing
/// unstaged there gets this repository's line ends when the sent ones would count as a change.
/// `files` are all those that were sent.
pub(super) async fn tree_here(
    repo: &Path,
    sent: &Trees,
    files: &[String],
    notes: &Notes,
) -> anyhow::Result<String> {
    let Trees { staged, work } = sent;
    if staged == work {
        return Ok(work.clone());
    }
    let changed: HashSet<_> = notes.changed.iter().collect();
    let mut unlike_staged: Vec<String> = differences(repo, staged, work)
        .await?
        .into_iter()
        .filter(|(kind, path)| *kind == 'M' && !changed.contains(path))
        .map(|(_, path)| path)
        .collect();
    if unlike_staged.is_empty() {
        return Ok(work.clone());
    }
    let bench = Bench::new(repo, git_dir_of(repo)?, work)?;
    let before = bench.folder_of(staged, &unlike_staged).await?;
    let mut wanted = unlike_staged.clone();
    wanted.extend(named(files, ".gitattributes"));
    wanted.sort_unstable();
    wanted.dedup();
    let here = bench.folder_of(work, &wanted).await?;
    unlike_staged.retain(|path| only_line_ends(&before.join(path), &here.join(path)));

    bench.read_tree("staged", staged).await?;
    let differ: HashSet<_> = bench
        .changed_in(&here, "staged")
        .await?
        .into_iter()
        .collect();
    unlike_staged.retain(|path| differ.contains(path));
    if unlike_staged.is_empty() {
        return Ok(work.clone());
    }
    let list = nul_list(&unlike_staged);
    let args = ["checkout-index", "-f", "-z", "--stdin"];
    bench.own_in(&here, "staged", &args, &list).await?;
    unlike_staged.retain(|path| only_line_ends(&before.join(path), &here.join(path)));
    let list = nul_list(&unlike_staged);
    bench.read_tree("here", work).await?;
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
    let bench = Bench::new(repo, git_dir_of(repo)?, tree)?;
    let rules = named(&files_of(repo, tree).await?, ".gitignore");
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

/// Those of the files that have this name, in any folder.
fn named(files: &[String], name: &str) -> Vec<String> {
    let named = |path: &&String| path.rsplit('/').next() == Some(name);
    files.iter().filter(named).cloned().collect()
}
