//! Chats without a project. Each works in a folder of its own inside one that Feresa keeps, the
//! chats' project. Claude can propose to make one a project; the owner's click then makes a new
//! folder with a copy of the chat's files, and nothing of the chat goes.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use anyhow::Context;
use feresa_protocol::{
    DevicePlaceKind, OnProjectChanged, OnProjectProposalChanged, OnSessionChanged, Project,
    ProjectCreateParams, ProjectProposal, ProjectProposalState, ProjectProposeParams, RpcError,
    Session, SessionId, ThreadId,
};

use crate::git::{self, Hooks};
use crate::outside::code::hooks_in;
use crate::router::{
    bad_request, blocking, conflict, internal, no_such_chat, not_found, refuse, unavailable,
};
use crate::session_work::Working;
use crate::store::projects::{self, NewProject};
use crate::store::{now_ms, project_proposals as store, sessions};
use crate::worktrees::{self, Survey};
use crate::{Core, paths};

/// Told to the agent of every such chat.
pub(crate) const RULES: &str = include_str!("guides/chats.md");
const FOLDER: &str = "chats";
const PLAN: &str = "PLAN.md";
const LONGEST_NAME: usize = 100;
const LONGEST_PROMPT: usize = 4000;
/// Adding many files to a new repository takes longer than most of what git does.
const FIRST_COMMIT: Duration = Duration::from_secs(60);

/// The project that holds the chats, made the first time.
pub(crate) async fn project(core: &Core) -> Result<Project, RpcError> {
    if let Some(project) = core.db(|db| projects::chats(db)).await? {
        return Ok(project);
    }
    let root = core.config.data_dir.join(FOLDER);
    let folder = blocking(move || {
        let root = std::path::absolute(root)?;
        fs::create_dir_all(&root)?;
        paths::project_folder(&root.to_string_lossy())
            .map_err(|_| io::Error::other("the chats' folder cannot be used"))
    });
    let folder = folder.await?.map_err(|err| internal(err.into()))?;
    core.change(move |db, out| {
        if let Some(project) = projects::chats(db)? {
            return Ok(project);
        }
        let project = projects::insert_chats(db, &folder.path, &folder.key)?;
        out.broadcast::<OnProjectChanged>(&project);
        Ok(project)
    })
    .await
}

/// Makes the folder a new chat works in.
pub(crate) async fn new_folder(project: &Project, id: &SessionId) -> Result<PathBuf, RpcError> {
    let folder = Path::new(&project.path).join(&id.0);
    let making = folder.clone();
    blocking(move || fs::create_dir_all(making))
        .await?
        .map_err(|err| unavailable(format!("The chat's folder could not be made: {err}.")))?;
    Ok(folder)
}

/// Whether the session is a chat without a project.
pub(crate) async fn has(core: &Core, id: &SessionId) -> anyhow::Result<bool> {
    let id = id.clone();
    let found = core.store.call(move |db| {
        let session = sessions::get(db, &id)?;
        let project = match session {
            Some(session) => projects::get(db, &session.project_id)?,
            None => None,
        };
        Ok(project.is_some_and(|project| project.chats))
    });
    found.await
}

/// What the chat's folder holds that is nowhere else: all of its files, or while the project it
/// became is there those that are newer. `None` without a file.
pub(crate) async fn survey(
    core: &Core,
    id: &SessionId,
    folder: &Path,
) -> anyhow::Result<Option<Survey>> {
    let own = id.clone();
    let copied = core.store.call(move |db| sessions::copied_to(db, &own));
    let (copied, root) = (copied.await?, folder.to_path_buf());
    let looking = tokio::task::spawn_blocking(move || {
        let there = copied.filter(|(project, _)| project.is_dir());
        files_in(&root).map(|files| (files, there.map(|(_, at_ms)| at_ms)))
    });
    let (files, copied) = looking.await??;
    if files.is_empty() {
        return Ok(None);
    }
    let newer = |file: &PathBuf| copied.is_none_or(|at| changed_ms(file).is_none_or(|ms| ms > at));
    let names: Vec<String> = files
        .iter()
        .filter(|file| newer(file))
        .map(|file| file.strip_prefix(folder).unwrap_or(file))
        .map(|file| file.to_string_lossy().into_owned())
        .collect();
    let mut own = worktrees::nothing_in(folder);
    own.losses.add_files(folder, &names);
    let mut survey = worktrees::nothing_in(folder);
    survey.add(own);
    Ok(Some(survey))
}

