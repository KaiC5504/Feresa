//! A cookie as Chrome's extension interface lists it, made into one as the DevTools protocol does.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::browser::cookies::{Cookie, Unreadable};

#[derive(Deserialize)]
struct Message {
    cookies: Vec<Listed>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    name: String,
    value: String,
    domain: String,
    path: String,
    host_only: bool,
    secure: bool,
    http_only: bool,
    same_site: String,
    expiration_date: Option<f64>,
    partition_key: Option<Partition>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Partition {
    top_level_site: Option<String>,
    has_cross_site_ancestor: Option<bool>,
}

/// All of them, or nothing of a message that is not whole.
pub fn cookies_in(message: &[u8]) -> Result<Vec<Cookie>, Unreadable> {
    let message: Message = serde_json::from_slice(message).map_err(|_| Unreadable)?;
    message.cookies.into_iter().map(listed).collect()
}

fn listed(from: Listed) -> Result<Cookie, Unreadable> {
    let host = from.domain.trim_start_matches('.');
    let mut cookie = json!({
        "name": from.name,
        "value": from.value,
        "domain": if from.host_only { host.to_string() } else { format!(".{host}") },
        "path": from.path,
        "secure": from.secure,
        "httpOnly": from.http_only,
        "session": from.expiration_date.is_none(),
        "expires": from.expiration_date.unwrap_or(-1.0),
        // Chrome does not tell its extensions where a cookie came from. Without these the browser
        // would take it from the address it is set with, and could keep it from the site's https pages.
        "sourceScheme": "Unset",
        "sourcePort": -1,
    });
    let same_site = match &*from.same_site {
        "no_restriction" => Some("None"),
        "lax" => Some("Lax"),
        "strict" => Some("Strict"),
        _ => None,
    };
    if let Some(same_site) = same_site {
        cookie["sameSite"] = json!(same_site);
    }
    match from.partition_key {
        None => {}
        Some(Partition {
            top_level_site: Some(site),
            has_cross_site_ancestor: ancestor,
        }) => {
            cookie["partitionKey"] = json!({
                "topLevelSite": site,
                "hasCrossSiteAncestor": ancestor.unwrap_or(false),
            });
        }
        // Without its site it would become a cookie of every page.
        Some(_) => cookie["partitionKeyOpaque"] = Value::Bool(true),
    }
    Cookie::deserialize(cookie).map_err(|_| Unreadable)
}
