//! A list with the highest priority first. GitHub's search cannot sort by label, so each priority
//! is a search of its own, all in one query, and the pages run through them in order.

use feresa_protocol::{GithubListParams, GithubPage, GithubRepo, PRIORITIES, RpcError};
use serde_json::{Value, json};

use super::{KeptPage, gql, parse, queries, search, unreadable};
use crate::Core;
use crate::router::bad_request;

/// The searches as the query names them: one for each of `PRIORITIES`, then all without one.
const GROUPS: [&str; PRIORITIES.len() + 1] = ["high", "medium", "low", "rest"];

/// One page. Its cursor is the group it stopped in and GitHub's own cursor there, `1:Y3Vyc29y…`.
pub(super) async fn page(
    core: &Core,
    repo: &GithubRepo,
    params: &GithubListParams,
) -> Result<KeptPage, RpcError> {
    let (from, after) = match params.cursor.as_deref() {
        None => (0, None),
        Some(cursor) => read_cursor(cursor)
            .map(|(group, after)| (group, Some(after)))
            .ok_or_else(|| bad_request("That is not a cursor of this list."))?,
    };
    let mut data = gql(
        core,
        queries::LIST_BY_PRIORITY,
        vars(repo, params, from, after),
    )
    .await?;
    let mut texts = Vec::new();
    let mut all = GithubPage {
        items: Vec::new(),
        total: 0,
        cursor: None,
    };
    for (at, group) in GROUPS.iter().enumerate() {
        let found = json!({ "search": data[*group].take() });
        let KeptPage {
            page: found,
            texts: its,
        } = parse::page(found).map_err(unreadable)?;
        all.total += found.total;
        if at >= from && all.cursor.is_none() {
            all.items.extend(found.items);
            texts.extend(its);
            all.cursor = found.cursor.map(|cursor| format!("{at}:{cursor}"));
        }
    }
    Ok(KeptPage { page: all, texts })
}

fn read_cursor(cursor: &str) -> Option<(usize, &str)> {
    let (group, after) = cursor.split_once(':')?;
    let group = group.parse().ok().filter(|&group| group < GROUPS.len())?;
    Some((group, after))
}

fn vars(repo: &GithubRepo, params: &GithubListParams, from: usize, after: Option<&str>) -> Value {
    let mut vars = json!({ "withHigh": from == 0, "withMedium": from <= 1, "withLow": from <= 2 });
    for (at, group) in GROUPS.iter().enumerate() {
        let query = format!("{} {}", only(at), params.query);
        vars[*group] = search(repo, params.kind, params.closed, &query).into();
    }
    if let Some(after) = after {
        let name = ["afterHigh", "afterMedium", "afterLow", "afterRest"][from];
        vars[name] = after.into();
    }
    vars
}

/// What narrows a search to one group. An item with two priorities is in the higher one only.
fn only(group: usize) -> String {
    let mut words: Vec<String> = PRIORITIES[..group]
        .iter()
        .map(|higher| format!("-label:\"{higher}\""))
        .collect();
    if let Some(own) = PRIORITIES.get(group) {
        words.push(format!("label:\"{own}\""));
    }
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_group_leaves_out_the_higher_ones() {
        assert_eq!(only(0), r#"label:"priority: high""#);
        assert_eq!(
            only(1),
            r#"-label:"priority: high" label:"priority: medium""#
        );
        assert_eq!(
            only(3),
            r#"-label:"priority: high" -label:"priority: medium" -label:"priority: low""#
        );
    }

    #[test]
    fn only_a_cursor_of_this_list_is_read() {
        assert_eq!(read_cursor("2:Y3Vy:1"), Some((2, "Y3Vy:1")));
        assert_eq!(read_cursor("4:Y3Vy"), None);
        assert_eq!(read_cursor("Y3Vyc29yOjMw"), None);
    }
}
