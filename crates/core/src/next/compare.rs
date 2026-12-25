//! Whether this version reads the data as the running core does. Both read while the work goes on,
//! so only what the running core says twice in a row is judged, and a difference counts only when
//! it is still there, and what the running core says still the same, after several looks. A message
//! that is being written is ahead of what is saved of it at every look, but never by the same.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, anyhow};
use feresa_protocol::{SessionId, ThreadId};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use serde_json::{Value, json};

use crate::DB_FILE;
use crate::backup;
use crate::mcp::calls::Asker;
use crate::store::migrations::MIGRATIONS;
use crate::store::{Store, create_own_tables, items, projects, sessions, threads};

const LOOKS: u32 = 6;
/// Longer than a chat at work takes to save.
const BETWEEN_LOOKS: Duration = Duration::from_millis(500);
/// The chats at work, and the last ones used beside them.
const CHATS: usize = 8;
const ITEMS: usize = 100;
const COPY: &str = "next.db";
/// The rest of a session is looked up when it is asked for: its branch, its pull request.
const OF_SESSION: &[&str] = &[
    "id",
    "project_id",
    "title",
    "workdir",
    "pinned",
    "archived",
    "position",
    "created_ms",
];
/// What an agent does in the background only the core that runs it knows.
const OF_CHAT: &[&str] = &[
    "id",
    "session_id",
    "agent",
    "title",
    "status",
    "unread",
    "agent_session_id",
    "read",
    "created_ms",
    "updated_ms",
];

/// What was read, by where it stands: `session s-1`, `chat t-1, message 4`.
type Seen = BTreeMap<String, Value>;

/// The first difference that stays, in words for the log.
pub(super) async fn with_running(data_dir: &Path) -> anyhow::Result<Option<String>> {
    let mut asker = Asker::connect(data_dir)
        .await
        .map_err(|why| anyhow!("cannot ask the running core: {why}"))?;
    let mut open: Option<Seen> = None;
    for look in 0..LOOKS {
        if look > 0 {
            tokio::time::sleep(BETWEEN_LOOKS).await;
        }
        let here = read(data_dir).await?;
        let first = ask(&mut asker, &here).await?;
        let own = read(data_dir).await?;
        let second = ask(&mut asker, &here).await?;
        let differs = differing(&first, &own.seen, &second);
        let still = match open.take() {
            Some(open) => stood_still(&open, differs),
            None => differs,
        };
        let Some(one) = still.keys().next() else {
            return Ok(None);
        };
        if look + 1 == LOOKS {
            return Ok(Some(format!("{one}, and {} more", still.len() - 1)));
        }
        open = Some(still);
    }
    Ok(None)
}

/// What the running core said the same before and after, and this version does not say.
fn differing(first: &Seen, own: &Seen, second: &Seen) -> Seen {
    let said = first
        .iter()
        .filter(|(at, value)| second.get(*at) == Some(value));
    said.filter(|(at, value)| !own.get(*at).is_some_and(|own| covers(own, value)))
        .map(|(at, value)| (at.clone(), value.clone()))
        .collect()
}

/// Of what differs now, that which the running core said the same at the look before.
fn stood_still(before: &Seen, mut now: Seen) -> Seen {
    now.retain(|at, value| before.get(at) == Some(value));
    now
}

/// A newer version may say more, never less or something else.
fn covers(own: &Value, theirs: &Value) -> bool {
    match (own, theirs) {
        (Value::Object(own), Value::Object(theirs)) => theirs
            .iter()
            .all(|(key, value)| own.get(key).is_some_and(|own| covers(own, value))),
        (Value::Array(own), Value::Array(theirs)) => {
            own.len() == theirs.len()
                && own
                    .iter()
                    .zip(theirs)
                    .all(|(own, value)| covers(own, value))
        }
        _ => own == theirs,
    }
}

struct Read {
    seen: Seen,
    sessions: Vec<SessionId>,
    /// Each chat with where its last messages start.
    chats: Vec<(ThreadId, usize)>,
}

fn put(seen: &mut Seen, at: String, value: &impl Serialize) -> anyhow::Result<()> {
    seen.insert(at, serde_json::to_value(value)?);
    Ok(())
}

fn only(keys: &[&str], of: &Value) -> Value {
    let kept = keys.iter().filter_map(|key| {
        let value = of.get(key)?;
        Some(((*key).to_owned(), value.clone()))
    });
    Value::Object(kept.collect())
}

