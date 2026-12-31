use std::future::ready;

use feresa_protocol::{
    DeviceCheckProject, DeviceCheckUpRun, DeviceCheckUps, DeviceDefaultBranch, DeviceFoldersGet,
    DeviceList, DeviceLocalFiles, DevicePairAddress, DevicePairConfirm, DevicePairPick,
    DevicePairStart, DevicePairStop, DeviceRename, DeviceRun, DeviceSendFiles, DeviceSendProject,
    DeviceSetRunsFolder, DeviceStopFiles, DeviceTaskStop, DeviceTasksWatch, DeviceUnpair, Empty,
};

use crate::check_up;
use crate::devices::{self, files};
use crate::moves;
use crate::router::{Router, unavailable};
use crate::runs::{self, By};

pub(super) fn register(router: &mut Router) {
    router.on::<DeviceList, _, _>(async |ctx, _| Ok(ctx.core.devices.list()));
    router.on::<DeviceCheckProject, _, _>(async |ctx, params| {
        moves::check_project(&ctx.core, &params.project_id, &params.device_id).await
    });
    router.on::<DevicePairStart, _, _>(async |ctx, _| devices::start_pairing(&ctx.core).await);
    router.on::<DevicePairStop, _, _>(async |ctx, _| devices::stop_pairing(&ctx.core).await);
    router.on::<DevicePairPick, _, _>(async |ctx, params| {
        devices::pick(&ctx.core, params.device_id).await?;
        Ok(Empty {})
    });
    router.on::<DevicePairAddress, _, _>(async |ctx, params| {
        devices::pick_address(&ctx.core, &params.address).await?;
        Ok(Empty {})
    });
    router.on::<DevicePairConfirm, _, _>(async |ctx, params| {
        devices::confirm_digits(&ctx.core, params.same).await?;
        Ok(Empty {})
    });
    router.on::<DeviceRename, _, _>(async |ctx, params| {
        devices::rename(&ctx.core, params.device_id, &params.name).await?;
        Ok(Empty {})
    });
    router.on::<DeviceSetRunsFolder, _, _>(async |ctx, params| {
        runs::set_folder(&ctx.core, params.folder.into()).await?;
        Ok(Empty {})
    });
    router.on::<DeviceUnpair, _, _>(async |ctx, params| {
        devices::unpair(&ctx.core, params.device_id).await?;
        Ok(Empty {})
    });
    router
        .on::<DeviceLocalFiles, _, _>(async |ctx, params| files::compare(&ctx.core, params).await);
    router.on::<DeviceDefaultBranch, _, _>(async |ctx, params| {
        files::compare_branch(&ctx.core, params).await
    });
    router.on::<DeviceSendFiles, _, _>(async |ctx, params| {
        files::send(&ctx.core, params).await?;
        Ok(Empty {})
    });
    router.on::<DeviceSendProject, _, _>(async |ctx, params| {
        files::send_project(&ctx.core, params).await?;
        Ok(Empty {})
    });
    router.on::<DeviceStopFiles, _, _>(async |ctx, params| {
        files::stop(&ctx.core, &params.device_id)?;
        Ok(Empty {})
    });
    router
        .on::<DeviceFoldersGet, _, _>(async |ctx, params| files::folders(&ctx.core, params).await);
    router.on::<DeviceCheckUpRun, _, _>(async |ctx, params| {
        check_up::run(&ctx.core, params.of).await
    });
    router.on::<DeviceCheckUps, _, _>(async |ctx, _| check_up::last(&ctx.core).await);
    router.on::<DeviceRun, _, _>(async |ctx, params| {
        tokio::select! {
            ran = runs::run(&ctx.core, &ctx.conn, params) => ran,
            () = ctx.conn.ended() => Err(unavailable("The command was stopped.")),
        }
    });
    // Not async, so an off and an on that follow each other are taken in that order.
    router.on::<DeviceTasksWatch, _, _>(|ctx, params| {
        ready(Ok(ctx.core.runs.tasks.watch(ctx.conn, params.on)))
    });
    router.on::<DeviceTaskStop, _, _>(async |ctx, params| {
        ctx.core.runs.tasks.stop(&params.task_id, By::Owner).await?;
        Ok(Empty {})
    });
}
