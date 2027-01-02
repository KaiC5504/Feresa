//! The Bash that belongs to the installed Git. Its `/tmp` is one folder for all its programs at
//! once: the first to start takes it from `TMP`, and it stays that while any of them runs.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, ensure};
use feresa_agents::spawn_alone;
use tokio::process::Command;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::made::holds;
use crate::patience::at_most;
use crate::worktrees::path_key;
use crate::{Core, git};

const TIMEOUT: Duration = at_most(30);

/// `None` when Git is there without it.
pub(crate) async fn find() -> anyhow::Result<Option<PathBuf>> {
    let said = git::run(&std::env::temp_dir(), &["--exec-path"]).await?;
    let programs = PathBuf::from(String::from_utf8_lossy(&said).trim());
    let mut above = programs
        .ancestors()
        .map(|folder| folder.join("bin").join("bash.exe"));
    Ok(above.find(|bash| bash.is_file()))
}

/// Whether `/tmp` is the folder now, or in it, so that any session's files can be there. Also when
/// that cannot be told.
pub(crate) async fn has_as_tmp(core: &Core, folder: &Path) -> bool {
    let told = async {
        let bash = match &core.config.git_bash {
            Some(bash) => Some(bash.clone()),
            None => find().await?,
        };
        match bash {
            Some(bash) => tmp(&bash).await.map(Some),
            None => Ok(None),
        }
    };
    match told.await {
        Ok(tmp) => tmp.is_some_and(|tmp| holds(&path_key(folder), &path_key(&tmp))),
        Err(err) => {
            tracing::warn!("cannot tell where /tmp is: {err:#}");
            true
        }
    }
}

async fn tmp(bash: &Path) -> anyhow::Result<PathBuf> {
    let mut ask = Command::new(bash);
    ask.args(["-c", "/usr/bin/cygpath -w /tmp"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .kill_on_drop(true);
    let asked = spawn_alone(&mut ask)?.wait_with_output();
    let said = tokio::time::timeout(TIMEOUT, asked)
        .await
        .context("Git Bash took too long")??;
    let folder = String::from_utf8_lossy(&said.stdout).trim().to_owned();
    ensure!(said.status.success() && !folder.is_empty(), "no answer");
    Ok(folder.into())
}
