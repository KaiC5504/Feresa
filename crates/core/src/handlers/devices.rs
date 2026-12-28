use std::future::{Future, ready};

use feresa_protocol::{
    DeviceCheckProjectParams, DeviceFolders, DeviceFoldersParams, DeviceLocalFilesParams,
    DevicePairAddressParams, DevicePairConfirmParams, DevicePairPickParams, DeviceRenameParams,
    DeviceRunEnded, DeviceRunParams, DeviceSendFilesParams, DeviceSendProjectParams,
    DeviceSetRunsFolderParams, DeviceStopFilesParams, DeviceTaskStopParams, DeviceTasks,
    DeviceTasksWatchParams, DeviceUnpairParams, Devices, Empty, LocalFiles, ProjectCheck, RpcError,
};

use crate::devices::{self, files};
use crate::moves;
use crate::router::{Ctx, unavailable};
use crate::runs::{self, By};

pub(super) async fn list(ctx: Ctx, _: Empty) -> Result<Devices, RpcError> {
    Ok(ctx.core.devices.list())
}

pub(super) async fn check_project(
    ctx: Ctx,
    params: DeviceCheckProjectParams,
) -> Result<ProjectCheck, RpcError> {
    moves::check_project(&ctx.core, &params.project_id, &params.device_id).await
}

pub(super) async fn pair_start(ctx: Ctx, _: Empty) -> Result<Devices, RpcError> {
    devices::start_pairing(&ctx.core).await
}

pub(super) async fn pair_stop(ctx: Ctx, _: Empty) -> Result<Devices, RpcError> {
    devices::stop_pairing(&ctx.core).await
}

pub(super) async fn pair_pick(ctx: Ctx, params: DevicePairPickParams) -> Result<Empty, RpcError> {
    devices::pick(&ctx.core, params.device_id).await?;
    Ok(Empty {})
}

pub(super) async fn pair_address(
    ctx: Ctx,
    params: DevicePairAddressParams,
) -> Result<Empty, RpcError> {
    devices::pick_address(&ctx.core, &params.address).await?;
    Ok(Empty {})
}

pub(super) async fn pair_confirm(
    ctx: Ctx,
    params: DevicePairConfirmParams,
) -> Result<Empty, RpcError> {
    devices::confirm_digits(&ctx.core, params.same).await?;
    Ok(Empty {})
}

pub(super) async fn rename(ctx: Ctx, params: DeviceRenameParams) -> Result<Empty, RpcError> {
    devices::rename(&ctx.core, params.device_id, &params.name).await?;
    Ok(Empty {})
}

pub(super) async fn set_runs_folder(
    ctx: Ctx,
    params: DeviceSetRunsFolderParams,
) -> Result<Empty, RpcError> {
    runs::set_folder(&ctx.core, params.folder.into()).await?;
    Ok(Empty {})
}

pub(super) async fn unpair(ctx: Ctx, params: DeviceUnpairParams) -> Result<Empty, RpcError> {
    devices::unpair(&ctx.core, params.device_id).await?;
    Ok(Empty {})
}

pub(super) async fn local_files(
    ctx: Ctx,
    params: DeviceLocalFilesParams,
) -> Result<LocalFiles, RpcError> {
    files::compare(&ctx.core, params).await
}

pub(super) async fn send_files(ctx: Ctx, params: DeviceSendFilesParams) -> Result<Empty, RpcError> {
    files::send(&ctx.core, params).await?;
    Ok(Empty {})
}

pub(super) async fn send_project(
    ctx: Ctx,
    params: DeviceSendProjectParams,
) -> Result<Empty, RpcError> {
    files::send_project(&ctx.core, params).await?;
    Ok(Empty {})
}

pub(super) async fn stop_files(ctx: Ctx, params: DeviceStopFilesParams) -> Result<Empty, RpcError> {
    files::stop(&ctx.core, &params.device_id)?;
    Ok(Empty {})
}

pub(super) async fn folders(
    ctx: Ctx,
    params: DeviceFoldersParams,
) -> Result<DeviceFolders, RpcError> {
    files::folders(&ctx.core, params).await
}

/// Not async, so an off and an on that follow each other are taken in that order.
pub(super) fn watch_tasks(
    ctx: Ctx,
    params: DeviceTasksWatchParams,
) -> impl Future<Output = Result<DeviceTasks, RpcError>> + Send {
    ready(Ok(ctx.core.runs.tasks.watch(ctx.conn, params.on)))
}

pub(super) async fn stop_task(ctx: Ctx, params: DeviceTaskStopParams) -> Result<Empty, RpcError> {
    ctx.core.runs.tasks.stop(&params.task_id, By::Owner).await?;
    Ok(Empty {})
}

pub(super) async fn run(ctx: Ctx, params: DeviceRunParams) -> Result<DeviceRunEnded, RpcError> {
    tokio::select! {
        ran = runs::run(&ctx.core, &ctx.conn, params) => ran,
        () = ctx.conn.ended() => Err(unavailable("The command was stopped.")),
    }
}
