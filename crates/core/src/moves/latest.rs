//! Bringing the default branch up to date with `origin` on the device a session comes to, so
//! that the session does not go on there against an old one.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use anyhow::Context;
use feresa_protocol::{DefaultBranch, DefaultBranchState};

use crate::git::{self, Extra, Hooks};
use crate::worktrees;

/// A device that was off for long has much to fetch; `STALLED` ends a fetch that stands still.
const FETCHING: Duration = Duration::from_secs(5 * 60);
const STALLED: &[&str] = &[
    "-c",
    "http.lowSpeedLimit=1000",
    "-c",
    "http.lowSpeedTime=20",
];
/// A project's own `post-merge` hook counts too.
const WRITING: Duration = Duration::from_secs(5 * 60);
/// The first status of a big project, with nothing in the disk cache.
const LOOKING: Duration = Duration::from_secs(60);

/// How the default branch came out.
pub(super) struct Latest {
    /// Its name; `None` when `origin` had to be asked for it and did not answer.
    branch: Option<String>,
    /// What the owner calls `origin`.
    remote: &'static str,
    state: State,
}

enum State {
    /// There is no `origin`.
    Alone,
    UpToDate,
    /// The session itself is on it, so it is as it was sent.
    Own,
    /// Only `origin/<branch>` is up to date, and why.
    Behind(String),
    NotFetched(String),
}

/// Fetches `origin`'s default branch and fast-forwards the local one, which stays as it is with
/// commits of its own, with uncommitted changes, or when it is `own`, the session's branch.
pub(super) async fn bring_up(repo: &Path, own: Option<&str>) -> Latest {
    let mut latest = Latest::begin(repo).await;
    if let Err(err) = update(repo, own, &mut latest).await {
        tracing::error!("cannot bring the default branch up to date: {err:#}");
        latest.state = State::NotFetched("Git could not update it".into());
    }
    latest
}

/// Compares the default branch with `origin`'s, once `bring` has brought it up to date.
pub(crate) async fn compare(repo: &Path, bring: bool) -> DefaultBranch {
    let mut latest = Latest::begin(repo).await;
    let state = match stand(repo, bring, &mut latest).await {
        Ok(state) => state,
        Err(err) => {
            tracing::error!("cannot compare the default branch: {err:#}");
            DefaultBranchState::Unchecked {
                why: "Git could not compare it".into(),
            }
        }
    };
    DefaultBranch {
        branch: latest.branch,
        remote: latest.remote.into(),
        state,
    }
}

async fn stand(
    repo: &Path,
    bring: bool,
    latest: &mut Latest,
) -> anyhow::Result<DefaultBranchState> {
    if bring {
        update(repo, None, latest).await?;
    } else if let Some(branch) = fetch(repo, latest).await?
        && let Step::Held(why) = next_step(repo, &branch, latest.remote).await?
    {
        latest.state = State::Behind(why);
    }
    let held = match &latest.state {
        State::Alone => return Ok(DefaultBranchState::NoRemote),
        State::NotFetched(why) => return Ok(DefaultBranchState::Unchecked { why: why.clone() }),
        State::Behind(why) => Some(why.clone()),
        State::UpToDate | State::Own => None,
    };
    let branch = latest.branch.as_deref().context("it has no name")?;
    let (ours, theirs) = refs(branch);
    if !worktrees::commit_exists(repo, &ours).await? {
        return Ok(DefaultBranchState::Same);
    }
    let range = format!("{ours}...{theirs}");
    let args = ["rev-list", "--left-right", "--count", &range];
    let counted = git::run(repo, &args).await?;
    let counted = String::from_utf8_lossy(&counted);
    let (ahead, behind) = counted.trim().split_once('\t').context("no two counts")?;
    Ok(match (ahead.parse()?, behind.parse()?) {
        (0, 0) => DefaultBranchState::Same,
        (commits, 0) => DefaultBranchState::Ahead { commits },
        (_, commits) => DefaultBranchState::Behind { commits, held },
    })
}

/// The local branch and `origin`'s, as last fetched.
fn refs(branch: &str) -> (String, String) {
    (
        format!("refs/heads/{branch}"),
        format!("refs/remotes/origin/{branch}"),
    )
}

