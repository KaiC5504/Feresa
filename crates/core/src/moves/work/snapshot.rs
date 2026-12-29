//! A folder's files as they are now in one commit without the project's history, for running a command on
//! them on another device.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Context;
use uuid::Uuid;

use super::packing::{Bench, commit};
use super::refusals::{trouble_on_disk, uses_lfs};
use super::{
    LONG, entries, git_dir_of, is_object_id, nul_list, paths, run, settled, shared_by, text,
};
use crate::moves::never_sent;
use crate::{git, worktrees};

pub struct Snapshot {
    pub commit: String,
    /// The bundle's name for it.
    pub reference: String,
    /// Keys and sign-in files that are not as the last commit has them.
    pub left_out: Vec<String>,
}

/// Bundles what git does not ignore in the repository at `folder` into `out`, without what the
/// commit `have` holds. The folder of `out` is only for this. The owner's branch, index and files
/// are only read. The inner error is a
/// sentence for the owner.
pub async fn snapshot(
    folder: &Path,
    have: Option<&str>,
    out: &Path,
) -> anyhow::Result<Result<Snapshot, String>> {
    git::with_limit(LONG, async {
        let git_dir = git_dir_of(folder)?;
        let common = shared_by(&git_dir)?;
        let Ok(head) = worktrees::rev(folder, "HEAD").await else {
            return Ok(Err("This project has no commits yet.".into()));
        };
        let bench = Bench::new(folder, git_dir, &head)?;
        bench.copy_index()?;
        let listed = ["ls-files", "-v", "-s", "-z"];
        let tracked = entries(&bench.raw(Bench::COPY, &listed, &[]).await?);
        if let Some(entry) = tracked.iter().find(|entry| entry.mode == "160000") {
            return Ok(Err(format!(
                "This project has a submodule at {}, and projects with submodules cannot run elsewhere.",
                entry.path
            )));
        }
        let untracked = paths(&settled(folder, &["ls-files", "-o", "--exclude-standard", "-z"]).await?);
        if uses_lfs(folder, &common, &tracked, &untracked).await? {
            return Ok(Err(
                "This project uses Git LFS, and projects with Git LFS cannot run elsewhere.".into(),
            ));
        }
        let look = {
            let folder = folder.to_path_buf();
            let tracked: Vec<_> = tracked.into_iter().map(|entry| entry.path).collect();
            move || trouble_on_disk(&folder, &tracked, &untracked)
        };
        if let Some(reason) = tokio::task::spawn_blocking(look).await? {
            return Ok(Err(reason.replace("then move.", "then run it again.")));
        }

        // By the owner's own line-end rules, so that unchanged files need not be read again.
        let add = ["-c", "core.safecrlf=false", "add", "-A", "--", "."];
        bench.own_in(folder, Bench::COPY, &add, &[]).await?;
        let left_out = drop_keys(folder, &bench).await?;
        let tree = bench.write_tree(Bench::COPY).await?;
        let id = Uuid::now_v7();
        // Git here may have cleaned away the commit the other device still has. As its child, the new
        // one brings along only what is new.
        let mut have = have.filter(|id| is_object_id(id));
        if let Some(id) = have
            && !worktrees::commit_exists(folder, id).await?
        {
            have = None;
        }
        let commit = commit(
            folder,
            &tree,
            have.as_slice(),
            &format!("The files at run {id}"),
        )
        .await?;
        let reference = format!("refs/feresa/run/{id}");
        bundle(&common, &commit, &reference, have, out).await?;
        Ok(Ok(Snapshot {
            commit,
            reference,
            left_out,
        }))
    })
    .await
}

