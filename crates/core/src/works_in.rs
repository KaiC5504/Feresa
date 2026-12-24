//! Where a session in the project's own folder works: there, or in a worktree its chats made. Its
//! branch, changes and pull request are those of that place. `workdir` never moves, so what a
//! delete checks and removes does not depend on this.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use feresa_agents::driver::{HookAsk, HookPoint};
use feresa_protocol::{OnSessionChanged, Session, SessionId};
use serde_json::Value;

use crate::Core;
use crate::commands::Shell;
use crate::guard::folders_run_in;
use crate::handlers::sessions as session_handlers;
use crate::made::{self, ENTER_WORKTREE, Kind, holds, temp_dir};
use crate::store::{made as store, sessions};
use crate::worktrees::path_key;

const EXIT_WORKTREE: &str = "ExitWorktree";

/// What a call tells of where its chat works.
pub(crate) enum Step {
    Ran {
        command: String,
        shell: Shell,
        cwd: String,
    },
    Edits(PathBuf),
    Entered(PathBuf),
    Left,
}

impl Step {
    /// `None` for a subagent's call: a worktree made for one is not where the chat works.
    pub fn of(ask: &HookAsk) -> Option<Step> {
        if ask.agent_id.is_some() {
            return None;
        }
        let text = |value: &Value| value.as_str().map(str::to_owned);
        match (ask.point, ask.tool.as_str()) {
            (HookPoint::BeforeWork, _) => {
                let file = ["file_path", "notebook_path"];
                let file = file.iter().find_map(|name| text(&ask.input[*name]))?;
                Some(Step::Edits(ask.cwd.join(file)))
            }
            (HookPoint::AfterTool, ENTER_WORKTREE) => {
                text(&ask.output["worktreePath"]).map(|path| Step::Entered(path.into()))
            }
            (HookPoint::AfterTool, EXIT_WORKTREE) => Some(Step::Left),
            (HookPoint::AfterTool | HookPoint::AfterFailure, tool) => Some(Step::Ran {
                command: text(&ask.input["command"])?,
                shell: Shell::of(tool),
                cwd: ask.cwd.to_string_lossy().into_owned(),
            }),
            _ => None,
        }
    }

    /// The folder of `made` the step was in, `Some(None)` for the project's own; `None` when it
    /// does not tell.
    fn place(&self, project: &Path, made: &[PathBuf], temp: PathBuf) -> Option<Option<PathBuf>> {
        let made_at = |key: &str| {
            let around = made.iter().filter(|folder| holds(&path_key(folder), key));
            around
                .max_by_key(|folder| folder.as_os_str().len())
                .cloned()
        };
        match self {
            // A chat in a worktree still runs small commands in the project's folder.
            Step::Ran {
                command,
                shell,
                cwd,
            } => {
                let folders = folders_run_in(command, *shell, cwd, temp);
                folders.iter().rev().find_map(|key| made_at(key)).map(Some)
            }
            Step::Entered(folder) => made_at(&path_key(folder)).map(Some),
            Step::Left => Some(None),
            Step::Edits(file) => {
                let there = file.ancestors().find(|folder| folder.exists())?;
                let key = path_key(there);
                if let Some(folder) = made_at(&key) {
                    return Some(Some(folder));
                }
                let project_key = path_key(project);
                let in_another = made::read_list(project)?.into_iter().any(|worktree| {
                    worktree.key != project_key
                        && holds(&project_key, &worktree.key)
                        && holds(&worktree.key, &key)
                });
                (holds(&project_key, &key) && !in_another).then_some(None)
            }
        }
    }
}

/// Has the session show the place the step was in.
pub(crate) async fn follow(core: &Arc<Core>, id: &SessionId, step: Step) {
    match moved(core, id, step).await {
        Ok(true) => session_handlers::look_again(core, id),
        Ok(false) => {}
        Err(err) => tracing::warn!("following the chat to its worktree failed: {err:#}"),
    }
}

async fn moved(core: &Core, id: &SessionId, step: Step) -> anyhow::Result<bool> {
    let own = id.clone();
    let (session, made) = core
        .store
        .call(move |db| Ok((sessions::get(db, &own)?, store::of(db, &own)?)))
        .await?;
    let Some(session) = session.filter(|session| session.worktree.is_none()) else {
        return Ok(false);
    };
    let made: Vec<PathBuf> = made
        .into_iter()
        .filter(|row| row.kind == Kind::Worktree)
        .map(|row| row.path)
        .collect();
    if made.is_empty() && session.works_in.is_none() {
        return Ok(false);
    }
    let (own, project) = (id.clone(), PathBuf::from(&session.workdir));
    let temp = temp_dir(core, id);
    let place = tokio::task::spawn_blocking(move || {
        let mut made = made;
        made.retain(|folder| made::is_marked(folder, &own));
        step.place(&project, &made, temp)
    });
    match place.await? {
        Some(Some(folder)) => enter(core, id, folder).await,
        Some(None) => leave(core, &session).await,
        None => settle(core, &session).await,
    }
}

async fn enter(core: &Core, id: &SessionId, folder: PathBuf) -> anyhow::Result<bool> {
    let branch = made::branch_at(&folder);
    let (id, folder) = (id.clone(), folder.to_string_lossy().into_owned());
    core.commit(move |db, out| {
        let session = sessions::enter_worktree(db, &id, &folder, branch.as_deref())?;
        if let Some(session) = &session {
            tracing::info!(session = %id.0, folder, "the session works in a worktree now");
            out.broadcast::<OnSessionChanged>(session);
        }
        Ok(session.is_some())
    })
    .await
}

async fn leave(core: &Core, session: &Session) -> anyhow::Result<bool> {
    let Some(folder) = session.works_in.clone() else {
        return Ok(false);
    };
    // The branch is not known before the first list after a start.
    let left = made::branch_at(Path::new(&folder))
        .or_else(|| session.branch.clone())
        .or_else(|| session.pull.as_ref()?.head.clone());
    let branch = made::branch_at(Path::new(&session.workdir));
    let id = session.id.clone();
    core.commit(move |db, out| {
        let session =
            sessions::leave_worktree(db, &id, &folder, left.as_deref(), branch.as_deref())?;
        if let Some(session) = &session {
            tracing::info!(session = %id.0, folder, "the session left its worktree");
            out.broadcast::<OnSessionChanged>(session);
        }
        Ok(session.is_some())
    })
    .await
}

/// Has the session leave a worktree that is gone, or is not the one it made any more.
pub(crate) async fn settle(core: &Core, session: &Session) -> anyhow::Result<bool> {
    let gone = |folder: &String| !made::is_marked(Path::new(folder), &session.id);
    if session.works_in.as_ref().is_some_and(gone) {
        leave(core, session).await
    } else {
        Ok(false)
    }
}
