//! The branch on `origin` that a session's branch follows. Without it a pushed branch counts as
//! never pushed where it lands, and is renamed away from its pull request.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::refs::{Refs, move_back, move_ref, moved_by, value_of};
use super::settings::{Setting, Settings};
use super::{HEADS, is_object_id, run, trimmed};
use crate::git;
use crate::worktrees;

const MERGE: &str = "merge";
pub(super) const ORIGIN: &str = "refs/remotes/origin/";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Upstream {
    /// A fingerprint of `origin`'s address, which itself can hold a login.
    #[serde(default)]
    origin: String,
    /// Its name on `origin`.
    branch: String,
    /// Where it was when last fetched; `None` when it is gone from there.
    pub(super) tip: Option<String>,
}

/// A landing's move of `origin/<upstream>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Fetched {
    reference: String,
    to: String,
    was: Option<String>,
}

/// A branch, what it follows and `origin`'s default branch, all of one moment.
#[derive(Default)]
pub(super) struct Tips {
    /// The branch's newest commit.
    pub(super) head: Option<String>,
    /// The remote, and the branch's name there.
    follows: Option<(String, String)>,
    tip: Option<String>,
    /// Such as `origin/main`.
    pub(super) base: Option<String>,
}

pub(super) async fn tips_of(folder: &Path, common: &Path, branch: &str) -> anyhow::Result<Tips> {
    let format = [
        "%(refname)",
        "%(objectname)",
        "%(symref)",
        "%(upstream:remotename)",
        "%(upstream:remoteref)",
        "%(upstream)",
    ];
    let format = format!("--format={}", format.join("%00"));
    let branch = format!("{HEADS}{branch}");
    let args = ["for-each-ref", &format, &branch, ORIGIN];
    let said = String::from_utf8_lossy(&git::run(folder, &args).await?).into_owned();
    let refs: Vec<[&str; 6]> = said
        .lines()
        .filter_map(|line| line.split('\0').collect::<Vec<_>>().try_into().ok())
        .collect();
    let of = |name: &str| refs.iter().find(|it| it[0] == name);
    let mut tips = Tips::default();
    if let Some([_, id, _, remote, there, here]) = of(&branch) {
        tips.head = Some((*id).to_owned());
        tips.follows = Some(((*remote).to_owned(), (*there).to_owned()));
        tips.tip = match of(here) {
            Some(it) => Some(it[1].to_owned()),
            None if here.is_empty() || here.starts_with(ORIGIN) => None,
            None => value_of(folder, here).await?,
        };
    }
    let base = of(&format!("{ORIGIN}HEAD")).and_then(|it| it[2].strip_prefix("refs/remotes/"));
    tips.base = match base {
        Some(base) => Some(base.to_owned()),
        // Git does not list it while the branch it names is gone. Its file tells that it is there,
        // except where refs are kept in tables.
        None if common.join(ORIGIN).join("HEAD").exists() || common.join("reftable").exists() => {
            worktrees::origin_head(folder).await?
        }
        None => None,
    };
    Ok(tips)
}

/// What the branch follows, when that is on `origin`.
pub(super) async fn upstream_of(folder: &Path, tips: Tips) -> anyhow::Result<Option<Upstream>> {
    let Some((remote, there)) = tips.follows else {
        return Ok(None);
    };
    let Some(name) = there.strip_prefix(HEADS).filter(|_| remote == "origin") else {
        return Ok(None);
    };
    let Some(origin) = origin_of(folder).await? else {
        return Ok(None);
    };
    Ok(Some(Upstream {
        origin,
        branch: name.to_owned(),
        tip: tips.tip,
    }))
}

async fn origin_of(repo: &Path) -> anyhow::Result<Option<String>> {
    let args = ["remote", "get-url", "origin"];
    let said = git::output(repo, &args).await?;
    // Exits 2 when there is none.
    if said.status.code() == Some(2) {
        return Ok(None);
    }
    git::succeeded(repo, &args, said.status, &said.stderr)?;
    let address = trimmed(&said.stdout);
    let place = without_login(&address);
    let hashed = run(repo, &["hash-object", "--stdin"], place.as_bytes(), &[]).await?;
    Ok(Some(trimmed(&hashed)))
}