/// Fetches `origin`'s default branch and answers its name; `None` when `latest` says why not.
async fn fetch(repo: &Path, latest: &mut Latest) -> anyhow::Result<Option<String>> {
    // Exits 2 when there is none.
    let get_url = ["remote", "get-url", "origin"];
    let (origin, known) = tokio::try_join!(
        git::run_unless(repo, &get_url, 2),
        worktrees::origin_head(repo)
    )?;
    if origin.is_none() {
        latest.state = State::Alone;
        return Ok(None);
    }
    let known = known.and_then(|head| Some(head.strip_prefix("origin/")?.to_owned()));
    let branch = match known {
        Some(branch) => branch,
        None => {
            let args = ["ls-remote", "--symref", "origin", "HEAD"];
            let said = match ask_origin(repo, &args, latest.remote).await {
                Ok(said) => String::from_utf8_lossy(&said.stdout).into_owned(),
                Err(why) => {
                    latest.state = State::NotFetched(why);
                    return Ok(None);
                }
            };
            let named = |line: &str| {
                let name = line.strip_prefix("ref: refs/heads/")?;
                Some(name.strip_suffix("\tHEAD")?.to_owned())
            };
            let branch = said.lines().find_map(named);
            branch.context("origin names no default branch")?
        }
    };
    latest.branch = Some(branch.clone());

    let (ours, theirs) = refs(&branch);
    let spec = format!("+{ours}:{theirs}");
    let args = [
        "fetch",
        "-q",
        "--no-tags",
        "--no-write-fetch-head",
        "--no-auto-maintenance",
        "--no-recurse-submodules",
        "origin",
        &spec,
    ];
    if let Err(why) = ask_origin(repo, &args, latest.remote).await {
        latest.state = State::NotFetched(why);
        return Ok(None);
    }
    Ok(Some(branch))
}

async fn update(repo: &Path, own: Option<&str>, latest: &mut Latest) -> anyhow::Result<()> {
    let Some(branch) = fetch(repo, latest).await? else {
        return Ok(());
    };
    if let Some(own) = own
        && worktrees::same_name(repo, own, &branch).await?
    {
        latest.state = State::Own;
        return Ok(());
    }
    latest.state = match forward(repo, &branch, latest.remote).await {
        Ok(None) => State::UpToDate,
        Ok(Some(why)) => State::Behind(why),
        Err(err) => {
            tracing::error!("cannot fast-forward {branch}: {err:#}");
            State::Behind("Git could not update it".into())
        }
    };
    Ok(())
}

/// What bringing the local branch up to date takes.
enum Step {
    Nothing,
    /// It stays behind, and why.
    Held(String),
    /// Moving it, along with the folder that has it checked out.
    Move(Option<PathBuf>),
}

async fn next_step(repo: &Path, branch: &str, remote: &str) -> anyhow::Result<Step> {
    let (ours, theirs) = refs(branch);
    if !worktrees::commit_exists(repo, &ours).await?
        || worktrees::is_ancestor(repo, &theirs, &ours).await?
    {
        return Ok(Step::Nothing);
    }
    if !worktrees::is_ancestor(repo, &ours, &theirs).await? {
        return Ok(Step::Held(format!(
            "it has commits of its own that are not on {remote}"
        )));
    }
    let folder = folder_on(repo, branch).await?;
    if let Some(folder) = &folder {
        let args = ["status", "--porcelain", "--untracked-files=no"];
        let changed = git::run_within(folder, &args, LOOKING).await?;
        if !changed.is_empty() {
            let shown = dunce::simplified(folder).display();
            return Ok(Step::Held(format!("{shown} has uncommitted changes")));
        }
    }
    Ok(Step::Move(folder))
}

/// Moves the local branch forward, or answers why it stays behind.
async fn forward(repo: &Path, branch: &str, remote: &str) -> anyhow::Result<Option<String>> {
    let (ours, theirs) = refs(branch);
    let (ours, theirs) = (&*ours, &*theirs);
    let folder = match next_step(repo, branch, remote).await? {
        Step::Nothing => return Ok(None),
        Step::Held(why) => return Ok(Some(why)),
        Step::Move(folder) => folder,
    };
    let Some(folder) = folder else {
        // Unlike `update-ref`, a fetch leaves a branch alone that a rebase is under way on.
        let spec = format!("{theirs}:{ours}");
        let args = [
            "fetch",
            "-q",
            "--no-tags",
            "--no-write-fetch-head",
            ".",
            &spec,
        ];
        git::run(repo, &args).await?;
        return Ok(None);
    };
    let shown = dunce::simplified(&folder).display();
    // By default a merge writes over files that git ignores, such as a `.env`.
    let args = [
        "merge",
        "-q",
        "--ff-only",
        "--no-autostash",
        "--no-overwrite-ignore",
        theirs,
    ];
    let was = worktrees::rev(repo, ours).await?;
    let merged = git::with_hooks(Hooks::On, in_english(&folder, &args, WRITING));
    let said = match merged.await {
        Ok(merged) if merged.status.success() => return Ok(None),
        Ok(merged) => String::from_utf8_lossy(&merged.stderr).into_owned(),
        Err(err) => format!("{err:#}"),
    };
    tracing::warn!("git would not fast-forward {shown}: {}", said.trim());
    // A hook that fails or takes too long comes after the merge.
    if worktrees::is_ancestor(repo, theirs, ours).await? {
        return Ok(None);
    }
    put_back(&folder, &was, theirs).await?;
    Ok(Some(if said.contains("would be overwritten") {
        format!("files in {shown} that are not in Git are in the way")
    } else {
        format!("Git could not update {shown}")
    }))
}