/// Git bundles only what has a name. It gets one in a repository beside `out` that borrows the
/// owner's objects, so that being stopped half-way leaves nothing in theirs.
async fn bundle(
    common: &Path,
    commit: &str,
    reference: &str,
    have: Option<&str>,
    out: &Path,
) -> anyhow::Result<()> {
    let names = out.with_extension("git");
    std::fs::create_dir(&names).with_context(|| format!("making {}", names.display()))?;
    settled(&names, &["init", "-q", "--bare", object_format(commit)]).await?;
    let objects = common.join("objects");
    let objects = text(dunce::simplified(&objects))?.replace('\\', "/");
    std::fs::write(
        names.join("objects/info/alternates"),
        format!("{objects}\n"),
    )?;
    settled(&names, &["update-ref", reference, commit]).await?;
    let args = ["bundle", "create", "-q", text(out)?, reference, "--stdin"];
    let not = have.map_or_else(String::new, |id| format!("^{id}\n"));
    run(&names, &args, not.as_bytes(), &[]).await?;
    Ok(())
}

fn object_format(like: &str) -> &'static str {
    match like.len() {
        64 => "--object-format=sha256",
        _ => "--object-format=sha1",
    }
}

/// Takes every key and sign-in file out of the index copy that is not exactly as committed.
async fn drop_keys(folder: &Path, bench: &Bench<'_>) -> anyhow::Result<Vec<String>> {
    let listed = ["ls-files", "-v", "-s", "-z"];
    let mut keys = entries(&bench.raw(Bench::COPY, &listed, &[]).await?);
    keys.retain(|entry| never_sent(&folder.join(&entry.path)).is_some());
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let committed = paths(&settled(folder, &["ls-tree", "-r", "-z", "HEAD"]).await?);
    let committed: HashMap<_, _> = committed
        .iter()
        .filter_map(|entry| {
            let (about, path) = entry.split_once('\t')?;
            Some((path, about.rsplit(' ').next()?))
        })
        .collect();
    keys.retain(|entry| committed.get(entry.path.as_str()) != Some(&entry.id.as_str()));
    let keys: Vec<_> = keys.into_iter().map(|entry| entry.path).collect();
    if !keys.is_empty() {
        let drop = ["update-index", "--force-remove", "-z", "--stdin"];
        let dropped = bench.raw(Bench::COPY, &drop, &nul_list(&keys)).await;
        dropped.context("leaving the keys out")?;
    }
    Ok(keys)
}

/// Makes `folder`, a repository only for this, hold exactly the snapshot in the bundle, and leaves
/// what its git ignores, such as build output, as it is. Files that did not change keep their
/// times, so a build there goes on from the last one.
pub async fn unpack(
    folder: &Path,
    bundle: &Path,
    snapshot: &str,
    reference: &str,
) -> anyhow::Result<()> {
    git::with_limit(LONG, async {
        anyhow::ensure!(is_object_id(snapshot), "{snapshot} is no commit");
        if !git::is_repo(folder) {
            std::fs::create_dir_all(folder)
                .with_context(|| format!("making {}", folder.display()))?;
            settled(folder, &["init", "-q", object_format(snapshot)]).await?;
            for (name, value) in [
                ("core.longpaths", "true"),
                ("core.logAllRefUpdates", "false"),
                ("gc.auto", "0"),
            ] {
                settled(folder, &["config", name, value]).await?;
            }
        }
        let from = format!("+{reference}:refs/feresa/run");
        let fetch = [super::FETCH, &[text(bundle)?, &from]].concat();
        settled(folder, &fetch).await?;
        settled(folder, &["reset", "-q", "--hard", snapshot]).await?;
        settled(folder, &["clean", "-ffdq"]).await?;
        if packs(folder) > MOST_PACKS {
            settled(folder, &["gc", "-q", "--prune=now"]).await?;
        }
        Ok(())
    })
    .await
}

/// Each run brings one, and most of what the older ones hold is not used any more.
const MOST_PACKS: usize = 20;

fn packs(folder: &Path) -> usize {
    let listed = std::fs::read_dir(folder.join(".git/objects/pack"));
    listed.map_or(0, |files| {
        let files = files.flatten();
        let is_pack =
            |file: &std::fs::DirEntry| file.path().extension().is_some_and(|it| it == "pack");
        files.filter(is_pack).count()
    })
}
