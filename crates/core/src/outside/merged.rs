//! Pull requests by others that were merged into the default branch, which makes their code the
//! project's own. A squash leaves no trace of the commits they came with, so GitHub is asked.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use feresa_protocol::{GithubRepo, RpcError};
use futures_util::stream::{self, StreamExt};
use tokio::time::{Instant, timeout_at};

use super::commits::{base, changes, commit, is_in, origin, whose};
use super::repo_key;
use crate::github::{self, Merge};
use crate::guard::github_repo;
use crate::store::outside::{self as store, Pull, Undecided, Whose};
use crate::{Core, git};

/// A repository, and the number of a pull request or, without one, a commit of it.
type Key = (String, String);

/// The merges that are known, which stay.
#[derive(Default)]
pub(crate) struct Merges(Mutex<HashMap<Key, Vec<Arc<Merge>>>>);

/// How many commits without a known pull request GitHub is asked about at once.
const MOST_ASKED: usize = 6;

/// What GitHub says of the merges of somebody else's code.
#[derive(Default)]
pub(super) struct Merged {
    /// Those that the default branch has, as far as it was fetched.
    here: Vec<Arc<Merge>>,
    /// There are more, which that branch does not have.
    is_elsewhere: bool,
}

/// How the code was merged into the default branch of the project in `home`; `None` while GitHub
/// gives no answer. Code of another repository tells nothing of what this project took in.
pub(super) async fn merges_of(
    core: &Core,
    home: &Path,
    pull: &Pull,
    until: Instant,
) -> anyhow::Result<Option<Merged>> {
    let own = origin(home).await;
    let Some(repo) = own.filter(|own| repo_key(own) == pull.repo) else {
        return Ok(Some(Merged::default()));
    };
    let Some(base) = base(home).await? else {
        return Ok(Some(Merged::default()));
    };
    let asked: Vec<String> = match pull.number {
        0 => {
            let heads = pull.head.split(' ').filter(|head| !head.is_empty());
            heads.take(MOST_ASKED).map(str::to_owned).collect()
        }
        number => vec![number.to_string()],
    };
    let looks = asked.into_iter().map(|what| {
        let (repo, base) = (&repo, base.as_str());
        async move { merged_as(core, home, repo, base, pull.number, what, until).await }
    });
    let answers = stream::iter(looks.collect::<Vec<_>>()).buffered(MOST_ASKED);
    let answers: Vec<Option<Merged>> = answers.collect().await;
    let mut found = Merged::default();
    for answer in answers {
        let Some(its) = answer else {
            return Ok(None);
        };
        found.is_elsewhere |= its.is_elsewhere;
        for merge in its.here {
            if !found.here.iter().any(|it| it.commit == merge.commit) {
                found.here.push(merge);
            }
        }
    }
    Ok(Some(found))
}

async fn asked(
    core: &Core,
    repo: &GithubRepo,
    number: u32,
    commit: &str,
) -> Result<Vec<Merge>, RpcError> {
    match number {
        0 => github::merged_with(core, repo, commit).await,
        number => {
            let merge = github::merged(core, repo, number).await?;
            Ok(merge.into_iter().collect())
        }
    }
}

/// `what` is the number of the pull request or, without one, a commit of it.
async fn merged_as(
    core: &Core,
    home: &Path,
    repo: &GithubRepo,
    base: &str,
    number: u32,
    what: String,
    until: Instant,
) -> Option<Merged> {
    let key = (repo_key(repo), what);
    let known = core.outside_merges.0.lock().unwrap().get(&key).cloned();
    let merges: Vec<Arc<Merge>> = match known {
        Some(merges) => merges,
        None => match timeout_at(until, asked(core, repo, number, &key.1)).await {
            Ok(Ok(merges)) => merges.into_iter().map(Arc::new).collect(),
            Ok(Err(err)) => {
                let what = &key.1;
                tracing::warn!("whether {what} is merged is not known: {}", err.message);
                return None;
            }
            Err(_) => return None,
        },
    };
    let mut found = Merged::default();
    for merge in &merges {
        match is_in(home, &merge.commit, base).await {
            true => found.here.push(merge.clone()),
            false => found.is_elsewhere = true,
        }
    }
    // A commit can still get to the default branch by another pull request than the one it is in.
    if !found.here.is_empty() || (number > 0 && !merges.is_empty()) {
        core.outside_merges.0.lock().unwrap().insert(key, merges);
    }
    Some(found)
}

