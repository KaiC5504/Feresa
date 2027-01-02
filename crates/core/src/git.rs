use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::{ExitStatus, Output, Stdio};
use std::time::Duration;

use anyhow::Context;
use feresa_agents::spawn_alone;
use feresa_protocol::GithubRepo;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Child;

use crate::meanwhile::{Moment, reached};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Tests run on debug builds, on machines so busy that Git alone can take longer than that to start.
pub(crate) const GIT_TIMEOUT: Duration =
    Duration::from_secs(if cfg!(debug_assertions) { 120 } else { 10 });

pub(crate) fn is_repo(folder: &Path) -> bool {
    folder.join(".git").exists()
}

/// The GitHub repository `origin` points at; `None` when git fails or `origin` is elsewhere.
pub(crate) async fn github_origin(folder: &Path) -> Option<GithubRepo> {
    let address = answer(output(folder, &["remote", "get-url", "origin"]).await)?;
    parse_github_url(&address)
}

/// The branch checked out in `folder`, or the short commit id when HEAD is detached; `None`
/// outside a repository.
pub(crate) async fn current_branch(folder: &Path) -> Option<String> {
    if let Some(branch) = branch(folder).await {
        return Some(branch);
    }
    answer(output(folder, &["rev-parse", "--short", "HEAD"]).await)
}

/// Whether git would take this as the name of a branch or other ref, by the rules of `git
/// check-ref-format --allow-onelevel`; a commit's id is one too. It can be no option of git's.
pub(crate) fn is_ref_name(name: &str) -> bool {
    let bad = |c: char| c <= ' ' || c == '\u{7f}' || r"~^:?*[\".contains(c);
    let part = |part: &str| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock");
    name.split('/').all(part)
        && !name.contains(bad)
        && !name.contains("..")
        && !name.contains("@{")
        && !name.starts_with('-')
        && !name.ends_with('.')
        && name != "@"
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

tokio::task_local! {
    static LIMIT: Duration;
    static HOOKS: Hooks;
}

/// Gives every git that `work` runs another time limit than the usual one.
pub(crate) async fn with_limit<T>(limit: Duration, work: impl Future<Output = T>) -> T {
    LIMIT.scope(limit, work).await
}

fn usual_limit() -> Duration {
    LIMIT.try_with(|limit| *limit).unwrap_or(GIT_TIMEOUT)
}

/// Whether git runs the hooks of the repository it works in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hooks {
    /// The owner may count on them here, and no stranger's code is there that they have not allowed.
    On,
    Off,
}

/// Lets every git that `work` runs start hooks, or not. Any other git of Feresa's starts none: a
/// project can keep them among its files, so in a session with a stranger's code they can be
/// theirs, and even a refreshed index or a moved branch runs one.
pub(crate) async fn with_hooks<T>(hooks: Hooks, work: impl Future<Output = T>) -> T {
    HOOKS.scope(hooks, work).await
}

/// The second can name a program of the project too, which git starts as it looks for changes.
const NO_HOOKS: [&str; 4] = [
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "core.fsmonitor=false",
];

/// Runs git in `folder` with a time limit and no console window. Fails when git cannot start
/// or runs too long; whether git itself succeeded is in the output's status.
pub(crate) async fn output(folder: &Path, args: &[&str]) -> anyhow::Result<Output> {
    output_with(folder, args, &Extra::default()).await
}

/// `output` with its own time limit, for git that talks to a remote.
pub(crate) async fn output_within(
    folder: &Path,
    args: &[&str],
    limit: Duration,
) -> anyhow::Result<Output> {
    with_limit(limit, output(folder, args)).await
}

/// What a git command can be given besides its arguments.
pub(crate) struct Extra<'a> {
    pub limit: Duration,
    pub stdin: &'a [u8],
    pub env: &'a [(&'a str, &'a OsStr)],
}

impl Default for Extra<'_> {
    fn default() -> Self {
        Self {
            limit: usual_limit(),
            stdin: &[],
            env: &[],
        }
    }
}

