//! Which Feresa this is, where it keeps its things, and its core.

use std::path::PathBuf;
use std::sync::OnceLock;

use feresa_shell::core_link::Link;
use feresa_shell::places;
use napi::Result;
use napi_derive::napi;
use serde_json::{Value, json};

use crate::{aside, refused, value};

static LINK: OnceLock<Link> = OnceLock::new();

/// A debug build is the dev app, with its own name, identifier and data folder.
#[napi]
pub fn program() -> Value {
    let data = places::data_dir();
    json!({
        "dev": places::DEV,
        "name": places::app_name(),
        "appId": places::app_id(places::DEV),
        "backups": places::backup_dir(&data),
        "downloads": places::downloads_dir(),
        "data": data,
    })
}

/// How to reach the core, started when none runs. The first call says which core that is.
#[napi]
pub async fn core_endpoint(core_exe: String, after_update: bool) -> Result<Value> {
    let endpoint = aside(move || {
        LINK.get_or_init(|| Link::new(places::data_dir(), PathBuf::from(core_exe), after_update))
            .endpoint()
    });
    value(endpoint.await?.map_err(refused)?)
}

/// The next endpoint is of a core an update has just swapped in.
#[napi]
pub fn core_updated() {
    if let Some(link) = LINK.get() {
        link.updated();
    }
}

/// Windows' "Hide pointer while typing" mouse setting.
#[napi]
pub fn hides_pointer_while_typing() -> bool {
    places::hides_pointer_while_typing()
}