/// Whether all of the code is what was merged. An older state of the pull request can have what was
/// taken out before the owner merged it, and is the project's only when nothing in it was.
pub(super) async fn is_merged(
    core: &Core,
    home: &Path,
    pull: &Pull,
    until: Instant,
) -> anyhow::Result<bool> {
    let heads: Vec<&str> = pull.head.split(' ').collect();
    if heads.contains(&"") {
        return Ok(false);
    }
    let Some(merged) = merges_of(core, home, pull, until).await? else {
        return Ok(false);
    };
    for head in &heads {
        let mut is_there = false;
        for merge in &merged.here {
            is_there = is_there || *head == merge.head || has_all(home, &merge.commit, head).await;
        }
        if !is_there {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether every file that differs at `state` from what it was made on is the same in the merge.
async fn has_all(folder: &Path, merge: &str, state: &str) -> bool {
    let look = async {
        // It fails for a state that is not in the repository or has nothing in common with it.
        let on = git::text(folder, &["merge-base", state, merge]).await?;
        let its = differing(folder, on.trim(), state).await?;
        let other = differing(folder, state, merge).await?;
        anyhow::Ok(its.is_disjoint(&other))
    };
    look.await.unwrap_or(false)
}

async fn differing(folder: &Path, a: &str, b: &str) -> anyhow::Result<HashSet<String>> {
    let args = [
        "diff-tree",
        "-r",
        "-z",
        "--name-only",
        "--no-renames",
        // A pull request can set in `.gitmodules` that Git leaves these out.
        "--ignore-submodules=none",
        a,
        b,
    ];
    let said = git::text(folder, &args).await?;
    let paths = said.split('\0').filter(|path| !path.is_empty());
    Ok(paths.map(str::to_owned).collect())
}

/// Leaves out of what the commit `one` shares with a stranger's commits what the project had
/// merged before `one` was made.
pub(super) async fn leave_out_merged(
    folder: &Path,
    home: &Path,
    one: &str,
    merged: &Merged,
    shared: &mut Vec<(String, Vec<String>)>,
) -> anyhow::Result<()> {
    for merge in &merged.here {
        if shared.is_empty() || !is_in(folder, &merge.commit, one).await {
            continue;
        }
        let there = contents(home, &merge.commit).await?;
        shared.retain(|(id, both)| {
            !merge.commits.contains(id) || !both.iter().all(|it| there.contains(it))
        });
    }
    Ok(())
}

/// What GitHub says by now of a pull request that a commit can have code of.
enum Verdict {
    /// It still does not say.
    Open,
    Theirs(Whose),
    /// The commit has nothing of it.
    Nothing,
}

/// What GitHub told in one look at several commits.
#[derive(Default)]
struct Asked {
    pulls: HashMap<(String, u32), Option<(Pull, String)>>,
    merges: HashMap<(String, u32, String), Option<Merged>>,
}

/// Looks again at the commits in the folder that are kept as this code's only because GitHub gave
/// no answer as they were made. Whether that changed whose any of them is.
pub(super) async fn decide(
    core: &Core,
    home: &Path,
    folder: &Path,
    pull: &Pull,
    until: Instant,
) -> anyhow::Result<bool> {
    let mut asked = Asked::default();
    let mut is_changed = false;
    // One can wait for what another turns out to be.
    loop {
        let (repo, number) = (pull.repo.clone(), pull.number);
        let undecided = core
            .store
            .call(move |db| store::undecided_of(db, &repo, number));
        let mut is_settled = false;
        for its in undecided.await?.chunk_by(|a, b| a.id == b.id) {
            if commit(folder, &its[0].id).await?.is_none() {
                continue;
            }
            for one in its {
                match judge(core, home, folder, one, &mut asked, until).await? {
                    Verdict::Open => continue,
                    Verdict::Theirs(whose) => {
                        let id = one.id.clone();
                        let keep = move |db: &mut rusqlite::Connection| {
                            let tx = db.transaction()?;
                            store::is_theirs(&tx, &id, &whose)?;
                            Ok(tx.commit()?)
                        };
                        core.store.call(keep).await?;
                        is_settled = true;
                        break;
                    }
                    Verdict::Nothing => rule_out(core, folder, one).await?,
                }
                is_settled = true;
            }
        }
        if !is_settled {
            return Ok(is_changed);
        }
        is_changed = true;
    }
}

async fn rule_out(core: &Core, folder: &Path, one: &Undecided) -> anyhow::Result<()> {
    let it = one.clone();
    let forget = move |db: &mut rusqlite::Connection| {
        let tx = db.transaction()?;
        store::rule_out(&tx, &it)?;
        Ok(tx.commit()?)
    };
    core.store.call(forget).await?;
    let below = whose(core, folder, &one.id, None).await?.into_iter();
    let mut below = below.filter(|it| (&it.repo, it.number) == (&one.repo, one.number));
    let below = below.next().map(|it| it.head).unwrap_or_default();
    let it = one.clone();
    let stand_in = move |db: &mut rusqlite::Connection| store::stand_in(db, &it, &below);
    core.store.call(stand_in).await
}

async fn judge(
    core: &Core,
    home: &Path,
    folder: &Path,
    one: &Undecided,
    asked: &mut Asked,
    until: Instant,
) -> anyhow::Result<Verdict> {
    let own = origin(home).await;
    let is_own = own.is_some_and(|own| repo_key(&own) == one.repo);
    let mut whose = Whose {
        repo: one.repo.clone(),
        number: one.number,
        author: one.author.clone(),
    };
    let mut shared = one.shared.clone();
    if one.is_unknown {
        let Some(named) = github_repo(&one.repo).filter(|_| one.number > 0) else {
            return Ok(Verdict::Open);
        };
        let key = (one.repo.clone(), one.number);
        if !asked.pulls.contains_key(&key) {
            let look = super::code::looked_up(core, &named, one.number, is_own, until);
            asked.pulls.insert(key.clone(), look.await);
        }
        let Some((now, onto)) = &asked.pulls[&key] else {
            return Ok(Verdict::Nothing);
        };
        if now.author.is_empty() {
            return Ok(Verdict::Open);
        }
        whose.author.clone_from(&now.author);
        let its = super::code::changes_at(core, home, &one.head, one.since, now, onto, until);
        let its = its.await;
        let Some(its) = its else {
            return Ok(Verdict::Open);
        };
        let made = changes(folder, &[&one.id]).await?;
        let made = made.get(&one.id);
        for (id, its) in its {
            let is_in_it = |it: &String| made.is_some_and(|made| made.contains(it));
            let both: Vec<String> = its.into_iter().filter(is_in_it).collect();
            if !both.is_empty() {
                shared.push((id, both));
            }
        }
    }
    let ids = one.open.clone();
    let known = move |db: &mut rusqlite::Connection| {
        let undecided = store::undecided_among(db, &ids)?.into_iter();
        let undecided: HashSet<String> = undecided.map(|it| it.id).collect();
        Ok((store::kept_among(db, &ids)?, undecided))
    };
    let (kept, undecided) = core.store.call(known).await?;
    shared.retain(|(id, _)| !one.open.contains(id) || kept.contains(id));
    if shared.is_empty() {
        return Ok(Verdict::Nothing);
    }
    if is_own {
        let key = (one.repo.clone(), one.number, one.head.clone());
        if !asked.merges.contains_key(&key) {
            let of = Pull {
                repo: one.repo.clone(),
                number: one.number,
                author: String::new(),
                head: one.head.clone(),
                files: None,
                changes: None,
                here: true,
                allowed: false,
            };
            let merged = merges_of(core, home, &of, until).await?;
            asked.merges.insert(key.clone(), merged);
        }
        let Some(merged) = &asked.merges[&key] else {
            return Ok(Verdict::Open);
        };
        leave_out_merged(folder, home, &one.id, merged, &mut shared).await?;
        if shared.is_empty() {
            return Ok(Verdict::Nothing);
        }
        if merged.is_elsewhere {
            return Ok(Verdict::Open);
        }
    } else if !one.is_unknown {
        return Ok(Verdict::Open);
    }
    Ok(match shared.iter().all(|(id, _)| undecided.contains(id)) {
        true => Verdict::Open,
        false => Verdict::Theirs(whose),
    })
}

/// The paths a commit has, and the ids of what is there.
async fn contents(folder: &Path, commit: &str) -> anyhow::Result<HashSet<String>> {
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