/// When the file came or was last written, whichever is later: a copied file keeps its old time.
fn changed_ms(file: &Path) -> Option<i64> {
    let meta = fs::symlink_metadata(file).ok()?;
    let times = [meta.modified(), meta.created()];
    let ms = times.into_iter().flatten().filter_map(|time| {
        let since = time.duration_since(UNIX_EPOCH).ok()?;
        i64::try_from(since.as_millis()).ok()
    });
    ms.max()
}

/// Every file, also in the folders inside. Links are not followed and count as files.
fn files_in(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let (mut files, mut left) = (Vec::new(), vec![folder.to_path_buf()]);
    while let Some(folder) = left.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                left.push(entry.path());
            } else {
                files.push(entry.path());
            }
        }
    }
    Ok(files)
}

pub(crate) async fn propose(
    core: &Core,
    params: ProjectProposeParams,
) -> Result<ProjectProposal, RpcError> {
    let name = folder_name(&params.name)?;
    let prompt = params.prompt.trim().to_owned();
    if prompt.is_empty() || prompt.chars().count() > LONGEST_PROMPT {
        return Err(bad_request(format!(
            "The first message needs a text of at most {LONGEST_PROMPT} characters. What was decided belongs in {PLAN}."
        )));
    }
    let (session, _working) = chat(core, &params.thread_id).await?;
    let plan = Path::new(&session.workdir).join(PLAN);
    let written = blocking(move || fs::metadata(plan).is_ok_and(|it| it.is_file() && it.len() > 0));
    if !written.await? {
        return Err(conflict(format!(
            "Write {PLAN} in {} first, with everything that was decided.",
            session.workdir
        )));
    }
    let proposal = core
        .change(move |db, out| {
            for mut before in store::open_of(db, &params.thread_id)? {
                before.state = ProjectProposalState::Replaced;
                store::save(db, &mut before)?;
                out.broadcast::<OnProjectProposalChanged>(&before);
            }
            let mut proposal = ProjectProposal {
                id: store::new_id()?,
                revision: 0,
                thread_id: params.thread_id,
                name,
                prompt,
                state: ProjectProposalState::Open,
                parent: String::new(),
                files: Vec::new(),
                project_id: None,
                path: None,
            };
            store::save(db, &mut proposal)?;
            Ok(proposal)
        })
        .await?;
    shown(core, proposal).await
}

pub(crate) async fn get(core: &Core, id: String) -> Result<ProjectProposal, RpcError> {
    let found = core.db(move |db| store::get(db, &id)).await?;
    shown(core, found.ok_or_else(gone)?).await
}

pub(crate) async fn is_open(core: &Core, id: String) -> Result<bool, RpcError> {
    let found = core.db(move |db| store::get(db, &id)).await?;
    Ok(open(found).is_ok())
}

pub(crate) async fn dismiss(core: &Core, id: String) -> Result<ProjectProposal, RpcError> {
    let closed = core.change(move |db, out| {
        let mut proposal = open(store::get(db, &id)?).map_err(refuse)?;
        proposal.state = ProjectProposalState::Dismissed;
        store::save(db, &mut proposal)?;
        out.broadcast::<OnProjectProposalChanged>(&proposal);
        Ok(proposal)
    });
    shown(core, closed.await?).await
}

pub(crate) async fn create(
    core: &Core,
    params: ProjectCreateParams,
) -> Result<ProjectProposal, RpcError> {
    let ProjectCreateParams {
        proposal_id: id,
        name,
        parent,
        git: with_git,
    } = params;
    let name = folder_name(&name)?;
    // A delete of the chat waits for this and then looks at its files again.
    let _removing = core.worktree_removals.lock().await;
    let asked = id.clone();
    let proposal = open(core.db(move |db| store::get(db, &asked)).await?)?;
    let (session, _working) = chat(core, &proposal.thread_id).await?;
    let parent = PathBuf::from(parent.trim());
    let folder = parent.join(&name);
    let making = (parent, folder.clone(), core.config.data_dir.clone());
    blocking(move || new_project_folder(&making.0, &making.1, &making.2)).await??;
    let made = fill(core, id, &session, name, &folder, with_git).await;
    if made.is_err() {
        // Made just now by this call, so everything in it is a copy.
        let left = folder.clone();
        if let Err(err) = blocking(move || fs::remove_dir_all(left)).await? {
            tracing::error!("{} could not be taken back: {err}", folder.display());
        }
    }
    shown(core, made?).await
}