/// An address by what it leads to: without a login, and without a `.git` or `/` at the end.
fn without_login(address: &str) -> String {
    let (scheme, rest) = match address.split_once("://") {
        Some((scheme, rest)) => (format!("{scheme}://"), rest),
        None => (String::new(), address),
    };
    let host = rest.find('/').unwrap_or(rest.len());
    let rest = match rest[..host].rfind('@') {
        Some(at) => &rest[at + 1..],
        None => rest,
    };
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    format!("{scheme}{}", rest.trim_end_matches('/'))
}

/// Decides what has to change for the branch now called `now`, changing nothing. Nothing where
/// `origin` is another one, or there is none.
pub(super) async fn plan(
    repo: &Path,
    refs: &Refs,
    settings: &Settings,
    now: &str,
    upstream: Option<Upstream>,
) -> anyhow::Result<(Vec<Setting>, Option<Fetched>)> {
    let Some(upstream) = upstream else {
        return Ok((Vec::new(), None));
    };
    if origin_of(repo).await?.as_ref() != Some(&upstream.origin) {
        return Ok((Vec::new(), None));
    }
    let there = format!("{HEADS}{}", upstream.branch);
    anyhow::ensure!(
        git::is_ref_name(&there),
        "{:?} is not a branch name",
        upstream.branch
    );
    let fetched = match upstream.tip {
        Some(tip) => fetched(repo, refs, &upstream.branch, tip).await?,
        None => None,
    };
    let wanted = [("remote", "origin"), (MERGE, &there)];
    Ok((settings.plan(now, &wanted)?, fetched))
}

/// Only forward: the receiving device may have fetched more recently than the sending one.
async fn fetched(
    repo: &Path,
    refs: &Refs,
    name: &str,
    to: String,
) -> anyhow::Result<Option<Fetched>> {
    anyhow::ensure!(is_object_id(&to), "{to:?} is not a commit id");
    let reference = format!("{ORIGIN}{name}");
    let Some(was) = refs.value_of(&reference).cloned() else {
        // One left from a branch long gone can be in the way: `fix` beside `fix/a`, or on Windows
        // `Fix`. Its place is for the next fetch to clear.
        let wanted = format!("{}/", name.to_lowercase());
        let blocked = refs.below(ORIGIN).iter().any(|known| {
            let known = format!("{}/", known.to_lowercase());
            known.starts_with(&wanted) || wanted.starts_with(&known)
        });
        return Ok((!blocked).then_some(Fetched {
            reference,
            to,
            was: None,
        }));
    };
    let forward = was != to && worktrees::is_ancestor(repo, &was, &to).await?;
    Ok(forward.then_some(Fetched {
        reference,
        to,
        was: Some(was),
    }))
}

pub(super) async fn fetch(repo: &Path, fetched: &Fetched, id: &str) -> anyhow::Result<()> {
    let Fetched { reference, to, was } = fetched;
    move_ref(repo, reference, to, was.as_deref(), id).await
}

pub(super) async fn unfetch(repo: &Path, fetched: &Fetched, id: &str) -> anyhow::Result<()> {
    let Fetched { reference, to, was } = fetched;
    if still_fetched(repo, fetched, id).await?.is_some() {
        move_back(repo, reference, was.as_deref(), to).await?;
    }
    Ok(())
}

/// The remote branch, when it is still where this landing moved it, such as `origin/topic`.
pub(super) async fn still_fetched(
    repo: &Path,
    fetched: &Fetched,
    id: &str,
) -> anyhow::Result<Option<String>> {
    let Fetched { reference, to, .. } = fetched;
    let ours = value_of(repo, reference).await?.as_ref() == Some(to)
        && moved_by(repo, reference, id).await;
    Ok(ours.then(|| reference.trim_start_matches("refs/remotes/").to_owned()))
}

/// The branch on `origin` that settings make a branch follow, such as `origin/topic`.
pub(super) fn followed(settings: &[Setting]) -> Option<String> {
    let merge = settings.iter().find(|setting| setting.key == MERGE)?;
    Some(format!("origin/{}", merge.to.strip_prefix(HEADS)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_loses_its_login_and_its_ending() {
        for (address, place) in [
            (
                "https://me:pass@example.com/a/b.git",
                "https://example.com/a/b",
            ),
            ("https://token@example.com/a/b/", "https://example.com/a/b"),
            (
                "https://example.com/a@b/c.git/",
                "https://example.com/a@b/c",
            ),
            ("git@example.com:a/b.git", "example.com:a/b"),
            ("ssh://git@example.com:22/a/b", "ssh://example.com:22/a/b"),
            ("D:/origin.git", "D:/origin"),
        ] {
            assert_eq!(without_login(address), place);
        }
    }
}
