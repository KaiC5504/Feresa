use feresa_protocol::{
    Empty, RpcError, SshFile, SshFolder, SshFolderParams, SshPathParams, SshSendParams, SshSent,
    SshTransfer, SshTransferParams,
};

use crate::router::Ctx;
use crate::ssh::transfers;

pub(super) async fn hosts(ctx: Ctx, _: Empty) -> Result<Vec<String>, RpcError> {
    ctx.core.ssh.hosts().await
}

pub(super) async fn folder(ctx: Ctx, params: SshFolderParams) -> Result<SshFolder, RpcError> {
    let path = params.path.as_deref();
    ctx.core.ssh.folder(&params.host, path).await
}

pub(super) async fn file(ctx: Ctx, params: SshPathParams) -> Result<SshFile, RpcError> {
    ctx.core.ssh.file(&params.host, &params.path).await
}

pub(super) async fn save(ctx: Ctx, params: SshPathParams) -> Result<Empty, RpcError> {
    transfers::save(&ctx.core, &params.host, &params.path).await?;
    Ok(Empty {})
}

pub(super) async fn send(ctx: Ctx, params: SshSendParams) -> Result<SshSent, RpcError> {
    transfers::send(&ctx.core, params).await
}

pub(super) async fn transfers(ctx: Ctx, _: Empty) -> Result<Vec<SshTransfer>, RpcError> {
    Ok(ctx.core.ssh.transfers.list())
}

pub(super) async fn transfer_stop(ctx: Ctx, params: SshTransferParams) -> Result<Empty, RpcError> {
    ctx.core.ssh.transfers.stop(&params.id);
    Ok(Empty {})
}