pub(crate) async fn output_with(
    folder: &Path,
    args: &[&str],
    extra: &Extra<'_>,
) -> anyhow::Result<Output> {
    reached(Moment::Git).await;
    let mut command = command(folder, args);
    command.envs(extra.env.iter().copied());
    if !extra.stdin.is_empty() {
        command.stdin(Stdio::piped());
    }
    let mut git = spawn_alone(&mut command).context("cannot run git")?;
    let stdin = git.stdin.take();
    let feed = async {
        if let Some(mut stdin) = stdin {
            // A git that fails stops reading; its exit status and what it said tell why.
            let _ = stdin.write_all(extra.stdin).await;
        }
    };
    let both = async { tokio::join!(feed, git.wait_with_output()).1 };
    match tokio::time::timeout(extra.limit, both).await {
        Ok(output) => output.context("cannot run git"),
        Err(_) => Err(too_slow(args, extra.limit)),
    }
}

fn start(folder: &Path, args: &[&str]) -> anyhow::Result<Child> {
    spawn_alone(&mut command(folder, args)).context("cannot run git")
}

fn command(folder: &Path, args: &[&str]) -> tokio::process::Command {
    let mut git = tokio::process::Command::new("git");
    if HOOKS.try_with(|hooks| *hooks) != Ok(Hooks::On) {
        git.args(NO_HOOKS);
    }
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
    git
}

fn too_slow(args: &[&str], limit: Duration) -> anyhow::Error {
    anyhow::anyhow!("git {} took longer than {limit:?}", subcommand(args))
}

/// Of a command that may hold a password, as an `origin` address can, only what is safe to log.
fn subcommand<'a>(args: &[&'a str]) -> &'a str {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match *arg {
            "-c" => {
                args.next();
            }
            option if option.starts_with('-') => {}
            name => return name,
        }
    }
    ""
}

/// What git printed; fails when git does.
pub(crate) async fn run(folder: &Path, args: &[&str]) -> anyhow::Result<Vec<u8>> {
    let output = output(folder, args).await?;
    succeeded(folder, args, output.status, &output.stderr)?;
    Ok(output.stdout)
}

/// `run` for what is text, without the line end.
pub(crate) async fn text(folder: &Path, args: &[&str]) -> anyhow::Result<String> {
    let printed = run(folder, args).await?;
    Ok(String::from_utf8_lossy(&printed).trim().to_owned())
}

/// `run` with its own time limit.
pub(crate) async fn run_within(
    folder: &Path,
    args: &[&str],
    limit: Duration,
) -> anyhow::Result<Vec<u8>> {
    with_limit(limit, run(folder, args)).await
}

/// `run`, with `None` when git ends with the code `no`, by which it says that there is nothing.
pub(crate) async fn run_unless(
    folder: &Path,
    args: &[&str],
    no: i32,
) -> anyhow::Result<Option<Vec<u8>>> {
    let output = output(folder, args).await?;
    if output.status.code() == Some(no) {
        return Ok(None);
    }
    succeeded(folder, args, output.status, &output.stderr)?;
    Ok(Some(output.stdout))
}

/// The first `max` bytes of what git printed, and whether there was more. Git is ended as soon
/// as it has printed more, so output of any size takes no more memory than that.
pub(crate) async fn run_up_to(
    folder: &Path,
    args: &[&str],
    max: usize,
) -> anyhow::Result<(Vec<u8>, bool)> {
    let mut git = start(folder, args)?;
    let stdout = git.stdout.take().context("git has no output")?;
    let mut stderr = git.stderr.take().context("git has no error output")?;
    let read = async {
        let (mut printed, mut said) = (Vec::new(), Vec::new());
        let print = async {
            stdout
                .take(max as u64 + 1)
                .read_to_end(&mut printed)
                .await?;
            let more = printed.len() > max;
            if more {
                git.start_kill()?;
            }
            io::Result::Ok(more)
        };
        let (more, _) = tokio::try_join!(print, stderr.read_to_end(&mut said))?;
        let status = git.wait().await?;
        io::Result::Ok((printed, more, status, said))
    };
    let limit = usual_limit();
    let (mut printed, more, status, said) = tokio::time::timeout(limit, read)
        .await
        .map_err(|_| too_slow(args, limit))?
        .context("cannot run git")?;
    if more {
        printed.truncate(max);
    } else {
        succeeded(folder, args, status, &said)?;
    }
    Ok((printed, more))
}

