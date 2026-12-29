use std::io::Read;
use std::path::Path;

use feresa_protocol::{
    PhoneLogRead, PhonePairStart, PhonePairStop, PhoneRemove, PhoneSendFiles, PhoneSetPushKey,
    PhoneSetPushKeyParams, PhoneStatusGet, PhoneStopFiles, PhoneTestPush, RpcError,
};

use crate::phone::{self, AppleKey, is_apple_key};
use crate::router::{Router, bad_request, blocking, internal, not_found, unavailable};

/// Far more than Apple's file holds.
const KEY_FILE_BYTES: u64 = 16 * 1024;
const KEY_ID_CHARS: usize = 10;

pub(super) fn register(router: &mut Router) {
    router.on::<PhoneStatusGet, _, _>(async |ctx, _| Ok(ctx.core.phones.status()));
    router.on::<PhonePairStart, _, _>(async |ctx, _| {
        ctx.core.phones.pair_start(&ctx.core, &ctx.conn).await
    });
    router.on::<PhonePairStop, _, _>(async |ctx, _| Ok(ctx.core.phones.pair_stop(&ctx.core).await));
    router.on::<PhoneRemove, _, _>(async |ctx, params| {
        let removed = ctx.core.phones.remove(&ctx.core, &params.phone_id).await;
        if !removed.map_err(internal)? {
            return Err(not_found("That iPhone is not paired any more."));
        }
        Ok(ctx.core.phones.status())
    });
    router.on::<PhoneSendFiles, _, _>(async |ctx, params| {
        phone::files::send(&ctx.core, &params.phone_id, params.files).await
    });
    router.on::<PhoneStopFiles, _, _>(async |ctx, params| {
        Ok(phone::files::stop(&ctx.core, &params.phone_id).await)
    });
    router.on::<PhoneSetPushKey, _, _>(async |ctx, params| {
        let key = blocking(move || read_key(&params)).await??;
        let set = ctx.core.phones.set_apple_key(&ctx.core, key).await;
        set.map_err(internal)
    });
    router.on::<PhoneTestPush, _, _>(async |ctx, _| {
        if !ctx.core.phones.can_push() {
            return Err(unavailable("Set a push key and pair a phone first."));
        }
        phone::push_test(&ctx.core).await
    });
    router.on::<PhoneLogRead, _, _>(async |ctx, params| {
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
    });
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