/// Takes back what a merge had written before it failed, as on Windows when a program has one of
/// the files open. Git leaves those files as changes, which would hold back every later update.
/// A file that is not as the merge writes it is left alone.
async fn put_back(folder: &Path, was: &str, theirs: &str) -> anyhow::Result<()> {
    let args = ["diff-tree", "-r", "-z", "--no-renames", was, theirs];
    let listed = git::run(folder, &args).await?;
    let listed = String::from_utf8_lossy(&listed);
    let mut fields = listed.split('\0');
    let (mut gone, mut there) = (Vec::new(), Vec::new());
    // `:<mode> <mode> <id> <id> <kind>`, then the path.
    while let (Some(about), Some(path)) = (fields.next(), fields.next()) {
        let about: Vec<_> = about.split(' ').collect();
        let [_, _, _, id, kind] = about[..] else {
            anyhow::bail!("git listed a change as {about:?}");
        };
        let file = folder.join(path).symlink_metadata();
        match (kind, file) {
            ("D", Err(_)) => gone.push(path),
            ("D", Ok(_)) | (_, Err(_)) => {}
            (_, Ok(file)) if file.is_file() && !path.contains('\n') => {
                there.push((path, id, kind));
            }
            _ => {}
        }
    }
    let asked: String = there.iter().map(|it| format!("{}\n", it.0)).collect();
    let mut restore = gone;
    if !there.is_empty() {
        let args = ["hash-object", "--stdin-paths"];
        let extra = Extra {
            limit: LOOKING,
            stdin: asked.as_bytes(),
            ..Extra::default()
        };
        let said = git::output_with(folder, &args, &extra).await?;
        git::succeeded(folder, &args, said.status, &said.stderr)?;
        let now = String::from_utf8_lossy(&said.stdout);
        for ((path, id, kind), now) in there.into_iter().zip(now.lines()) {
            if now != id {
                continue;
            }
            if kind == "A" {
                std::fs::remove_file(folder.join(path))?;
            } else {
                restore.push(path);
            }
        }
    }
    if restore.is_empty() {
        return Ok(());
    }
    let restore = restore.join("\0");
    let args = ["checkout-index", "-f", "-z", "--stdin"];
    let extra = Extra {
        limit: WRITING,
        stdin: restore.as_bytes(),
        ..Extra::default()
    };
    // The index is still that of before the merge.
    let said = git::output_with(folder, &args, &extra).await?;
    git::succeeded(folder, &args, said.status, &said.stderr)
}

/// The folder that has the branch checked out.
async fn folder_on(repo: &Path, branch: &str) -> anyhow::Result<Option<PathBuf>> {
    let listed = git::run(repo, &["worktree", "list", "--porcelain", "-z"]).await?;
    let listed = String::from_utf8_lossy(&listed);
    let mut folder = None;
    for line in listed.split('\0') {
        if let Some(path) = line.strip_prefix("worktree ") {
            folder = Some(PathBuf::from(path));
        } else if let Some(on) = line.strip_prefix("branch refs/heads/")
            && worktrees::same_name(repo, on, branch).await?
        {
            return Ok(folder);
        }
    }
    Ok(None)
}

/// Runs a git command that talks to `origin`. The error says why it did not work, for the owner.
async fn ask_origin(repo: &Path, args: &[&str], remote: &str) -> Result<Output, String> {
    match in_english(repo, &[STALLED, args].concat(), FETCHING).await {
        Ok(said) if said.status.success() => Ok(said),
        Ok(said) => {
            let said = String::from_utf8_lossy(&said.stderr);
            tracing::warn!("origin could not be asked: {}", said.trim());
            Err(why_not(&said, remote))
        }
        Err(err) => {
            tracing::warn!("origin could not be asked: {err:#}");
            Err(format!("fetching it from {remote} took too long"))
        }
    }
}

