//! A project the other device does not have, sent there whole: its commits, as one git bundle.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context;
use feresa_protocol::{
    Device, DeviceSendProjectParams, FilesSent, FilesSentState, OnProjectChanged, RpcError,
};

use super::send::{End, OnItsWay, Ready, Source, failed, go, show};
use super::{Batch, Coming, Goal, NewProject, Staging};
use crate::moves::{find_project, marks, new_project, origin_of, usable_new_folder, work};
use crate::router::{bad_request, conflict, internal, not_found};
use crate::store::{now_ms, projects};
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
    let device = core.devices.paired(&device_id)?;
    if !device.online {
        return Err(conflict(format!("{} is off.", device.name)));
    }
    let way = OnItsWay::begin(core, &device)?;
    let project = core.store.call(move |db| projects::get(db, &project_id));
    let project = project
        .await
        .map_err(internal)?
        .ok_or_else(|| not_found("That project is not in Feresa any more."))?;
    let folder = PathBuf::from(&project.path);
    if let Some(why) = work::refuse_whole(&folder).await.map_err(internal)? {
        return Err(bad_request(why));
    }
    let (origin, head) = origin_of(&folder).await.map_err(internal)?;
    let new = NewProject {
        marks: marks(&project).await.map_err(internal)?,
        folder: to,
        origin,
        branch: match head {
            Some(head) => Some(head),
            None => git::branch(&folder).await,
        },
    };
    let shown = FilesSent {
        count: 1,
        to: project.name,
        whole_project: true,
        state: FilesSentState::Packing,
    };
    show(core, &device.id, shown.clone()).await;
    let sending = core.clone();
    core.devices.state().mind(async move {
        let core = &sending;
        let _counted = core.devices.files.count();
        let _awake = awake::ask("Feresa is sending a project to another of your devices.");
        let state = match pack_and_go(core, &device, &folder, new, &shown, &way).await {
            Ok(()) => FilesSentState::Done {
                ended_ms: now_ms(),
                placed: 1,
                notes: Vec::new(),
            },
            Err(End::Stopped) => FilesSentState::Stopped,
            Err(End::Failed(why)) => FilesSentState::Failed { why },
        };
        // Before the owner hears that it is over, so the next batch can start at once.
        drop(way);
        show(core, &device.id, FilesSent { state, ..shown }).await;
    });
    Ok(())
}

async fn pack_and_go(
    core: &Arc<Core>,
    device: &Device,
    folder: &Path,
    new: NewProject,
    shown: &FilesSent,
    way: &OnItsWay,
) -> Result<(), End> {
    let staging = match Staging::make(core).await {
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
        let ready = Ready {
            batch: Batch {
                called: device.name.clone(),
                to: Goal::NewProject(Box::new(new)),
                files: vec![Coming {
                    path: BUNDLE.into(),
                    bytes: about.len(),
                    modified_ms: None,
                    replaces: None,
                }],
            },
            sources: vec![Source {
                file: bundle.clone(),
                modified: about.modified().ok(),
            }],
            to: shown.to.clone(),
            project: None,
        };
        let going = FilesSent {
            state: ready.about_to_go(),
            ..shown.clone()
        };
        show(core, &device.id, going.clone()).await;
        go(core, device, &ready, &going, way).await.map(|_| ())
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
    let (origin, branch) = (new.origin.as_deref(), new.branch.as_deref());
    work::set_up_project(bundle, folder, origin, branch).await?;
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
