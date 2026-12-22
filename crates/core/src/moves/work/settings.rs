//! A repository's own settings for one branch, `branch.<name>.<key>`. Git carries them along
//! when the branch is renamed.

use std::path::Path;

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::git;

/// What a landing sets for a branch, and how it was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Setting {
    pub(super) key: String,
    pub(super) to: String,
    pub(super) was: Option<String>,
}

/// The settings of all branches, as one look at the repository found them.
pub(super) struct Settings(Vec<(String, String)>);

impl Settings {
    pub(super) async fn read(repo: &Path) -> anyhow::Result<Self> {
        let args = ["--local", "-z", "--get-regexp", r"^branch\."];
        let said = said(repo, &args).await?.unwrap_or_default();
        Ok(Self(said.split_terminator('\0').map(pair).collect()))
    }

    /// Also answers whether the repository is a partial clone.
    pub(super) async fn read_with_partial(repo: &Path) -> anyhow::Result<(Self, bool)> {
        let keys = format!(r"{PARTIAL}|^branch\.");
        let args = ["--show-scope", "-z", "--get-regexp", &keys];
        let said = said(repo, &args).await?.unwrap_or_default();
        let said: Vec<_> = said.split_terminator('\0').collect();
        let (mut settings, mut partial) = (Vec::new(), false);
        for [scope, setting] in said.as_chunks().0 {
            let (key, value) = pair(setting);
            if !key.starts_with("branch.") {
                partial = true;
            } else if *scope == "local" {
                settings.push((key, value));
            }
        }
        Ok((Self(settings), partial))
    }

    pub(super) fn get(&self, branch: &str, key: &str) -> anyhow::Result<Option<&str>> {
        let key = format!("branch.{branch}.{key}");
        let mut values = self.0.iter().filter(|(name, _)| *name == key);
        let value = values.next().map(|(_, value)| value.as_str());
        anyhow::ensure!(values.next().is_none(), "{key} is set more than once");
        Ok(value)
    }

    pub(super) fn plan(
        &self,
        branch: &str,
        wanted: &[(&str, &str)],
    ) -> anyhow::Result<Vec<Setting>> {
        let setting = |(key, to): &(&str, &str)| {
            Ok(Setting {
                was: self.get(branch, key)?.map(str::to_owned),
                key: (*key).to_owned(),
                to: (*to).to_owned(),
            })
        };
        wanted.iter().map(setting).collect()
    }

    fn is_ours(&self, branch: &str, setting: &Setting) -> anyhow::Result<bool> {
        let Setting { key, to, was } = setting;
        Ok(was.as_ref() != Some(to) && self.get(branch, key)? == Some(to.as_str()))
    }

    /// Whether anything is still as `apply` left it.
    pub(super) fn any_ours(&self, branch: &str, settings: &[Setting]) -> anyhow::Result<bool> {
        for setting in settings {
            if self.is_ours(branch, setting)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

const PARTIAL: &str = r"^(extensions\.partialclone|remote\..*\.(promisor|partialclonefilter))$";

pub(super) async fn is_partial(repo: &Path) -> anyhow::Result<bool> {
    Ok(get(repo, &["--get-regexp", PARTIAL]).await?.is_some())
}

/// What `-z` prints for one setting. One without a value is only its key.
fn pair(setting: &str) -> (String, String) {
    let (key, value) = setting.split_once('\n').unwrap_or((setting, ""));
    (key.to_owned(), value.trim().to_owned())
}

pub(super) async fn apply(repo: &Path, branch: &str, settings: &[Setting]) -> anyhow::Result<()> {
    let now = Settings::read(repo).await?;
    for Setting { key, was, .. } in settings {
        anyhow::ensure!(
            now.get(branch, key)? == was.as_deref(),
            "the setting branch.{branch}.{key} was changed at the same moment"
        );
    }
    for Setting { key, to, was } in settings {
        if was.as_ref() != Some(to) {
            set(repo, branch, key, Some(to)).await?;
        }
    }
    Ok(())
}

/// Only those still as `apply` left them.
pub(super) async fn put_back(
    repo: &Path,
    branch: &str,
    settings: &[Setting],
) -> anyhow::Result<()> {
    let now = Settings::read(repo).await?;
    for setting in settings {
        if now.is_ours(branch, setting)? {
            set(repo, branch, &setting.key, setting.was.as_deref()).await?;
        }
    }
    Ok(())
}

/// What `git config` answers, or `None` when it is not set.
pub(super) async fn get(repo: &Path, args: &[&str]) -> anyhow::Result<Option<String>> {
    let said = said(repo, args).await?;
    Ok(said.map(|said| said.trim().to_owned()))
}

async fn said(repo: &Path, args: &[&str]) -> anyhow::Result<Option<String>> {
    let args = [&["config"], args].concat();
    let said = git::output(repo, &args).await?;
    if said.status.code() == Some(1) {
        return Ok(None);
    }
    git::succeeded(repo, &args, said.status, &said.stderr)?;
    Ok(Some(String::from_utf8_lossy(&said.stdout).into_owned()))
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