/// So that what git says can be told apart.
async fn in_english(folder: &Path, args: &[&str], limit: Duration) -> anyhow::Result<Output> {
    let extra = Extra {
        limit,
        env: &[("LC_ALL", OsStr::new("C"))],
        ..Extra::default()
    };
    git::output_with(folder, args, &extra).await
}

fn why_not(said: &str, remote: &str) -> String {
    let said = said.to_lowercase();
    let any = |signs: &[&str]| signs.iter().any(|sign| said.contains(sign));
    if any(&[
        "could not read username",
        "could not read password",
        "authentication failed",
        "permission denied (",
        "error: 401",
        "error: 403",
        "repository not found",
    ]) {
        format!("it is not signed in to {remote}, or that account cannot open this project")
    } else if any(&["couldn't find remote ref"]) {
        format!("{remote} does not have that branch any more")
    } else if any(&[
        "could not resolve",
        "unable to access",
        "connect",
        "timed out",
        "does not appear to be a git repository",
    ]) {
        format!("it could not reach {remote}")
    } else {
        format!("Git could not fetch it from {remote}")
    }
}

impl Latest {
    async fn begin(repo: &Path) -> Latest {
        Latest {
            branch: None,
            remote: match git::github_origin(repo).await {
                Some(_) => "GitHub",
                None => "origin",
            },
            state: State::UpToDate,
        }
    }

    /// What the owner and Claude are told. `you` is the device, and `session` the session's
    /// branch there.
    pub(super) async fn words(&self, repo: &Path, you: &str, session: &str) -> String {
        let Latest {
            branch,
            remote,
            state,
        } = self;
        let Some(branch) = branch else {
            let why = match state {
                State::NotFetched(why) | State::Behind(why) => why,
                State::Alone => {
                    return format!(
                        "The default branch on {you} was not checked: the project there is not on GitHub."
                    );
                }
                State::UpToDate | State::Own => "Git could not update it",
            };
            return format!("The default branch on {you} may be out of date: {why}.");
        };
        let mut said = match state {
            State::NotFetched(why) => {
                return format!("{branch} on {you} may be out of date: {why}.");
            }
            State::UpToDate => format!("{branch} on {you} is up to date with {remote}."),
            State::Own | State::Alone => String::new(),
            State::Behind(why) => format!(
                "{branch} on {you} is not up to date: {why}. origin/{branch} is up to date."
            ),
        };
        let behind = match behind(repo, session, branch).await {
            Ok(behind) => behind,
            Err(err) => {
                tracing::warn!("cannot tell how far a session is behind: {err:#}");
                return match state {
                    State::Own => format!("The session works on {branch} itself."),
                    _ => said,
                };
            }
        };
        let commits = match behind {
            1 => "1 commit".to_owned(),
            n => format!("{n} commits"),
        };
        match (state, behind) {
            (State::Own, 0) => format!("{branch} on {you} is up to date with {remote}."),
            (State::Own, _) => {
                format!("The session works on {branch} itself, which is {commits} behind {remote}.")
            }
            (_, 0) => said,
            _ => {
                said.push_str(&format!(
                    " The session's branch is {commits} behind the newest {branch}."
                ));
                said
            }
        }
    }
}

