//! Pull requests by others that were merged into the default branch, which makes their code the
//! project's own. A squash leaves no trace of the commits they came with, so GitHub is asked.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use tokio::time::{Instant, timeout_at};

use super::commits::{base, is_in, origin};
use super::repo_key;
use crate::github::{self, Merge};
use crate::store::outside::Pull;
use crate::{Core, git};

/// The ones known to be merged, which they stay, by repository and number.
#[derive(Default)]
pub(crate) struct Merges(Mutex<HashMap<(String, u32), Arc<Merge>>>);

/// How the pull request was merged into the default branch of the project in `home`, as far as that
/// was fetched. One of another repository tells nothing of what this project took in.
pub(super) async fn merge_of(
    core: &Core,
    home: &Path,
    pull: &Pull,
    until: Instant,
) -> anyhow::Result<Option<Arc<Merge>>> {
    let own = origin(home).await;
    let Some(repo) = own.filter(|own| pull.number > 0 && repo_key(own) == pull.repo) else {
        return Ok(None);
    };
    let key = (pull.repo.clone(), pull.number);
    let known = core.outside_merges.0.lock().unwrap().get(&key).cloned();
    let merge = match known {
        Some(merge) => merge,
        None => match timeout_at(until, github::merged(core, &repo, pull.number)).await {
            Ok(Ok(Some(merge))) => {
                let merge = Arc::new(merge);
                let mut merges = core.outside_merges.0.lock().unwrap();
                merges.insert(key, merge.clone());
                merge
            }
            Ok(Ok(None)) | Err(_) => return Ok(None),
            Ok(Err(err)) => {
                let number = pull.number;
                tracing::warn!("whether #{number} is merged is not known: {}", err.message);
                return Ok(None);
            }
        },
    };
    let Some(base) = base(home).await? else {
        return Ok(None);
    };
    Ok(is_in(home, &merge.commit, &base).await.then_some(merge))
}

/// Whether the code is what was merged. An older state of the pull request is not: it can have what
/// was taken out before the owner merged it.
pub(super) async fn is_merged(
    core: &Core,
    home: &Path,
    pull: &Pull,
    until: Instant,
) -> anyhow::Result<bool> {
    // Of several states, one at most was merged.
    if pull.head.is_empty() || pull.head.contains(' ') {
        return Ok(false);
    }
    let merge = merge_of(core, home, pull, until).await?;
    Ok(merge.is_some_and(|merge| pull.head == merge.head))
}

/// The paths a commit has, and the ids of what is there.
pub(super) async fn contents(folder: &Path, commit: &str) -> anyhow::Result<HashSet<String>> {
    let listed = git::text(folder, &["ls-tree", "-r", "-z", "--full-tree", commit]).await?;
    let mut found = HashSet::new();
    for line in listed.split('\0') {
        let Some((what, path)) = line.split_once('\t') else {
            continue;
        };
        found.extend(what.rsplit(' ').next().map(str::to_owned));
        found.insert(path.to_owned());
    }
    Ok(found)
}
