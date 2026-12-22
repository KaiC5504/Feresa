use anyhow::{Context, bail, ensure};
use feresa_protocol::{DeviceId, MoveId, Session, SessionId, SessionPlace};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use super::{from_sql_json, from_sql_name, now_ms, sessions, sql_name};

const COLUMNS: &str = "id, session_id, outgoing, device_id, state, json";

/// How far an attempt has come, on the side that keeps the row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveState {
    // Outgoing.
    Waiting,
    Closing,
    Sending,
    Installing,
    /// Handed over; the other device has not yet answered the go.
    Moved,
    Done,
    Cancelled,
    // Incoming.
    Receiving,
    /// Installed, and waiting for the go.
    Ready,
    Live,
    Undone,
}

/// The states nothing follows.
const ENDS: [MoveState; 4] = [
    MoveState::Done,
    MoveState::Cancelled,
    MoveState::Live,
    MoveState::Undone,
];

/// The states of a session on its way here.
const ARRIVING: [MoveState; 2] = [MoveState::Receiving, MoveState::Ready];

/// One attempt to move a session.
#[derive(Debug, Clone, PartialEq)]
pub struct MoveRow {
    pub id: MoveId,
    pub session_id: SessionId,
    pub outgoing: bool,
    /// The device at the other end.
    pub device_id: DeviceId,
    pub state: MoveState,
    pub plan: serde_json::Value,
}

/// Adds the attempt, or updates how far it has come and its plan. Refused, changing nothing, when
/// that would take back a hand-over, reopen an attempt that came to an end, or write over another
/// attempt that has the same id.
pub fn save(db: &Connection, row: &MoveRow) -> anyhow::Result<()> {
    let [done, cancelled, live, undone] = ENDS;
    let changed = db.execute(
        "INSERT INTO moves (id, session_id, outgoing, device_id, state, json, created_ms, updated_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
         ON CONFLICT (id) DO UPDATE SET state = excluded.state, json = excluded.json,
             updated_ms = excluded.updated_ms
         WHERE session_id = excluded.session_id AND outgoing = excluded.outgoing
             AND device_id = excluded.device_id
             AND (state = excluded.state
                 OR (state = ?8 AND excluded.state = ?9)
                 OR state NOT IN (?8, ?9, ?10, ?11, ?12))",
        params![
            row.id.0,
            row.session_id.0,
            row.outgoing,
            row.device_id.0,
            sql_name(&row.state)?,
            serde_json::to_string(&row.plan)?,
            now_ms(),
            sql_name(&MoveState::Moved)?,
            sql_name(&done)?,
            sql_name(&cancelled)?,
            sql_name(&live)?,
            sql_name(&undone)?
        ],
    )?;
    ensure!(
        changed == 1,
        "move {} cannot become {:?}: it was handed over, has ended, or is another move",
        row.id.0,
        row.state
    );
    Ok(())
}

pub fn get(db: &Connection, id: &MoveId) -> anyhow::Result<Option<MoveRow>> {
    let mut statement = db.prepare_cached(&format!("SELECT {COLUMNS} FROM moves WHERE id = ?1"))?;
    Ok(statement.query_row([&id.0], from_row).optional()?)
}

/// Every attempt that has not come to an end, oldest first.
pub fn unfinished(db: &Connection) -> anyhow::Result<Vec<MoveRow>> {
    let mut statement = db.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM moves WHERE state NOT IN (?1, ?2, ?3, ?4)
         ORDER BY created_ms, rowid"
    ))?;
    let rows = statement
        .query_map(rusqlite::params_from_iter(names(&ENDS)?), from_row)?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// Those of the outgoing attempts that did not hand the session over, oldest first.
pub fn cancelled(db: &Connection) -> anyhow::Result<Vec<MoveRow>> {
    let mut statement = db.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM moves WHERE outgoing AND state = ?1 ORDER BY created_ms, rowid"
    ))?;
    let rows = statement
        .query_map([sql_name(&MoveState::Cancelled)?], from_row)?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// The attempt that last gave the session away.
