use std::path::Path;
use std::process::{Output, Stdio};
use std::time::Duration;

use anyhow::Context;
use feresa_agents::spawn_alone;
use feresa_protocol::GithubRepo;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const GIT_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) fn is_repo(folder: &Path) -> bool {
    folder.join(".git").exists()
}

/// The GitHub repository `origin` points at; `None` when git fails or `origin` is elsewhere.
pub(crate) async fn github_origin(folder: &Path) -> Option<GithubRepo> {
    match output(folder, &["remote", "get-url", "origin"]).await {
        Ok(output) if output.status.success() => {
            parse_github_url(String::from_utf8_lossy(&output.stdout).trim())
        }
        Ok(_) => None,
        Err(err) => {
            tracing::warn!("{err:#}");
            None
        }
    }
}

/// The branch checked out in `folder`, or the short commit id when HEAD is detached; `None`
/// outside a repository.
pub(crate) async fn current_branch(folder: &Path) -> Option<String> {
    if let Some(branch) = branch(folder).await {
        return Some(branch);
    }
    answer(output(folder, &["rev-parse", "--short", "HEAD"]).await)
}

/// The branch checked out in `folder`; `None` when HEAD is detached or outside a repository.
pub(crate) async fn branch(folder: &Path) -> Option<String> {
    answer(output(folder, &["symbolic-ref", "--short", "-q", "HEAD"]).await)
}

/// Where HEAD stands in a folder, for a caller that must not take git failing for a detached HEAD.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Head {
    Branch(String),
    Detached,
    /// git could not say, or HEAD is detached only while a rebase is under way.
    Unknown,
}

pub(crate) async fn head(folder: &Path) -> Head {
    let said = match output(folder, &["symbolic-ref", "--short", "-q", "HEAD"]).await {
        Ok(said) => said,
        Err(err) => {
            tracing::warn!("{err:#}");
            return Head::Unknown;
        }
    };
    // With `-q`, a HEAD that names no branch exits 1 and says nothing; git failing exits 128.
    match said.status.code() {
        Some(0) => Head::Branch(String::from_utf8_lossy(&said.stdout).trim().to_owned()),
        Some(1) => match answer(output(folder, &["rev-parse", "--git-dir"]).await) {
            Some(dir) if !rebasing(&folder.join(&dir)) => Head::Detached,
            _ => Head::Unknown,
        },
        _ => Head::Unknown,
    }
}

fn rebasing(git_dir: &Path) -> bool {
    git_dir.join("rebase-merge").exists() || git_dir.join("rebase-apply").exists()
}

fn answer(output: anyhow::Result<Output>) -> Option<String> {
    match output {
        Ok(output) if output.status.success() => {
            Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
        }
        Ok(_) => None,
        Err(err) => {
            tracing::warn!("{err:#}");
            None
        }
    }
}

/// Runs git in `folder` with a time limit and no console window. Fails when git cannot start
/// or runs too long; whether git itself succeeded is in the output's status.
pub(crate) async fn output(folder: &Path, args: &[&str]) -> anyhow::Result<Output> {
    output_within(folder, args, GIT_TIMEOUT).await
}

/// `output` with its own time limit, for git that talks to a remote.
pub(crate) async fn output_within(
    folder: &Path,
    args: &[&str],
    limit: Duration,
) -> anyhow::Result<Output> {
    let mut git = tokio::process::Command::new("git");
    git.arg("-C")
        .arg(folder)
        .args(args)
        // Reads in the background must not take the index lock the agent's own git commands
        // need.
        .env("GIT_OPTIONAL_LOCKS", "0")
        // Nobody is there to answer a password prompt, so a remote that wants one fails instead.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    git.creation_flags(CREATE_NO_WINDOW);
    let git = spawn_alone(&mut git).context("cannot run git")?;
    match tokio::time::timeout(limit, git.wait_with_output()).await {
        Ok(output) => output.context("cannot run git"),
        Err(_) => anyhow::bail!("git {} took longer than {limit:?}", args.join(" ")),
    }
}

/// What git printed; fails when git does.
pub(crate) async fn run(folder: &Path, args: &[&str]) -> anyhow::Result<Vec<u8>> {
    let output = output(folder, args).await?;
    anyhow::ensure!(
        output.status.success(),
        "git {} failed in {}: {}",
        args.join(" "),
        folder.display(),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output.stdout)
}

fn parse_github_url(url: &str) -> Option<GithubRepo> {
    let path = [
        "https://github.com/",
        "ssh://git@github.com/",
        "git@github.com:",
    ]
    .iter()
    .find_map(|prefix| url.strip_prefix(prefix))?;
    let path = path.strip_suffix('/').unwrap_or(path);
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, repo) = path.split_once('/')?;
    let valid = |part: &str| {
        !part.is_empty() && !part.contains(['/', ':']) && !part.contains(char::is_whitespace)
    };
    (valid(owner) && valid(repo)).then(|| GithubRepo {
        owner: owner.to_owned(),
        repo: repo.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_remote_urls_parse() {
        let widgets = Some(GithubRepo {
            owner: "acme".into(),
            repo: "widgets".into(),
        });
        for url in [
            "https://github.com/acme/widgets",
            "https://github.com/acme/widgets.git",
            "git@github.com:acme/widgets.git",
            "ssh://git@github.com/acme/widgets",
        ] {
            assert_eq!(parse_github_url(url), widgets, "{url}");
        }
        for url in [
            "https://gitlab.com/acme/widgets.git",
            "git@bitbucket.org:acme/widgets.git",
            "https://github.com/acme",
        ] {
            assert_eq!(parse_github_url(url), None, "{url}");
        }
    }
}
