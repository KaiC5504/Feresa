//! The newest part of a long timeline, which GitHub gives 100 entries of at a time.

use feresa_protocol::RpcError;
use serde_json::Value;

use super::gql;
use crate::Core;

/// Pages of 100 read from the newest entry back, beside the oldest 100.
const NEWEST_PAGES: usize = 4;

/// Adds the newest entries to `data`, which has the oldest 100 of `item`'s timeline. What is still
/// missing then is from the middle, and the timeline goes on saying that it is cut.
pub(super) async fn with_newest(
    core: &Core,
    query: &str,
    mut vars: Value,
    item: &str,
    mut data: Value,
) -> Result<Value, RpcError> {
    let at = format!("/repository/{item}/timelineItems");
    let Some(timeline) = data.pointer_mut(&at) else {
        return Ok(data);
    };
    vars["last"] = 100.into();
    vars["after"] = timeline["pageInfo"]["endCursor"].clone();
    let mut newest = Vec::new();
    while timeline["pageInfo"]["hasNextPage"] == true && newest.len() < NEWEST_PAGES {
        let mut more = gql(core, query, vars.clone()).await?;
        let Some(page) = more.pointer_mut(&at) else {
            break;
        };
        vars["before"] = page["pageInfo"]["startCursor"].take();
        timeline["pageInfo"]["hasNextPage"] = page["pageInfo"]["hasPreviousPage"].take();
        timeline["totalCount"] = page["totalCount"].take();
        newest.push(page["nodes"].take());
    }
    if let Some(nodes) = timeline["nodes"].as_array_mut() {
        for mut page in newest.into_iter().rev() {
            nodes.append(page.as_array_mut().unwrap_or(&mut Vec::new()));
        }
    }
    Ok(data)
}