pub(crate) fn succeeded(
    folder: &Path,
    args: &[&str],
    status: ExitStatus,
    stderr: &[u8],
) -> anyhow::Result<()> {
    anyhow::ensure!(
        status.success(),
        "git {} failed in {}: {}",
        subcommand(args),
        folder.display(),
        String::from_utf8_lossy(stderr).trim()
    );
    Ok(())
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

    #[tokio::test]
    async fn a_ref_name_is_what_git_takes_for_one() {
        let dir = tempfile::tempdir().unwrap();
        for (name, is) in [
            ("main", true),
            ("origin/main", true),
            ("feature/a-b_c.d", true),
            ("0123456789abcdef0123456789abcdef01234567", true),
            ("ünïcode", true),
            ("a@b", true),
            ("", false),
            ("-x", false),
            ("--fork-point", false),
            ("a b", false),
            ("a..b", false),
            ("a~1", false),
            ("a^", false),
            ("a:b", false),
            ("a?", false),
            ("a*", false),
            ("a[b", false),
            ("a\\b", false),
            ("a\tb", false),
            ("a\u{7f}", false),
            ("@", false),
            ("a@{1}", false),
            ("/a", false),
            ("a/", false),
            ("a//b", false),
            (".a", false),
            ("a/.b", false),
            ("a.lock", false),
            ("a.lock/b", false),
            ("a.", false),
        ] {
            assert_eq!(is_ref_name(name), is, "{name:?}");
            let args = ["check-ref-format", "--allow-onelevel", name];
            let said = output(dir.path(), &args).await.unwrap();
            assert_eq!(said.status.success(), is, "git and {name:?}");
        }
    }

    #[test]
    fn a_slow_git_does_not_repeat_its_arguments() {
        let url = "https://me:secret@example.com/app.git";
        let args = [
            "-c",
            "a.b=c",
            "--attr-source=x",
            "config",
            "remote.origin.url",
            url,
        ];
        let said = too_slow(&args, Duration::from_secs(10)).to_string();
        assert_eq!(said, "git config took longer than 10s");
    }

    #[tokio::test]
    async fn a_look_for_changes_starts_no_program_of_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let ran = dir.path().join("ran");
        let to = ran.to_str().unwrap().replace('\\', "/");
        let program = dir.path().join("monitor");
        std::fs::write(&program, format!("#!/bin/sh\n: > '{to}'\nexit 1\n")).unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(
            &program,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        run(dir.path(), &["init", "-q"]).await.unwrap();
        let set = ["config", "core.fsmonitor", "./monitor"];
        run(dir.path(), &set).await.unwrap();
        let status = async || run(dir.path(), &["status"]).await.unwrap();
        with_hooks(Hooks::On, status()).await;
        assert!(ran.exists(), "the program works");
        std::fs::remove_file(&ran).unwrap();
        status().await;
        assert!(!ran.exists());
    }

    #[tokio::test]
    async fn a_limit_reaches_every_git_run_within_it() {
        let here = std::env::temp_dir();
        let run = async || run(&here, &["--version"]).await;
        let slow = with_limit(Duration::ZERO, run()).await.unwrap_err();
        assert!(slow.to_string().contains("took longer than"), "{slow}");
        assert!(run().await.is_ok());
    }

    #[tokio::test]
    async fn a_failing_git_says_why_without_its_arguments() {
        let here = std::env::temp_dir();
        let args = [
            "config",
            "--file",
            "none",
            "--bad",
            "https://me:secret@example.com",
        ];
        let said = run(&here, &args).await.unwrap_err().to_string();
        assert!(said.starts_with("git config failed in "), "{said}");
        assert!(said.contains("unknown option"), "{said}");
        assert!(!said.contains("secret"), "{said}");
    }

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
