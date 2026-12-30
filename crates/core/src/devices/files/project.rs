//! A project the other device does not have, sent there whole: its commits, as one git bundle.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context;
use feresa_protocol::{DeviceSendProjectParams, FilesSentState, OnProjectChanged, RpcError};

use super::send::{End, OnItsWay, Source, failed, so_far};
use super::{Batch, Coming, Goal, NewProject, Staging, project_with, reachable};
use crate::moves::{find_project, marks, new_project, origin_of, usable_new_folder, work};
use crate::router::{bad_request, internal};
use crate::store::projects;
use crate::{Core, awake, git};

/// The name of the bundle, which no one sees.
const BUNDLE: &str = "project.bundle";

/// Answers once the project is on its way.
pub(crate) async fn send(
    core: &Arc<Core>,
    params: DeviceSendProjectParams,
) -> Result<(), RpcError> {
    let DeviceSendProjectParams {
        device_id,
        project_id,
        folder: to,
    } = params;
    let device = reachable(core, &device_id)?;
    let mut way = OnItsWay::begin(core, device, 1, true)?;
    let project = project_with(core, project_id).await?;
    let folder = PathBuf::from(&project.path);
    if let Some(why) = work::refuse_whole(&folder).await.map_err(internal)? {
        return Err(bad_request(why));
    }
    let (origin, origin_head) = origin_of(&folder).await.map_err(internal)?;
    let new = NewProject {
        marks: marks(&project).await.map_err(internal)?,
        folder: to,
        origin,
        origin_head,
        branch: git::branch(&folder).await,
    };
    way.to = project.name;
    way.show(FilesSentState::Packing).await;
    let sending = core.clone();
    core.devices.state().mind(async move {
        let _counted = sending.devices.files.count();
        let _awake = awake::ask("Feresa is sending a project to another of your devices.");
        let went = pack_and_go(&way, &folder, new).await;
        way.over(went.map(|()| (1, Vec::new()))).await;
    });
    Ok(())
}

async fn pack_and_go(way: &OnItsWay, folder: &Path, new: NewProject) -> Result<(), End> {
    let staging = match Staging::make(&way.core).await {
        Ok(staging) => staging,
        Err(err) => return not_packed(&err.into()),
    };
    let bundle = staging.file(0);
    let packed = tokio::select! {
        packed = work::pack_whole(folder, &bundle) => packed,
        () = way.stopped.notified() => {
            staging.delete().await;
            return Err(End::Stopped);
        }
    };
    let sent = async {
        let about = async {
            packed?;
            Ok(tokio::fs::metadata(&bundle).await?)
        };
        let about = match about.await {
            Ok(about) => about,
            Err(err) => return not_packed(&err),
        };
        let batch = Batch {
            called: way.device.name.clone(),
            to: Goal::NewProject(Box::new(new)),
            files: vec![Coming {
                path: BUNDLE.into(),
                bytes: about.len(),
                modified_ms: None,
                replaces: None,
                picked: false,
            }],
        };
        let source = Source {
            file: bundle.clone(),
            modified: about.modified().ok(),
        };
        way.show(so_far(&batch, 0)).await;
        way.go(&batch, &[source]).await.map(drop)
    };
    let sent = sent.await;
    staging.delete().await;
    sent
}

fn not_packed(err: &anyhow::Error) -> Result<(), End> {
    tracing::error!("cannot pack a project: {err:#}");
    failed("The project could not be packed.")
}

/// Where a project of another device goes here, which has to be without it. The error is a
/// sentence for the owner of that device.
pub(super) async fn place_of(core: &Core, you: &str, new: &NewProject) -> Result<PathBuf, String> {
    if let Some(project) = find_project(core, you, &new.marks).await? {
        return Err(format!(
            "{you} has this project already, in {}.",
            project.path
        ));
    }
    usable_new_folder(core, you, &new.folder).await
}

/// Makes the project here from the bundle that has arrived, or leaves nothing of it.
pub(super) async fn set_up(
    core: Arc<Core>,
    you: String,
    new: NewProject,
    staging: Staging,
) -> Result<(), String> {
    let one_at_a_time = core.moving.repo(Path::new(&new.folder));
    let _held = one_at_a_time.lock().await;
    // Its bytes were minutes on the way.
    let folder = place_of(&core, &you, &new).await?;
    let missing: Vec<_> = folder.ancestors().take_while(|it| !it.exists()).collect();
    let made = make(&core, &staging.file(0), &folder, &new).await;
    staging.delete().await;
    let Err(err) = made else {
        return Ok(());
    };
    tracing::error!("cannot set up a project of another device: {err:#}");
    // Only those that are empty go.
    for above in missing {
        let _ = fs::remove_dir(above);
    }
    let left = fs::read_dir(&folder).is_ok_and(|mut inside| inside.next().is_some());
    let why = format!("The project could not be set up on {you}.");
    Err(match left {
        true => format!("{why} Some of it is still in {}.", folder.display()),
        false => why,
    })
}

async fn make(
    core: &Arc<Core>,
    bundle: &Path,
    folder: &Path,
    new: &NewProject,
) -> anyhow::Result<()> {
    let existed = folder.exists();
    let (origin, head) = (new.origin.as_deref(), new.origin_head.as_deref());
    work::set_up_project(bundle, folder, origin, head, new.branch.as_deref()).await?;
    let added = add(core, folder).await;
    if added.is_err() {
        let back = work::take_back_project(folder, existed).await;
        back.context("the project could not be added")?;
    }
    added
}

async fn add(core: &Arc<Core>, folder: &Path) -> anyhow::Result<()> {
    let new = new_project(folder).await?;
    core.commit(move |db, out| {
        // `None` when Feresa had the folder from before, which was empty until now.
        if let Some(project) = projects::insert(db, new)? {
            out.broadcast::<OnProjectChanged>(&project);
        }
        Ok(())
    })
    .await
}
