//! A repository's own settings for one branch, `branch.<name>.<key>`. Git carries them along
//! when the branch is renamed.

use std::path::Path;

use anyhow::Context;
use serde::{Deserialize, Serialize};

use super::trimmed;
use crate::git;

/// What a landing sets for a branch, and how it was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Setting {
    pub(super) key: String,
    pub(super) to: String,
    pub(super) was: Option<String>,
}

pub(super) async fn plan(
    repo: &Path,
    branch: &str,
    wanted: &[(&str, &str)],
) -> anyhow::Result<Vec<Setting>> {
    let mut settings = Vec::new();
    for (key, to) in wanted {
        settings.push(Setting {
            was: read(repo, branch, key).await?,
            key: (*key).to_owned(),
            to: (*to).to_owned(),
        });
    }
    Ok(settings)
}

pub(super) async fn apply(repo: &Path, branch: &str, settings: &[Setting]) -> anyhow::Result<()> {
    for Setting { key, to, was } in settings {
        anyhow::ensure!(
            read(repo, branch, key).await? == *was,
            "the setting branch.{branch}.{key} was changed at the same moment"
        );
        if was.as_ref() != Some(to) {
            set(repo, branch, key, Some(to)).await?;
        }
    }
    Ok(())
}

/// Whether anything is still as `apply` left it.
pub(super) async fn any_ours(
    repo: &Path,
    branch: &str,
    settings: &[Setting],
) -> anyhow::Result<bool> {
    for Setting { key, to, was } in settings {
        if was.as_ref() != Some(to) && read(repo, branch, key).await?.as_ref() == Some(to) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Only those still as `apply` left them.
pub(super) async fn put_back(
    repo: &Path,
    branch: &str,
    settings: &[Setting],
) -> anyhow::Result<()> {
    for Setting { key, to, was } in settings {
        if was.as_ref() != Some(to) && read(repo, branch, key).await?.as_ref() == Some(to) {
            set(repo, branch, key, was.as_deref()).await?;
        }
    }
    Ok(())
}

pub(super) async fn read(repo: &Path, branch: &str, key: &str) -> anyhow::Result<Option<String>> {
    let key = format!("branch.{branch}.{key}");
    let value = get(repo, &["--local", "--get-all", &key]).await?;
    anyhow::ensure!(
        value
            .as_ref()
            .is_none_or(|value| value.lines().count() == 1),
        "{key} is set more than once"
    );
    Ok(value)
}

/// What `git config` answers, or `None` when it is not set.
pub(super) async fn get(repo: &Path, args: &[&str]) -> anyhow::Result<Option<String>> {
    let args = [&["config"], args].concat();
    let said = git::output(repo, &args).await?;
    if said.status.code() == Some(1) {
        return Ok(None);
    }
    git::succeeded(repo, &args, said.status, &said.stderr)?;
    Ok(Some(trimmed(&said.stdout)))
}

async fn set(repo: &Path, branch: &str, key: &str, to: Option<&str>) -> anyhow::Result<()> {
    let key = format!("branch.{branch}.{key}");
    match to {
        Some(value) => git::run(repo, &["config", "--local", &key, value]).await,
        None => git::run(repo, &["config", "--local", "--unset", &key]).await,
    }
    .with_context(|| format!("setting {key}"))?;
    Ok(())
}