pub fn last_handed_over(db: &Connection, session: &SessionId) -> anyhow::Result<Option<MoveRow>> {
    let mut statement = db.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM moves WHERE session_id = ?1 AND outgoing AND state IN (?2, ?3)
         ORDER BY created_ms DESC, rowid DESC LIMIT 1"
    ))?;
    let [moved, done] = [MoveState::Moved, MoveState::Done];
    let states = (sql_name(&moved)?, sql_name(&done)?);
    Ok(statement
        .query_row(params![session.0, states.0, states.1], from_row)
        .optional()?)
}

/// The newest attempt of each session that exists or is arriving, oldest first. One that was to
/// bring back a session that is here in an older copy and was undone does not count.
pub fn latest(db: &Connection) -> anyhow::Result<Vec<MoveRow>> {
    let mut statement = db.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM (
             SELECT *, rowid AS added, row_number() OVER (
                 PARTITION BY session_id ORDER BY created_ms DESC, rowid DESC
             ) AS age FROM moves
             WHERE state != ?3 OR session_id NOT IN (SELECT id FROM sessions)
         )
         WHERE age = 1 AND (state IN (?1, ?2) OR session_id IN (SELECT id FROM sessions))
         ORDER BY created_ms, added"
    ))?;
    let [receiving, ready] = ARRIVING;
    let states = names(&[receiving, ready, MoveState::Undone])?;
    let rows = statement
        .query_map(rusqlite::params_from_iter(states), from_row)?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// Gives the session to the other device. This one write decides which device owns it: before it
/// this one does, after it the other. Only for an outgoing move that is `Installing`, whose
/// session is still locked as `Moving`; anything else is refused and changes nothing.
pub fn hand_over(db: &mut Connection, id: &MoveId) -> anyhow::Result<Session> {
    let tx = db.transaction()?;
    let row = get(&tx, id)?.context("there is no such move")?;
    ensure!(
        row.outgoing && row.state == MoveState::Installing,
        "a move that is {:?} cannot be handed over",
        row.state
    );
    let (place, epoch) =
        sessions::place(&tx, &row.session_id)?.context("the moving session is gone")?;
    let SessionPlace::Moving { device } = place else {
        bail!("the session is not locked for its move: {place:?}");
    };
    save(
        &tx,
        &MoveRow {
            state: MoveState::Moved,
            ..row.clone()
        },
    )?;
    let moved = SessionPlace::Moved {
        device_id: row.device_id,
        device,
    };
    let session = sessions::set_place(&tx, &row.session_id, &moved, epoch + 1)?
        .context("the moving session is gone")?;
    tx.commit()?;
    Ok(session)
}

/// Ends an attempt that was handed over, but whose go was never answered, for the owner takes the
/// session back. The caller unlocks the session in the same transaction.
pub fn take_back(tx: &Connection, id: &MoveId) -> anyhow::Result<()> {
    let changed = tx.execute(
        "UPDATE moves SET state = ?2, updated_ms = ?3 WHERE id = ?1 AND outgoing AND state = ?4",
        params![
            id.0,
            sql_name(&MoveState::Cancelled)?,
            now_ms(),
            sql_name(&MoveState::Moved)?
        ],
    )?;
    ensure!(changed == 1, "move {} was not handed over", id.0);
    Ok(())
}

fn names(states: &[MoveState]) -> anyhow::Result<Vec<String>> {
    states.iter().map(sql_name).collect()
}

