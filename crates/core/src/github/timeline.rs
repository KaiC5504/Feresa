//! The newest part of a long timeline, which GitHub gives 100 entries of at a time.

use serde_json::Value;

use super::gql;
use crate::Core;

/// Pages of 100 read from the newest entry back, beside the oldest 100.
const NEWEST_PAGES: usize = 4;

/// Adds the newest entries to `data`, which has the oldest 100 of `item`'s timeline, and says in
/// `oldest` how many stand before them. A page GitHub fails to give is left out like the rest that
/// is missing there: what did arrive is worth more than an error.
pub(super) async fn with_newest(
    core: &Core,
    query: &str,
    mut vars: Value,
    item: &str,
    mut data: Value,
) -> Value {
    let at = format!("/repository/{item}/timelineItems");
    let Some(timeline) = data.pointer_mut(&at) else {
        return data;
    };
    vars["last"] = 100.into();
    vars["after"] = timeline["pageInfo"]["endCursor"].clone();
    let mut newest = Vec::new();
    while timeline["pageInfo"]["hasNextPage"] == true && newest.len() < NEWEST_PAGES {
        let Ok(mut more) = gql(core, query, vars.clone()).await else {
            break;
        };
        let Some(page) = more.pointer_mut(&at) else {
            break;
        };
        vars["before"] = page["pageInfo"]["startCursor"].take();
        timeline["pageInfo"]["hasNextPage"] = page["pageInfo"]["hasPreviousPage"].take();
        timeline["totalCount"] = page["totalCount"].take();
        newest.push(page["nodes"].take());
    }
    let oldest = timeline["nodes"].as_array().map_or(0, Vec::len);
    timeline["oldest"] = oldest.into();
    if let Some(nodes) = timeline["nodes"].as_array_mut() {
        for mut page in newest.into_iter().rev() {
            nodes.append(page.as_array_mut().unwrap_or(&mut Vec::new()));
        }
    }
    data
}
