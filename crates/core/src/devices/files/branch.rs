//! The default branch of a project, here and on another device, against `origin`'s.

use std::path::Path;
use std::sync::Arc;

use feresa_protocol::{
    DefaultBranch, DefaultBranchState, DefaultBranches, DeviceDefaultBranchParams, RpcError,
};

use super::{no_answer, project_with, reachable};
use crate::Core;
use crate::moves::wire::{Answer, Ask, ProjectMarks, Reply, one_line};
use crate::moves::{latest, marks, project_like};
use crate::router::{conflict, internal};
use crate::{git, worktrees};

pub(crate) async fn compare(
    core: &Arc<Core>,
    params: DeviceDefaultBranchParams,
) -> Result<DefaultBranches, RpcError> {
    let DeviceDefaultBranchParams {
        device_id,
        project_id,
        update,
    } = params;
    let device = reachable(core, &device_id)?;
    let project = project_with(core, project_id).await?;
    let folder = Path::new(&project.path);
    let has_commits = git::is_repo(folder)
        && worktrees::commit_exists(folder, "HEAD")
            .await
            .map_err(internal)?;
    if !has_commits {
        return Err(conflict("This project has no commits to compare."));
    }
    let ask = Ask::DefaultBranch {
        called: device.name.clone(),
        project: marks(&project).await.map_err(internal)?,
        update,
    };
    let (here, there) = tokio::join!(
        one_at_a_time(core, folder, update),
        core.devices.ask(&device_id, ask)
    );
    let why = match there {
        Ok(Answer::DefaultBranch(there)) => return Ok(DefaultBranches { here, there }),
        Ok(other) => Reply::Answer(other).refusal(&device.name),
        Err(err) => {
            tracing::warn!("a comparison of default branches got no answer: {err}");
            no_answer(&device.name, &err)
        }
    };
    let there = DefaultBranch {
        branch: here.branch.clone(),
        remote: here.remote.clone(),
        state: DefaultBranchState::Unchecked { why },
    };
    Ok(DefaultBranches { here, there })
}

/// How it is in the project here that another device asks about.
pub(crate) async fn here(
    core: &Arc<Core>,
    called: &str,
    project: &ProjectMarks,
    update: bool,
) -> Answer {
    match project_like(core, &one_line(called), project).await {
        Ok(project) => {
            let folder = Path::new(&project.path);
            Answer::DefaultBranch(one_at_a_time(core, folder, update).await)
        }
        Err(why) => Answer::Refused(why),
    }
}

/// Two fetches of one branch at once would fail, and a session that lands here fetches it too.
async fn one_at_a_time(core: &Core, folder: &Path, update: bool) -> DefaultBranch {
    let turn = core.moving.repo(folder);
    let _held = turn.lock().await;
    latest::compare(folder, update).await
}