/// Makes the folder, which must not be there yet.
fn new_project_folder(parent: &Path, folder: &Path, data_dir: &Path) -> Result<(), RpcError> {
    if !parent.is_absolute() || !parent.is_dir() {
        return Err(not_found(format!(
            "There is no folder {}. Choose another one.",
            parent.display()
        )));
    }
    let key = worktrees::path_key;
    if format!("{}/", key(folder)).starts_with(&format!("{}/", key(data_dir))) {
        return Err(bad_request(
            "That folder is Feresa's own. Choose another one.",
        ));
    }
    fs::create_dir(folder).map_err(|err| match err.kind() {
        io::ErrorKind::AlreadyExists => conflict(format!(
            "{} is there already. Choose another name or folder.",
            folder.display()
        )),
        _ => unavailable(format!("{} could not be made: {err}.", folder.display())),
    })
}

/// Copies the chat's files into the new folder and adds it as a project.
async fn fill(
    core: &Core,
    id: String,
    session: &Session,
    name: String,
    folder: &Path,
    with_git: bool,
) -> Result<ProjectProposal, RpcError> {
    let at_ms = now_ms();
    let (from, to) = (PathBuf::from(&session.workdir), folder.to_path_buf());
    blocking(move || copy(&from, &to))
        .await?
        .map_err(|err| unavailable(format!("The chat's files could not be copied: {err}.")))?;
    if with_git && !git::is_repo(folder) {
        let hooks = hooks_in(core, &session.id, Path::new(&session.workdir)).await;
        first_commit(folder, hooks).await.map_err(|err| {
            unavailable(format!(
                "Git could not make the repository: {err:#}. Untick git to go on without it."
            ))
        })?;
    }
    let made = folder.to_path_buf();
    let (found, is_git) = blocking(move || {
        let found = paths::project_folder(&made.to_string_lossy());
        (found, git::is_repo(&made))
    })
    .await?;
    let found = found.map_err(|_| unavailable("The new folder cannot be read."))?;
    let github = match is_git {
        true => git::github_origin(folder).await,
        false => None,
    };
    let session = session.id.clone();
    core.change(move |db, out| {
        let tx = db.transaction()?;
        let mut proposal = open(store::get(&tx, &id)?).map_err(refuse)?;
        let new = NewProject {
            name: name.clone(),
            path: found.path,
            path_key: found.key,
            is_git,
            github,
        };
        let taken = || refuse(conflict(format!("{name} is already a project in Feresa.")));
        let project = projects::insert(&tx, new)?.ok_or_else(taken)?;
        let chat = sessions::set_became(&tx, &session, &project, at_ms)?;
        proposal.state = ProjectProposalState::Created;
        proposal.name.clone_from(&project.name);
        proposal.project_id = Some(project.id.clone());
        proposal.path = Some(project.path.clone());
        store::save(&tx, &mut proposal)?;
        tx.commit()?;
        out.broadcast::<OnProjectChanged>(&project);
        out.broadcast::<OnSessionChanged>(&chat.context("the chat vanished")?);
        out.broadcast::<OnProjectProposalChanged>(&proposal);
        Ok(proposal)
    })
    .await
}