fn from_row(row: &Row) -> rusqlite::Result<MoveRow> {
    let state: String = row.get(4)?;
    let plan: String = row.get(5)?;
    Ok(MoveRow {
        id: MoveId(row.get(0)?),
        session_id: SessionId(row.get(1)?),
        outgoing: row.get(2)?,
        device_id: DeviceId(row.get(3)?),
        state: from_sql_name(4, &state)?,
        plan: from_sql_json(5, &plan)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing;
    use serde_json::json;

    fn row(id: &str, session: &SessionId, outgoing: bool, state: MoveState) -> MoveRow {
        MoveRow {
            id: MoveId(id.into()),
            session_id: session.clone(),
            outgoing,
            device_id: DeviceId("ab12".into()),
            state,
            plan: json!({"parts": ["work"]}),
        }
    }

    fn to_laptop() -> SessionPlace {
        SessionPlace::Moving {
            device: "Laptop".into(),
        }
    }

    /// A session at epoch 4 whose move the other device has just said it is ready for.
    fn ready_to_hand_over(db: &Connection) -> MoveRow {
        let session = testing::session(db).id;
        sessions::set_place(db, &session, &to_laptop(), 4).unwrap();
        let row = row("m", &session, true, MoveState::Installing);
        save(db, &row).unwrap();
        row
    }

    fn ids(rows: &[MoveRow]) -> Vec<&str> {
        rows.iter().map(|row| row.id.0.as_str()).collect()
    }

    fn aged(db: &Connection, id: &str, created_ms: i64) {
        db.execute(
            "UPDATE moves SET created_ms = ?2 WHERE id = ?1",
            params![id, created_ms],
        )
        .unwrap();
    }

    #[test]
    fn a_move_is_saved_and_read_back() {
        let db = testing::db();
        let mut row = row("m", &SessionId("s".into()), true, MoveState::Waiting);
        save(&db, &row).unwrap();
        assert_eq!(get(&db, &row.id).unwrap(), Some(row.clone()));

        aged(&db, "m", 7);
        row.state = MoveState::Sending;
        row.plan = json!({"parts": []});
        save(&db, &row).unwrap();
        assert_eq!(get(&db, &row.id).unwrap(), Some(row));
        let created: i64 = db
            .query_row("SELECT created_ms FROM moves", [], |row| row.get(0))
            .unwrap();
        assert_eq!(created, 7, "saving again keeps when the attempt began");
        assert_eq!(get(&db, &MoveId("other".into())).unwrap(), None);
    }

    /// Saves `row` over what is stored, which must refuse it and stay as it was.
    fn refuses(db: &Connection, row: &MoveRow) {
        let stored = get(db, &row.id).unwrap();
        assert!(save(db, row).is_err(), "{row:?} over {stored:?}");
        assert_eq!(get(db, &row.id).unwrap(), stored);
    }

    #[test]
    fn a_late_save_cannot_undo_a_hand_over_or_reopen_an_end() {
        use MoveState::*;
        let mut db = testing::db();
        let mut row = ready_to_hand_over(&db);
        let late = row.clone();
        hand_over(&mut db, &row.id).unwrap();
        refuses(&db, &late);
        for state in [Waiting, Closing, Sending, Cancelled, Undone] {
            row.state = state;
            refuses(&db, &row);
        }

        row.state = Moved;
        row.plan = json!({"asked": 2});
        save(&db, &row).unwrap();
        assert_eq!(get(&db, &row.id).unwrap(), Some(row.clone()));
        row.state = Done;
        save(&db, &row).unwrap();

        for end in ENDS {
            let mut row = MoveRow {
                id: MoveId(format!("{end:?}")),
                state: end,
                ..row.clone()
            };
            save(&db, &row).unwrap();
            row.plan = json!({"asked": 3});
            save(&db, &row).unwrap();
            assert_eq!(get(&db, &row.id).unwrap(), Some(row.clone()));
            for state in [Installing, Moved, Ready, Done, Cancelled, Live, Undone] {
                if state != end {
                    row.state = state;
                    refuses(&db, &row);
                }
            }
        }
    }

    #[test]
    fn a_reused_id_changes_no_other_move() {
        let db = testing::db();
        let stored = row("m", &SessionId("s".into()), true, MoveState::Sending);
        save(&db, &stored).unwrap();
        let later = MoveRow {
            state: MoveState::Installing,
            ..stored
        };
        refuses(
            &db,
            &MoveRow {
                session_id: SessionId("other".into()),
                ..later.clone()
            },
        );
        refuses(
            &db,
            &MoveRow {
                outgoing: false,
                ..later.clone()
            },
        );
        refuses(
            &db,
            &MoveRow {
                device_id: DeviceId("cd34".into()),
                ..later.clone()
            },
        );
        save(&db, &later).unwrap();
    }

    #[test]
    fn unfinished_leaves_out_every_end() {
        use MoveState::*;
        let db = testing::db();
        let states = [
            Waiting, Closing, Sending, Installing, Moved, Done, Cancelled, Receiving, Ready, Live,
            Undone,
        ];
        for (at, state) in states.into_iter().enumerate() {
            let name = format!("{state:?}");
            let outgoing = at < 7;
            save(&db, &row(&name, &SessionId("s".into()), outgoing, state)).unwrap();
            aged(&db, &name, at as i64);
        }
        assert_eq!(
            ids(&unfinished(&db).unwrap()),
            [
                "Waiting",
                "Closing",
                "Sending",
                "Installing",
                "Moved",
                "Receiving",
                "Ready"
            ]
        );
    }

    #[test]
    fn latest_is_the_newest_attempt_of_each_session_here_or_arriving() {
        let db = testing::db();
        let here = testing::session(&db).id;
        let (arriving, undone, deleted) = (
            SessionId("arriving".into()),
            SessionId("undone".into()),
            SessionId("deleted".into()),
        );
        let rows = [
            row("here-new", &here, true, MoveState::Done),
            row("here-old", &here, true, MoveState::Cancelled),
            row("arriving", &arriving, false, MoveState::Ready),
            row("here-undone", &here, false, MoveState::Undone),
            row("undone-old", &undone, false, MoveState::Receiving),
            row("undone-new", &undone, false, MoveState::Undone),
            row("deleted", &deleted, true, MoveState::Moved),
        ];
        for (row, created_ms) in rows.iter().zip([20, 10, 30, 70, 40, 50, 60]) {
            save(&db, row).unwrap();
            aged(&db, &row.id.0, created_ms);
        }
        assert_eq!(ids(&latest(&db).unwrap()), ["here-new", "arriving"]);
    }

    #[test]
    fn hand_over_gives_the_session_to_the_other_device() {
        let mut db = testing::db();
        let row = ready_to_hand_over(&db);
        let session = hand_over(&mut db, &row.id).unwrap();
        let moved = SessionPlace::Moved {
            device_id: row.device_id.clone(),
            device: "Laptop".into(),
        };
        assert_eq!(session.place, moved);
        assert_eq!(
            sessions::place(&db, &row.session_id).unwrap(),
            Some((moved, 5))
        );
        assert!(!sessions::runs_here(&db, &row.session_id).unwrap());
        assert_eq!(
            get(&db, &row.id).unwrap(),
            Some(MoveRow {
                state: MoveState::Moved,
                ..row
            })
        );
    }

    #[test]
    fn hand_over_is_all_or_nothing() {
        for (table, column) in [
            ("moves", "state"),
            ("sessions", "place_json"),
            ("sessions", "epoch"),
        ] {
            let mut db = testing::db();
            let row = ready_to_hand_over(&db);
            db.execute_batch(&format!(
                "CREATE TRIGGER refuse AFTER UPDATE OF {column} ON {table}
                 BEGIN SELECT RAISE(ABORT, 'the disk is full'); END"
            ))
            .unwrap();
            assert!(hand_over(&mut db, &row.id).is_err(), "{table}.{column}");
            db.execute_batch("DROP TRIGGER refuse").unwrap();

            assert!(db.is_autocommit());
            assert_eq!(get(&db, &row.id).unwrap(), Some(row.clone()));
            assert_eq!(
                sessions::place(&db, &row.session_id).unwrap(),
                Some((to_laptop(), 4)),
                "{table}.{column}"
            );
            hand_over(&mut db, &row.id).unwrap();
        }
    }

    #[test]
    fn hand_over_refuses_a_move_that_is_not_ready_for_it() {
        use MoveState::*;
        let mut db = testing::db();
        let ready = ready_to_hand_over(&db);
        let refused = |db: &mut Connection, row: &MoveRow, place: &SessionPlace| {
            assert!(hand_over(db, &row.id).is_err(), "{row:?} {place:?}");
            assert_eq!(get(db, &row.id).unwrap().as_ref(), Some(row));
            assert_eq!(
                sessions::place(db, &row.session_id).unwrap(),
                Some((place.clone(), 4))
            );
        };
        for state in [Waiting, Closing, Sending, Moved, Done, Cancelled] {
            let row = row(&format!("{state:?}"), &ready.session_id, true, state);
            save(&db, &row).unwrap();
            refused(&mut db, &row, &to_laptop());
        }
        let incoming = row("in", &ready.session_id, false, Installing);
        save(&db, &incoming).unwrap();
        refused(&mut db, &incoming, &to_laptop());

        sessions::set_place(&db, &ready.session_id, &SessionPlace::Here, 4).unwrap();
        refused(&mut db, &ready, &SessionPlace::Here);
        assert!(hand_over(&mut db, &MoveId("other".into())).is_err());
    }
}
