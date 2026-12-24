use std::collections::{HashMap, HashSet};

use anyhow::Context;
use feresa_protocol::{Item, ItemId, Rewound, ThreadId};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use super::owners;
use super::points::{Change, Point};
use crate::store::now_ms;

/// What is kept of one of the owner's messages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Kept {
    /// The id the agent was given it with.
    pub uuid: Option<String>,
    /// The files as the agent started on it, and as its last turn for it ended.
    pub before: Option<Point>,
    pub after: Option<Point>,
    pub at_ms: i64,
}

fn from_row(row: &Row) -> rusqlite::Result<(ItemId, Kept)> {
    let point = |tree: Option<String>, head| tree.map(|tree| Point { tree, head });
    let kept = Kept {
        uuid: row.get(1)?,
        before: point(row.get(2)?, row.get(3)?),
        after: point(row.get(4)?, row.get(5)?),
        at_ms: row.get(6)?,
    };
    Ok((ItemId(row.get(0)?), kept))
}

pub(crate) fn of(db: &Connection, thread: &ThreadId) -> anyhow::Result<HashMap<ItemId, Kept>> {
    let mut statement = db.prepare_cached(
        "SELECT item_id, uuid, before_tree, before_head, after_tree, after_head, at_ms
         FROM points WHERE thread_id = ?1",
    )?;
    let kept = statement
        .query_map([&thread.0], from_row)?
        .collect::<Result<_, _>>()?;
    Ok(kept)
}

/// The message was given to the agent, again when it had been given before.
pub(crate) fn given(
    db: &Connection,
    thread: &ThreadId,
    item: &ItemId,
    uuid: &str,
) -> anyhow::Result<()> {
    db.execute(
        "INSERT INTO points (thread_id, item_id, uuid, at_ms) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (thread_id, item_id) DO UPDATE SET uuid = excluded.uuid",
        params![thread.0, item.0, uuid, now_ms()],
    )?;
    Ok(())
}

pub(crate) fn set_before(
    db: &Connection,
    thread: &ThreadId,
    item: &ItemId,
    point: &Point,
) -> anyhow::Result<()> {
    db.execute(
        "INSERT INTO points (thread_id, item_id, before_tree, before_head, at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (thread_id, item_id) DO UPDATE SET
            before_tree = coalesce(before_tree, excluded.before_tree),
            before_head = CASE WHEN before_tree IS NULL THEN excluded.before_head ELSE before_head END,
            at_ms = excluded.at_ms",
        params![thread.0, item.0, point.tree, point.head, now_ms()],
    )?;
    Ok(())
}

pub(crate) fn set_after(
    db: &Connection,
    thread: &ThreadId,
    item: &ItemId,
    point: &Point,
) -> anyhow::Result<()> {
    db.execute(
        "UPDATE points SET after_tree = ?3, after_head = ?4, at_ms = ?5
         WHERE thread_id = ?1 AND item_id = ?2",
        params![thread.0, item.0, point.tree, point.head, now_ms()],
    )?;
    Ok(())
}

/// The ids of the messages a fork takes along, at no time: the files are the first chat's.
pub(crate) fn copy_ids(db: &Connection, from: &ThreadId, to: &ThreadId) -> anyhow::Result<()> {
    db.execute(
        "INSERT INTO points (thread_id, item_id, uuid, at_ms)
         SELECT ?2, p.item_id, p.uuid, 0 FROM points p
         JOIN items i ON i.thread_id = ?2 AND i.item_id = p.item_id
         WHERE p.thread_id = ?1",
        params![from.0, to.0],
    )?;
    Ok(())
}

/// The way back from a rewind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Undo {
    pub items: Vec<Item>,
    pub agent_session_id: Option<String>,
    /// Whether the turn the chat had given up on could be carried on; missing when it had not.
    pub failed: Option<bool>,
    /// The files that went back, and all files as they were right after.
    pub changes: Vec<Change>,
    pub tree: Option<String>,
}

impl Undo {
    pub fn rewound(&self) -> Rewound {
        let messages = self.items.iter().filter(|item| owners(item).is_some());
        Rewound {
            messages: messages.count() as u32,
            files: self.changes.len() as u32,
        }
    }

    /// The way back over this rewind and the `first` one before it. `since` are the files that
    /// changed between the two, which go back to what they were in between.
    pub fn after(self, first: Undo, since: &HashSet<String>) -> Undo {
        let (changes, tree) = match (&self.tree, &first.tree) {
            (None, _) => (first.changes, first.tree),
            (Some(_), None) => (self.changes, self.tree),
            (Some(_), Some(_)) => {
                let still = first.changes.into_iter();
                let still = still.filter(|change| !since.contains(&change.path));
                let mut still: HashMap<String, Change> =
                    still.map(|change| (change.path.clone(), change)).collect();
                let mut changes = Vec::new();
                for change in self.changes {
                    changes.push(match still.remove(&change.path) {
                        Some(first) => Change {
                            to: change.to,
                            ..first
                        },
                        None => change,
                    });
                }
                changes.extend(still.into_values());
                changes.retain(|change| change.from != change.to);
                (changes, self.tree)
            }
        };
        let mut items = self.items;
        items.extend(first.items);
        Undo {
            items,
            agent_session_id: first.agent_session_id,
            failed: first.failed,
            changes,
            tree,
        }
    }
}

pub(crate) fn undo(db: &Connection, thread: &ThreadId) -> anyhow::Result<Option<Undo>> {
    let json: Option<String> = db
        .prepare_cached("SELECT json FROM rewinds WHERE thread_id = ?1")?
        .query_row([&thread.0], |row| row.get(0))
        .optional()?;
    json.map(|json| serde_json::from_str(&json).context("reading the way back from a rewind"))
        .transpose()
}

pub(crate) fn set_undo(db: &Connection, thread: &ThreadId, undo: &Undo) -> anyhow::Result<()> {
    db.execute(
        "INSERT INTO rewinds (thread_id, json) VALUES (?1, ?2)
         ON CONFLICT (thread_id) DO UPDATE SET json = excluded.json",
        params![thread.0, serde_json::to_string(undo)?],
    )?;
    Ok(())
}

pub(crate) fn forget_undo(db: &Connection, thread: &ThreadId) -> anyhow::Result<()> {
    db.execute("DELETE FROM rewinds WHERE thread_id = ?1", [&thread.0])?;
    Ok(())
}