/// Links are left out, as they can lead anywhere.
fn copy(from: &Path, to: &Path) -> io::Result<()> {
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (kind, target) = (entry.file_type()?, to.join(entry.file_name()));
        if kind.is_dir() {
            fs::create_dir(&target)?;
            copy(&entry.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// A worktree starts from a commit, so the repository begins with one.
async fn first_commit(folder: &Path, hooks: Hooks) -> anyhow::Result<()> {
    let run = async |args: &[&str]| {
        git::with_hooks(hooks, git::run_within(folder, args, FIRST_COMMIT)).await
    };
    run(&["init", "--quiet", "-b", "main"]).await?;
    run(&["add", "--all"]).await?;
    let mut commit = vec!["commit", "--quiet", "-m", "Start with the plan"];
    // Git refuses to commit on a PC where nobody has told it a name.
    if run(&["config", "user.email"]).await.is_err() {
        let nobody = [
            "-c",
            "user.name=Feresa",
            "-c",
            "user.email=feresa@localhost",
        ];
        commit.splice(0..0, nobody);
    }
    run(&commit).await?;
    Ok(())
}

/// The session of a chat without a project, held while something is done for it.
async fn chat(core: &Core, thread: &ThreadId) -> Result<(Session, Working), RpcError> {
    let thread = core.chat(thread).await?;
    let (session, working) = core.work_in(&thread.session_id).await?;
    if !core.project(&session.project_id).await?.chats {
        return Err(conflict("This chat belongs to a project already."));
    }
    Ok((session, working))
}

fn open(found: Option<ProjectProposal>) -> Result<ProjectProposal, RpcError> {
    let proposal = found.ok_or_else(gone)?;
    match proposal.state {
        ProjectProposalState::Open => Ok(proposal),
        ProjectProposalState::Created => Err(conflict("This project is created already.")),
        ProjectProposalState::Dismissed | ProjectProposalState::Replaced => {
            Err(conflict("This card is closed."))
        }
    }
}

fn gone() -> RpcError {
    not_found("This card is no longer kept.")
}

/// With the files there now, and the folder a new project would go in.
async fn shown(core: &Core, proposal: ProjectProposal) -> Result<ProjectProposal, RpcError> {
    let thread = proposal.thread_id.clone();
    let (all, session) = core
        .db(move |db| {
            let thread =
                crate::store::threads::get(db, &thread)?.ok_or_else(|| refuse(no_such_chat()))?;
            Ok((projects::list(db)?, sessions::get(db, &thread.session_id)?))
        })
        .await?;
    let folder = session
        .filter(|_| proposal.state == ProjectProposalState::Open)
        .map(|session| PathBuf::from(session.workdir));
    blocking(move || ProjectProposal {
        parent: parent_of_newest(all).to_string_lossy().into_owned(),
        files: folder.map(|folder| names_in(&folder)).unwrap_or_default(),
        ..proposal
    })
    .await
}

/// Where the owner's newest project is kept, or else their own folder.
fn parent_of_newest(mut all: Vec<Project>) -> PathBuf {
    all.retain(|project| !project.chats);
    all.sort_by_key(|project| std::cmp::Reverse(project.created_ms));
    let mut parents = all
        .iter()
        .filter_map(|project| Path::new(&project.path).parent());
    let parent = parents.find(|parent| parent.is_dir());
    parent.map_or_else(
        || paths::place(DevicePlaceKind::Home).unwrap_or_default(),
        Path::to_path_buf,
    )
}

/// The plan first, then the rest by name.
fn names_in(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut names: Vec<String> = entries
        .filter_map(|entry| {
            let (kind, name) = (entry.file_type().ok()?, entry.file_name());
            let name = name.to_string_lossy();
            match (kind.is_dir(), kind.is_file()) {
                (true, _) => Some(format!("{name}/")),
                (_, true) => Some(name.into_owned()),
                _ => None,
            }
        })
        .collect();
    names.sort_by_key(|name| (name != PLAN, name.to_lowercase()));
    names
}

/// The name as a folder on Windows and a Mac can have it.
fn folder_name(name: &str) -> Result<String, RpcError> {
    let name = name.trim();
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let numbered = |port: &str| {
        let number = stem.get(port.len()..).filter(|_| {
            stem.get(..port.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(port))
        });
        number.is_some_and(|n| n.len() == 1 && n.chars().all(|c| c.is_ascii_digit()))
    };
    let of_windows = ["con", "prn", "aux", "nul"]
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device))
        || numbered("com")
        || numbered("lpt");
    let odd = |c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c);
    if name.is_empty() {
        return Err(bad_request("Give the project a name."));
    }
    if of_windows || name.contains(odd) || name.ends_with('.') {
        return Err(bad_request(format!("No folder can be named {name}.")));
    }
    if name.chars().count() > LONGEST_NAME {
        return Err(bad_request(format!(
            "The name has more than {LONGEST_NAME} characters."
        )));
    }
    Ok(name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_name_a_folder_can_have_is_taken() {
        for name in [
            "Tandem",
            " Tandem ",
            "Tandem 2.0",
            "console",
            "com10",
            "Café",
        ] {
            assert_eq!(folder_name(name).unwrap(), name.trim());
        }
        for name in [
            "", "  ", ".", "..", "a/b", r"a\b", "a:b", "what?", "end.", "CON", "nul.txt", "Com1",
            "a\nb",
        ] {
            assert!(folder_name(name).is_err(), "{name:?}");
        }
        assert!(folder_name(&"x".repeat(LONGEST_NAME + 1)).is_err());
    }
}
