//! The worktrees Claude Code makes for its subagents: whose they are, and the end of those left
//! behind. No command of the session adds them, so the subagent's own id tells whose they are.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::Context;
use feresa_protocol::SessionId;
use tokio::sync::OnceCell;

use super::remove::{Belongings, holds, inside, is_link, is_locked, leave, read};
use super::{Kind, LONG_SIZE_TIMEOUT, Listed, MARK, is_marked, list, size};
use crate::store::{sessions, threads};
use crate::worktrees::{self, path_key};
use crate::{Core, build_files, unused};

const FOLDER: &str = ".claude/worktrees";

/// Whether Claude Code gives a subagent's worktree this name.
fn is_agents(name: &str) -> bool {
    name.strip_prefix("agent-")
        .is_some_and(|id| id.len() >= 8 && id.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Whether the worktree at this path was made for a subagent, and not for the chat to work in.
pub(crate) fn is_for_agent(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    is_agents(&name) && path.parent().is_some_and(|it| it.ends_with(FOLDER))
}

/// The Claude Code that locked a subagent's worktree, by git's note of why it is locked. One that
/// was ended leaves its lock behind.
pub(super) fn locked_by(why: &str) -> Option<u32> {
    let why = why.trim().strip_prefix("claude agent agent-")?;
    let (_, id) = why.split_once("(pid ")?;
    id.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

/// Records the worktree of a subagent of the session, if it has one.
pub(crate) async fn record(core: &Core, session: &SessionId, workdir: &str, agent: &str) {
    let name = format!("agent-{agent}");
    let listed = list(Path::new(workdir)).await.unwrap_or_default();
    let its = listed
        .into_iter()
        .find(|one| is_for_agent(&one.path) && one.path.ends_with(&name));
    if let Some(its) = its
        && !is_marked(&its.path, session)
    {
        super::record(core, session, its).await;
    }
}

/// Removes the subagents' worktrees in the project that were left behind before `since` with
/// nothing in them that is not elsewhere too, and the branches Claude Code made for them.
pub(crate) async fn clear_unused(
    core: &Core,
    project: &Path,
    since: SystemTime,
) -> anyhow::Result<()> {
    // A backup lacks the newest sessions, so nobody can tell that a worktree is no session's.
    if core.restored_from_ms.is_some() {
        return Ok(());
    }
    let root = project.join(FOLDER);
    for aside in worktrees::set_aside_in(&root) {
        leave(core, aside).await?;
    }
    let main = main_branches(project).await?;
    let root = format!("{}/{FOLDER}/", path_key(project));
    let listed = list(project)
        .await
        .context("git's worktrees are unreadable")?;
    let conversations = OnceCell::new();
    for one in &listed {
        if !one.key.strip_prefix(&root).is_some_and(is_agents) || !one.path.exists() {
            continue;
        }
        let path = one.path.display();
        match remove(core, project, one, &main, since, &conversations).await {
            Ok(Ok(bytes)) => tracing::info!(%path, bytes, "removed a worktree a subagent left"),
            Ok(Err(why)) => tracing::debug!(%path, why, "a subagent's worktree stays"),
            Err(err) => tracing::warn!("{path} stays, as it cannot be checked: {err:#}"),
        }
    }
    for branch in worktrees::branches(project).await? {
        if !branch.strip_prefix("worktree-").is_some_and(is_agents)
            || worktrees::checked_out(project, &branch).await?
            || !is_in(project, &format!("refs/heads/{branch}"), &main).await?
        {
            continue;
        }
        match worktrees::delete_branch_of(project, &branch).await {
            Ok(()) => tracing::info!(branch, "deleted the merged branch of a subagent"),
            Err(err) => tracing::warn!("the branch {branch} stays: {err:#}"),
        }
    }
    Ok(())
}

/// The project's main branch, here and on `origin` as last fetched.
async fn main_branches(project: &Path) -> anyhow::Result<Vec<String>> {
    let names = match worktrees::origin_head(project).await? {
        Some(head) => vec![head.trim_start_matches("origin/").to_owned()],
        None => vec!["main".into(), "master".into()],
    };
    let mut found = Vec::new();
    for name in names {
        for place in ["refs/heads", "refs/remotes/origin"] {
            let branch = format!("{place}/{name}");
            if worktrees::commit_exists(project, &branch).await? {
                found.push(branch);
            }
        }
    }
    Ok(found)
}

async fn is_in(folder: &Path, commit: &str, branches: &[String]) -> anyhow::Result<bool> {
    for branch in branches {
        if worktrees::is_ancestor(folder, commit, branch).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// How many bytes went, or why it stays. What tells quickly comes first, as one that stays is
/// looked at again each time.
async fn remove(
    core: &Core,
    project: &Path,
    one: &Listed,
    main: &[String],
    since: SystemTime,
    conversations: &OnceCell<PathBuf>,
) -> anyhow::Result<Result<Option<u64>, &'static str>> {
    let path = &one.path;
    if let Some(why) = kept(core, one).await? {
        return Ok(Err(why));
    }
    if let Some(why) = would_lose(project, path, main).await? {
        return Ok(Err(why));
    }
    if was_used(one, since).await? {
        return Ok(Err("it was used lately"));
    }
    if is_of_unrecorded(core, one, conversations).await? {
        return Ok(Err("a session made it"));
    }
    let bytes = size(path, LONG_SIZE_TIMEOUT).await;

    let _removing = core.worktree_removals.lock().await;
    // Once more, as the checks above can take minutes.
    if let Some(why) = kept(core, one).await? {
        return Ok(Err(why));
    }
    if let Some(why) = would_lose(project, path, main).await? {
        return Ok(Err(why));
    }
    let folder = path.clone();
    let runs = move || build_files::programs::any_of(&folder, &folder);
    if unused::apart("find-programs", runs).await? {
        return Ok(Err("a program runs in it"));
    }
    // Windows renames no folder a program works in, which the look above does not find.
    let Some(aside) = worktrees::move_aside(path).await else {
        return Ok(Err("a program works in it"));
    };
    if let Err(err) = leave(core, aside.clone()).await {
        fs::rename(&aside, path)?;
        return Err(err);
    }
    worktrees::forget_worktree(project, path).await;
    Ok(Ok(bytes))
}

/// What in the worktree is nowhere else, if anything.
async fn would_lose(
    project: &Path,
    path: &Path,
    main: &[String],
) -> anyhow::Result<Option<&'static str>> {
    if !is_in(path, "HEAD", main).await? {
        return Ok(Some("its commits are not in the main branch"));
    }
    let listed = list(path).await.context("git's worktrees are unreadable")?;
    if inside(path, &listed).next().is_some() {
        return Ok(Some("another worktree is in it"));
    }
    match read(path, worktrees::survey_folder(path).await) {
        Ok(survey) if survey.losses.is_empty() => {}
        Ok(_) => return Ok(Some("it has work that is not saved")),
        Err(_) => return Ok(Some("git cannot tell what it holds")),
    }
    let (project, folder) = (project.to_path_buf(), path.to_path_buf());
    let ignored = worktrees::ignored_in(path).await?;
    let only_here = move || only_in(&project, &folder, ignored);
    let file = unused::apart("find-ignored", only_here).await?;
    Ok(file.map(|file| {
        tracing::debug!(file = %file.display(), "git ignores it, and it is nowhere else");
        "it has a file that git ignores"
    }))
}

/// Why it stays whatever it holds.
async fn kept(core: &Core, one: &Listed) -> anyhow::Result<Option<&'static str>> {
    if is_link(&one.path) {
        return Ok(Some("it is a link"));
    }
    if is_locked(&one.path) {
        return Ok(Some("it is locked"));
    }
    let (path, key) = (one.path.clone(), one.key.clone());
    let taken = core
        .store
        .call(move |db| {
            let nobody = SessionId(String::new());
            let theirs = Belongings::read(db, &nobody)?;
            let works_in = |folder: &String| holds(&key, &path_key(Path::new(folder)));
            Ok(theirs.objection(Kind::Worktree, &path, &path).is_some()
                || sessions::list(db, None)?
                    .iter()
                    .any(|session| session.works_in.as_ref().is_some_and(works_in)))
        })
        .await?;
    Ok(taken.then_some("a session has it"))
}

async fn was_used(one: &Listed, since: SystemTime) -> anyhow::Result<bool> {
    // A commit of what was there already changes only git's own files. Not its index, which git
    // also writes when somebody only looks.
    for file in ["HEAD", "logs/HEAD"] {
        match fs::metadata(one.entry.join(file)) {
            Ok(about) if about.modified()? > since => return Ok(true),
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err.into()),
            _ => {}
        }
    }
    unused::is_used(&one.path, since).await
}

/// Whether a session that is still there made the worktree before Feresa recorded such ones.
/// Claude Code keeps what a subagent wrote beside the conversation that started it.
async fn is_of_unrecorded(
    core: &Core,
    one: &Listed,
    conversations: &OnceCell<PathBuf>,
) -> anyhow::Result<bool> {
    if one.entry.join(MARK).exists() {
        return Ok(false);
    }
    let ask = async || {
        let home = core.config.claude_home.status().await?;
        anyhow::ensure!(
            home.projects_dir.is_dir(),
            "Claude Code's conversations are not to be found"
        );
        Ok(home.projects_dir)
    };
    let all = conversations.get_or_try_init(ask).await?.clone();
    let name = one.path.file_name().unwrap_or_default().to_string_lossy();
    let wrote = Path::new("subagents").join(format!("{name}.jsonl"));
    let conversations = move || {
        let mut found = Vec::new();
        for project in fs::read_dir(&all)? {
            let project = project?;
            if !project.file_type()?.is_dir() {
                continue;
            }
            for conversation in fs::read_dir(project.path())? {
                let conversation = conversation?;
                if conversation.path().join(&wrote).exists() {
                    found.push(conversation.file_name().to_string_lossy().into_owned());
                }
            }
        }
        Ok(found)
    };
    let conversations = unused::apart("find-conversation", conversations).await?;
    core.store
        .call(move |db| {
            for conversation in conversations {
                if !threads::of_conversation(db, &conversation)?.is_empty() {
                    return Ok(true);
                }
            }
            Ok(false)
        })
        .await
}

/// The first of the files git ignores in the worktree that would be lost with it: neither made
/// by a build nor the same in the project's folder.
fn only_in(project: &Path, worktree: &Path, ignored: Vec<String>) -> io::Result<Option<PathBuf>> {
    let mut left: Vec<PathBuf> = ignored.into_iter().map(PathBuf::from).collect();
    while let Some(name) = left.pop() {
        let path = worktree.join(&name);
        let about = fs::symlink_metadata(&path)?;
        if about.is_symlink() {
            continue;
        }
        if !about.is_dir() {
            if !is_generated(&path)? && !is_same(&project.join(&name), &path)? {
                return Ok(Some(path));
            }
        } else if build_files::is_cargos(&path) {
            for entry in fs::read_dir(&path)? {
                let inner = entry?.path();
                let within = name.join(inner.file_name().unwrap_or_default());
                if !build_files::is_cargos_own(&inner) {
                    left.push(within);
                } else if inner.is_dir()
                    && let Some(repo) =
                        build_files::repository_in(&inner, &build_files::profiles(&path))?
                {
                    return Ok(Some(repo));
                }
            }
        } else if is_built(&path) {
            if let Some(repo) = build_files::repository_in(&path, &[])? {
                return Ok(Some(repo));
            }
        } else {
            for entry in fs::read_dir(&path)? {
                left.push(name.join(entry?.file_name()));
            }
        }
    }
    Ok(None)
}

fn is_same(a: &Path, b: &Path) -> io::Result<bool> {
    let about = match fs::metadata(a) {
        Ok(about) => about,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err),
    };
    Ok(about.is_file() && about.len() == fs::metadata(b)?.len() && fs::read(a)? == fs::read(b)?)
}

/// Whether a tool made the folder and makes it again when it is missing.
fn is_built(folder: &Path) -> bool {
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    let beside = |file: &str| folder.with_file_name(file).is_file();
    match &*name {
        "__pycache__" => true,
        "node_modules" | "dist" | "dist-electron" | ".vite" => beside("package.json"),
        "build" | ".dart_tool" => beside("pubspec.yaml"),
        "ephemeral" => folder
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|parent| parent.eq_ignore_ascii_case("flutter")),
        _ => false,
    }
}

/// The same for a file, all of them Flutter's.
fn is_generated(file: &Path) -> io::Result<bool> {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    Ok(match &*name {
        ".flutter-plugins"
        | ".flutter-plugins-dependencies"
        | "Generated.xcconfig"
        | "flutter_export_environment.sh" => true,
        // Keys for signing can be in it too.
        "local.properties" => fs::read_to_string(file)?.lines().all(|line| {
            let line = line.trim();
            let usual = ["#", "sdk.dir=", "flutter."];
            line.is_empty() || usual.iter().any(|start| line.starts_with(start))
        }),
        name => name.starts_with("GeneratedPluginRegistrant."),
    })
}
