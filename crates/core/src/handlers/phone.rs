use std::io::Read;
use std::path::Path;

use feresa_protocol::{
    Empty, PhoneLogPage, PhoneLogParams, PhoneRemoveParams, PhoneSendFilesParams,
    PhoneSetPushKeyParams, PhoneStatus, PhoneStopFilesParams, RpcError,
};

use crate::phone::{self, AppleKey, is_apple_key};
use crate::router::{Ctx, bad_request, blocking, internal, not_found, unavailable};

/// Far more than Apple's file holds.
const KEY_FILE_BYTES: u64 = 16 * 1024;
const KEY_ID_CHARS: usize = 10;

pub(super) async fn status(ctx: Ctx, _: Empty) -> Result<PhoneStatus, RpcError> {
    Ok(ctx.core.phones.status())
}

pub(super) async fn pair_start(ctx: Ctx, _: Empty) -> Result<PhoneStatus, RpcError> {
    ctx.core.phones.pair_start(&ctx.core, &ctx.conn).await
}

pub(super) async fn pair_stop(ctx: Ctx, _: Empty) -> Result<PhoneStatus, RpcError> {
    Ok(ctx.core.phones.pair_stop(&ctx.core).await)
}

pub(super) async fn remove(ctx: Ctx, params: PhoneRemoveParams) -> Result<PhoneStatus, RpcError> {
    let removed = ctx.core.phones.remove(&ctx.core, &params.phone_id).await;
    if !removed.map_err(internal)? {
        return Err(not_found("That iPhone is not paired any more."));
    }
    Ok(ctx.core.phones.status())
}

pub(super) async fn send_files(
    ctx: Ctx,
    params: PhoneSendFilesParams,
) -> Result<PhoneStatus, RpcError> {
    phone::files::send(&ctx.core, &params.phone_id, params.files).await
}

pub(super) async fn stop_files(
    ctx: Ctx,
    params: PhoneStopFilesParams,
) -> Result<PhoneStatus, RpcError> {
    Ok(phone::files::stop(&ctx.core, &params.phone_id).await)
}

pub(super) async fn set_push_key(
    ctx: Ctx,
    params: PhoneSetPushKeyParams,
) -> Result<PhoneStatus, RpcError> {
    let key = blocking(move || read_key(&params)).await??;
    let set = ctx.core.phones.set_apple_key(&ctx.core, key).await;
    set.map_err(internal)
}

pub(super) async fn test_push(ctx: Ctx, _: Empty) -> Result<Empty, RpcError> {
    if !ctx.core.phones.can_push() {
        return Err(unavailable("Set a push key and pair a phone first."));
    }
    phone::push_test(&ctx.core).await
}

pub(super) async fn log(ctx: Ctx, params: PhoneLogParams) -> Result<PhoneLogPage, RpcError> {
    let paired = ctx.core.phones.status().phones;
    let phones: Vec<(String, String)> = paired
        .into_iter()
        .filter(|phone| match &params.phone {
            Some(asked) => phone.id == *asked || phone.name.eq_ignore_ascii_case(asked),
            None => true,
        })
        .map(|phone| (phone.id, phone.name))
        .collect();
    if phones.is_empty() {
        return Err(not_found("No iPhone of that name is paired."));
    }
    let data_dir = ctx.core.config.data_dir.clone();
    let read = blocking(move || phone::read_log(&data_dir, &phones, &params)).await?;
    read.map_err(|err| internal(err.into()))
}

fn read_key(params: &PhoneSetPushKeyParams) -> Result<AppleKey, RpcError> {
    let path = Path::new(&params.path);
    let mut pem = String::new();
    let read = std::fs::File::open(path)
        .and_then(|file| file.take(KEY_FILE_BYTES).read_to_string(&mut pem));
    if let Err(err) = read {
        tracing::warn!("cannot read the push key's file: {err}");
        return Err(bad_request("Feresa can't read that file."));
    }
    if !is_apple_key(&pem) {
        return Err(bad_request(
            "That is not a push key from Apple. Choose the .p8 file you downloaded.",
        ));
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let named = name
        .strip_prefix("AuthKey_")
        .and_then(|rest| rest.strip_suffix(".p8"));
    let key_id = params.key_id.as_deref().map(str::trim).or(named);
    let key_id = key_id.map(str::to_ascii_uppercase).filter(|id| {
        id.len() == KEY_ID_CHARS && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
    });
    let Some(key_id) = key_id else {
        return Err(bad_request(
            "Feresa needs the Key ID too: 10 letters and digits, shown beside the key in your Apple developer account.",
        ));
    };
    Ok(AppleKey {
        key_id,
        file_name: name.into_owned(),
        pem,
    })
}