/// How many commits of `origin`'s default branch the session's branch lacks.
async fn behind(repo: &Path, session: &str, branch: &str) -> anyhow::Result<u32> {
    let range = format!("refs/heads/{session}..refs/remotes/origin/{branch}");
    let count = git::run(repo, &["rev-list", "--count", &range]).await?;
    Ok(String::from_utf8_lossy(&count).trim().parse()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn git(folder: &Path, args: &[&str]) -> String {
        let who = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
        let said = git::run(folder, &[&who, args].concat()).await.unwrap();
        String::from_utf8_lossy(&said).trim().to_owned()
    }

    async fn commit(folder: &Path, file: &str, text: &str) {
        std::fs::write(folder.join(file), text).unwrap();
        git(folder, &["add", "-f", file]).await;
        git(folder, &["commit", "-q", "-m", file]).await;
    }

    /// `app`, a clone whose `main` lacks one commit of `origin`: `new.txt`, `.env` and a change
    /// to `a.txt`.
    async fn one_behind(root: &Path) -> PathBuf {
        let (origin, app) = (root.join("origin"), root.join("app"));
        std::fs::create_dir(&origin).unwrap();
        git(&origin, &["init", "-q", "--initial-branch=main"]).await;
        git(&origin, &["config", "core.autocrlf", "false"]).await;
        std::fs::write(origin.join(".gitignore"), ".env\n").unwrap();
        git(&origin, &["add", ".gitignore"]).await;
        commit(&origin, "a.txt", "first\n").await;
        let args = ["clone", "-q", "-c", "core.autocrlf=false", "origin", "app"];
        git(root, &args).await;
        std::fs::write(origin.join("new.txt"), "newest\n").unwrap();
        std::fs::write(origin.join(".env"), "KEY=theirs\n").unwrap();
        git(&origin, &["add", "-f", "new.txt", ".env"]).await;
        commit(&origin, "a.txt", "second\n").await;
        app
    }

    async fn at(repo: &Path, name: &str) -> String {
        git(repo, &["rev-parse", name]).await
    }

    #[tokio::test]
    async fn a_main_with_nothing_of_the_owners_moves_forward() {
        for (args, folder) in [
            (&["status"][..], Some("app")),
            // Not checked out anywhere.
            (&["switch", "-q", "-c", "topic"], None),
            (
                &["update-ref", "-d", "refs/remotes/origin/HEAD"],
                Some("app"),
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let app = one_behind(dir.path()).await;
            git(&app, args).await;
            std::fs::write(app.join("mine.txt"), "in nobody's way\n").unwrap();
            let latest = bring_up(&app, None).await;
            assert_eq!(
                latest.words(&app, "Laptop", "main").await,
                "main on Laptop is up to date with origin.",
                "{args:?}"
            );
            let newest = at(&dir.path().join("origin"), "main").await;
            assert_eq!(at(&app, "main").await, newest, "{args:?}");
            assert_eq!(at(&app, "origin/main").await, newest, "{args:?}");
            assert_eq!(app.join("new.txt").exists(), folder.is_some(), "{args:?}");
            assert!(app.join("mine.txt").exists());
        }
    }

    #[tokio::test]
    async fn what_the_owner_has_on_main_stays() {
        for (file, committed, why) in [
            ("a.txt", false, "{app} has uncommitted changes"),
            (
                "b.txt",
                true,
                "it has commits of its own that are not on origin",
            ),
            (
                "new.txt",
                false,
                "files in {app} that are not in Git are in the way",
            ),
            (
                ".env",
                false,
                "files in {app} that are not in Git are in the way",
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let app = one_behind(dir.path()).await;
            std::fs::write(app.join(file), "the owner's\n").unwrap();
            if committed {
                commit(&app, file, "the owner's\n").await;
            }
            let before = at(&app, "main").await;
            let latest = bring_up(&app, None).await;
            let State::Behind(said) = &latest.state else {
                panic!("{file} did not hold main back");
            };
            let folder = git(&app, &["rev-parse", "--show-toplevel"]).await;
            let shown = PathBuf::from(folder);
            let why = why.replace("{app}", &dunce::simplified(&shown).display().to_string());
            assert_eq!(*said, why);
            assert_eq!(at(&app, "main").await, before, "{file}");
            let text = std::fs::read_to_string(app.join(file)).unwrap();
            assert_eq!(text, "the owner's\n", "{file}");
            assert_eq!(
                at(&app, "origin/main").await,
                at(&dir.path().join("origin"), "main").await,
                "{file}"
            );
        }
    }

    #[tokio::test]
    async fn how_main_stands_is_told_without_moving_it() {
        use DefaultBranchState::{Ahead, Behind, NoRemote, Same, Unchecked};
        let dir = tempfile::tempdir().unwrap();
        let app = one_behind(dir.path()).await;
        let before = at(&app, "main").await;
        let state = async |bring| compare(&app, bring).await.state;
        let behind = |held: Option<String>| Behind { commits: 1, held };
        assert_eq!(state(false).await, behind(None));
        std::fs::write(app.join("a.txt"), "the owner's\n").unwrap();
        let Behind { held, .. } = state(false).await else {
            panic!("it is behind");
        };
        assert!(held.is_some_and(|why| why.ends_with("has uncommitted changes")));
        assert_eq!(at(&app, "main").await, before);

        git(&app, &["checkout", "-q", "a.txt"]).await;
        assert_eq!(state(true).await, Same);
        commit(&app, "mine.txt", "mine\n").await;
        assert_eq!(state(true).await, Ahead { commits: 1 });
        commit(&dir.path().join("origin"), "b.txt", "theirs\n").await;
        let why = "it has commits of its own that are not on origin";
        assert_eq!(state(true).await, behind(Some(why.into())));

        std::fs::rename(dir.path().join("origin"), dir.path().join("gone")).unwrap();
        let why = "it could not reach origin".into();
        assert_eq!(state(false).await, Unchecked { why });
        git(&app, &["remote", "remove", "origin"]).await;
        assert_eq!(state(false).await, NoRemote);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_folder_with_a_file_in_use_stays_whole() {
        use std::os::windows::fs::OpenOptionsExt;
        const READ_AND_WRITE: u32 = 3;
        let dir = tempfile::tempdir().unwrap();
        let app = one_behind(dir.path()).await;
        let origin = dir.path().join("origin");
        commit(&origin, "z.txt", "first\n").await;
        bring_up(&app, None).await;
        git(&origin, &["rm", "-q", "new.txt"]).await;
        commit(&origin, "a.txt", "third\n").await;
        commit(&origin, "b.txt", "added\n").await;
        commit(&origin, "z.txt", "second\n").await;
        let before = at(&app, "main").await;

        let mut open = std::fs::OpenOptions::new();
        let open = open.read(true).share_mode(READ_AND_WRITE);
        let held = open.open(app.join("z.txt")).unwrap();
        let latest = bring_up(&app, None).await;
        assert!(matches!(latest.state, State::Behind(_)));
        assert_eq!(at(&app, "main").await, before);
        assert_eq!(git(&app, &["status", "--porcelain"]).await, "");

        drop(held);
        let latest = bring_up(&app, None).await;
        assert!(matches!(latest.state, State::UpToDate));
        assert_eq!(at(&app, "main").await, at(&origin, "main").await);
        assert_eq!(git(&app, &["status", "--porcelain"]).await, "");
    }

    #[tokio::test]
    async fn a_session_on_main_itself_stays_as_it_was_sent() {
        let dir = tempfile::tempdir().unwrap();
        let app = one_behind(dir.path()).await;
        let before = at(&app, "main").await;
        let latest = bring_up(&app, Some("main")).await;
        assert_eq!(
            latest.words(&app, "Laptop", "main").await,
            "The session works on main itself, which is 1 commit behind origin."
        );
        assert_eq!(at(&app, "main").await, before);
    }

    #[tokio::test]
    async fn a_main_that_a_rebase_is_under_way_on_stays() {
        let dir = tempfile::tempdir().unwrap();
        let app = one_behind(dir.path()).await;
        git(&app, &["branch", "topic"]).await;
        let before = at(&app, "main").await;
        // Stops at once, and leaves `main` checked out nowhere.
        let editor = "sequence.editor=echo break >";
        let args = ["-c", editor, "rebase", "-q", "-i", "--root", "main"];
        git(&app, &args).await;
        assert_eq!(git(&app, &["branch", "--show-current"]).await, "");
        let latest = bring_up(&app, None).await;
        assert!(matches!(latest.state, State::Behind(_)));
        assert_eq!(at(&app, "main").await, before);
    }

    #[test]
    fn the_owner_hears_why_github_was_no_help() {
        for (said, why) in [
            (
                "fatal: could not read Username for 'https://github.com': terminal prompts disabled",
                "it is not signed in to GitHub, or that account cannot open this project",
            ),
            (
                "fatal: unable to access 'https://github.com/a/b/': The requested URL returned error: 403",
                "it is not signed in to GitHub, or that account cannot open this project",
            ),
            (
                "git@github.com: Permission denied (publickey).\nfatal: Could not read from remote repository.",
                "it is not signed in to GitHub, or that account cannot open this project",
            ),
            (
                "fatal: unable to access 'https://github.com/a/b/': Could not resolve host: github.com",
                "it could not reach GitHub",
            ),
            (
                "ssh: connect to host github.com port 22: Connection timed out",
                "it could not reach GitHub",
            ),
            (
                "fatal: couldn't find remote ref refs/heads/master",
                "GitHub does not have that branch any more",
            ),
            ("fatal: something new", "Git could not fetch it from GitHub"),
        ] {
            assert_eq!(why_not(said, "GitHub"), why, "{said}");
        }
    }
}