/// Reads the database as this version does. One that it has to change first is read from a copy.
async fn read(data_dir: &Path) -> anyhow::Result<Read> {
    let data_dir = data_dir.to_owned();
    tokio::task::spawn_blocking(move || {
        let live = Connection::open_with_flags(
            data_dir.join(DB_FILE),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .context("opening the database")?;
        live.busy_timeout(Duration::from_secs(5))?;
        let schema: i64 = live.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if schema == MIGRATIONS.len() as i64 {
            let one_state = live.unchecked_transaction()?;
            return read_from(&one_state);
        }
        let copy = data_dir.join(COPY);
        let read = backup::copy_into(&live, &copy).and_then(|()| {
            Store::open(&copy, None)?;
            read_from(&Connection::open(&copy)?)
        });
        for suffix in ["", "-wal", "-shm"] {
            let _ = fs::remove_file(data_dir.join(format!("{COPY}{suffix}")));
        }
        read
    })
    .await
    .context("reading the database failed")?
}

fn read_from(db: &Connection) -> anyhow::Result<Read> {
    create_own_tables(db)?;
    let mut seen = Seen::new();
    for project in projects::list(db)? {
        put(&mut seen, format!("project {}", project.id.0), &project)?;
    }
    let sessions = sessions::list(db, None)?;
    let mut chats = Vec::new();
    for session in &sessions {
        let at = format!("session {}", session.id.0);
        seen.insert(at, only(OF_SESSION, &serde_json::to_value(session)?));
        for thread in threads::list(db, &session.id)? {
            let at = format!("chat {}", thread.id.0);
            seen.insert(at, only(OF_CHAT, &serde_json::to_value(&thread)?));
            chats.push((thread.updated_ms, thread.id));
        }
    }
    chats.sort_unstable_by_key(|(updated_ms, _)| std::cmp::Reverse(*updated_ms));
    let mut last = Vec::new();
    for (_, id) in chats.into_iter().take(CHATS) {
        let items = items::load(db, &id)?.items;
        let start = items.len().saturating_sub(ITEMS);
        for item in &items[start..] {
            put(&mut seen, format!("chat {}, {}", id.0, item.id.0), item)?;
        }
        last.push((id, start));
    }
    Ok(Read {
        seen,
        sessions: sessions.into_iter().map(|session| session.id).collect(),
        chats: last,
    })
}

/// The same places as the running core has them.
async fn ask(asker: &mut Asker, here: &Read) -> anyhow::Result<Seen> {
    let mut seen = Seen::new();
    let mut keep = |all: Value, name: &dyn Fn(&str) -> String, of: &dyn Fn(&Value) -> Value| {
        for one in all.as_array().into_iter().flatten() {
            if let Some(id) = one.get("id").and_then(Value::as_str) {
                seen.insert(name(id), of(one));
            }
        }
    };
    let refused = |why: String| anyhow!("the running core did not answer: {why}");
    let all = asker.ask("project.list", json!({})).await;
    keep(
        all.map_err(refused)?,
        &|id| format!("project {id}"),
        &Value::clone,
    );
    let all = asker.ask("session.list", json!({})).await;
    keep(
        all.map_err(refused)?,
        &|id| format!("session {id}"),
        &|session| only(OF_SESSION, session),
    );
    for id in &here.sessions {
        let all = asker
            .ask("thread.list", json!({ "session_id": id.0 }))
            .await;
        // A session deleted since has none.
        if let Ok(all) = all {
            keep(all, &|id| format!("chat {id}"), &|chat| only(OF_CHAT, chat));
        }
    }
    for (chat, start) in &here.chats {
        let asked = json!({ "thread_id": chat.0, "start": start, "limit": ITEMS });
        if let Ok(all) = asker.ask("thread.items", asked).await {
            keep(all, &|id| format!("chat {}, {id}", chat.0), &Value::clone);
        }
    }
    Ok(seen)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(all: &[(&str, Value)]) -> Seen {
        all.iter()
            .map(|(at, value)| ((*at).to_owned(), value.clone()))
            .collect()
    }

    #[test]
    fn only_what_stood_still_and_reads_otherwise_differs() {
        let first = seen(&[
            ("same", json!({ "a": 1 })),
            ("more", json!({ "a": 1 })),
            ("less", json!({ "a": 1, "b": [1, 2] })),
            ("other", json!({ "a": 1 })),
            ("gone", json!(1)),
            ("moving", json!(1)),
        ]);
        let mut second = first.clone();
        second.insert("moving".into(), json!(2));
        let own = seen(&[
            ("same", json!({ "a": 1 })),
            ("more", json!({ "a": 1, "new": true })),
            ("less", json!({ "a": 1, "b": [1] })),
            ("other", json!({ "a": 2 })),
            ("moving", json!(3)),
            ("only here", json!(1)),
        ]);
        let differs = differing(&first, &own, &second);
        assert_eq!(Vec::from_iter(differs.keys()), ["gone", "less", "other"]);
    }

    #[test]
    fn a_message_that_grows_from_look_to_look_is_no_difference() {
        let before = seen(&[("lost", json!("a")), ("written", json!("one"))]);
        let now = seen(&[
            ("lost", json!("a")),
            ("new", json!(1)),
            ("written", json!("one two")),
        ]);
        assert_eq!(Vec::from_iter(stood_still(&before, now).keys()), ["lost"]);
    }
}
