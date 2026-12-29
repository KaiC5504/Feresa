use feresa_protocol::{
    Empty, SshFileGet, SshFolderGet, SshHosts, SshSave, SshSend, SshTransferStop, SshTransfers,
};

use crate::router::Router;
use crate::ssh::transfers;

pub(super) fn register(router: &mut Router) {
    router.on::<SshHosts, _, _>(async |ctx, _| ctx.core.ssh.hosts().await);
    router.on::<SshFolderGet, _, _>(async |ctx, params| {
        let path = params.path.as_deref();
        ctx.core.ssh.folder(&params.host, path).await
    });
    router.on::<SshFileGet, _, _>(async |ctx, params| {
        ctx.core.ssh.file(&params.host, &params.path).await
    });
    router.on::<SshSave, _, _>(async |ctx, params| {
        transfers::save(&ctx.core, &params.host, &params.path).await?;
        Ok(Empty {})
    });
    router.on::<SshSend, _, _>(async |ctx, params| transfers::send(&ctx.core, params).await);
    router.on::<SshTransfers, _, _>(async |ctx, _| Ok(ctx.core.ssh.transfers.list()));
    router.on::<SshTransferStop, _, _>(async |ctx, params| {
        ctx.core.ssh.transfers.stop(&params.id);
        Ok(Empty {})
    });
}
