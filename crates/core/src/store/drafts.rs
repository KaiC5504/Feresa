use feresa_protocol::{
    DraftCreateParams, DraftState, DraftUpdateParams, GithubLink, IssueDraft, ProjectId, SessionId,
};
use rusqlite::{Connection, params};

use super::{ID_ALPHABET, json, jsons, now_ms, random_id, row};

/// Why a draft was not changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    Missing,
    /// It was posted or discarded already.
    Closed(DraftState),
    /// Another device owns its session, and the draft with it.
    Elsewhere,
}

/// Whether another device owns the session of the draft's thread: it was moved there, or is on
/// its way back without a go yet.
const ELSEWHERE: &str = "EXISTS (SELECT 1 FROM threads t JOIN sessions s ON s.id = t.session_id
    WHERE t.id = drafts.thread_id AND json_extract(s.place_json, '$.type') IN ('moved', 'arriving'))";

/// A draft in the project of the thread's session. `None` when there is no such thread.
pub fn create(db: &Connection, new: DraftCreateParams) -> anyhow::Result<Option<IssueDraft>> {
    let sql = "SELECT s.project_id FROM threads t JOIN sessions s ON s.id = t.session_id
         WHERE t.id = ?1";
    let Some(project) = row(db, sql, [&new.thread_id.0], |row| row.get(0))? else {
        return Ok(None);
    };
    let now = now_ms();
    let mut draft = IssueDraft {
        id: String::new(),
        project_id: ProjectId(project),
        thread_id: Some(new.thread_id),
        title: new.title,
        body: new.body,
        labels: new.labels,
        assignees: new.assignees,
        state: DraftState::Draft,
        posted: None,
        created_ms: now,
        updated_ms: now,
    };
    // Six characters keep the id easy for Claude to repeat back, at the cost of the odd collision.
    for _ in 0..8 {
        draft.id = new_id()?;
        if add(db, &draft, "ON CONFLICT (id) DO NOTHING")? {
            return Ok(Some(draft));
        }
    }
    anyhow::bail!("no free draft id after eight tries")
}

pub fn get(db: &Connection, id: &str) -> anyhow::Result<Option<IssueDraft>> {
    json(db, "SELECT json FROM drafts WHERE id = ?1", [id])
}

/// The project's drafts still in state `draft`, oldest first, without those of sessions
/// another device owns.
pub fn list(db: &Connection, project_id: &ProjectId) -> anyhow::Result<Vec<IssueDraft>> {
    let sql = format!(
        "SELECT json FROM drafts
         WHERE project_id = ?1 AND json_extract(json, '$.state') = 'draft' AND NOT {ELSEWHERE}
         ORDER BY created_ms, rowid"
    );
    jsons(db, &sql, [&project_id.0])
}

/// The draft while it is still in state `draft` and no other device owns its session.
pub fn open(db: &Connection, id: &str) -> anyhow::Result<Result<IssueDraft, Refused>> {
    Ok(match get(db, id)? {
        None => Err(Refused::Missing),
        Some(draft) if draft.state != DraftState::Draft => Err(Refused::Closed(draft.state)),
        Some(_) if elsewhere(db, id)? => Err(Refused::Elsewhere),
        Some(draft) => Ok(draft),
    })
}

fn elsewhere(db: &Connection, id: &str) -> anyhow::Result<bool> {
    Ok(db.query_row(
        &format!("SELECT {ELSEWHERE} FROM drafts WHERE id = ?1"),
        [id],
        |row| row.get(0),
    )?)
}

/// Removes the session's drafts when another device owns it; otherwise they outlive it.
pub(super) fn remove_elsewhere(db: &Connection, session: &SessionId) -> anyhow::Result<()> {
    db.execute(
        &format!(
            "DELETE FROM drafts
             WHERE thread_id IN (SELECT id FROM threads WHERE session_id = ?1) AND {ELSEWHERE}"
        ),
        [&session.0],
    )?;
    Ok(())
}

/// Every draft of the session's chats, posted and discarded ones included.
pub(crate) fn of_session(db: &Connection, session: &SessionId) -> anyhow::Result<Vec<IssueDraft>> {
    let sql = "SELECT json FROM drafts
         WHERE thread_id IN (SELECT id FROM threads WHERE session_id = ?1)
         ORDER BY created_ms, rowid";
    jsons(db, sql, [&session.0])
}

/// Removes every draft of the session's chats.
pub(crate) fn remove_of_session(db: &Connection, session: &SessionId) -> anyhow::Result<()> {
    db.execute(
        "DELETE FROM drafts
         WHERE thread_id IN (SELECT id FROM threads WHERE session_id = ?1)",
        [&session.0],
    )?;
    Ok(())
}

/// Adds a draft that has its id already.
pub(crate) fn insert(db: &Connection, draft: &IssueDraft) -> anyhow::Result<()> {
    add(db, draft, "").map(drop)
}

/// `false` when its id is taken and `conflict` lets that pass.
fn add(db: &Connection, draft: &IssueDraft, conflict: &str) -> anyhow::Result<bool> {
    let added = db.execute(
        &format!(
            "INSERT INTO drafts (id, project_id, thread_id, json, created_ms, updated_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) {conflict}"
        ),
        params![
            draft.id,
            draft.project_id.0,
            draft.thread_id.as_ref().map(|id| &id.0),
            serde_json::to_string(draft)?,
            draft.created_ms,
            draft.updated_ms
        ],
    )?;
    Ok(added == 1)
}

/// Changes the fields that are `Some`.
pub fn update(
    db: &Connection,
    edit: DraftUpdateParams,
) -> anyhow::Result<Result<IssueDraft, Refused>> {
    change(db, &edit.draft_id, |draft| {
        if let Some(title) = edit.title {
            draft.title = title;
        }
        if let Some(body) = edit.body {
            draft.body = body;
        }
        if let Some(labels) = edit.labels {
            draft.labels = labels;
        }
        if let Some(assignees) = edit.assignees {
            draft.assignees = assignees;
        }
    })
}

pub fn discard(db: &Connection, id: &str) -> anyhow::Result<Result<IssueDraft, Refused>> {
    change(db, id, |draft| draft.state = DraftState::Discarded)
}

pub fn mark_posted(
    db: &Connection,
    id: &str,
    issue: GithubLink,
) -> anyhow::Result<Result<IssueDraft, Refused>> {
    change(db, id, |draft| {
        draft.state = DraftState::Posted;
        draft.posted = Some(issue);
    })
}

/// The project's posted drafts.
pub(crate) fn posted_in(
    db: &Connection,
    project_id: &ProjectId,
) -> anyhow::Result<Vec<IssueDraft>> {
    let sql = "SELECT json FROM drafts
         WHERE project_id = ?1 AND json_extract(json, '$.state') = 'posted'";
    jsons(db, sql, [&project_id.0])
}

/// Leads a posted draft to where its issue is now.
pub(crate) fn posted_as(
    db: &Connection,
    mut draft: IssueDraft,
    issue: GithubLink,
) -> anyhow::Result<IssueDraft> {
    draft.posted = Some(issue);
    write(db, draft)
}

fn write(db: &Connection, mut draft: IssueDraft) -> anyhow::Result<IssueDraft> {
    draft.updated_ms = now_ms();
    db.execute(
        "UPDATE drafts SET json = ?2, updated_ms = ?3 WHERE id = ?1",
        params![draft.id, serde_json::to_string(&draft)?, draft.updated_ms],
    )?;
    Ok(draft)
}

fn change(
    db: &Connection,
    id: &str,
    f: impl FnOnce(&mut IssueDraft),
) -> anyhow::Result<Result<IssueDraft, Refused>> {
    let mut draft = match open(db, id)? {
        Ok(draft) => draft,
        Err(refused) => return Ok(Err(refused)),
    };
    f(&mut draft);
    write(db, draft).map(Ok)
}

pub(crate) fn is_id(id: &str) -> bool {
    id.strip_prefix("d-")
        .is_some_and(|rest| rest.len() == 6 && rest.bytes().all(|b| ID_ALPHABET.contains(&b)))
}

fn new_id() -> anyhow::Result<String> {
    random_id("d-")
}

#[cfg(test)]
mod tests {
    use feresa_protocol::{AgentKind, DeviceId, Session, SessionPlace, ThreadId};

    use super::*;
    use crate::store::{sessions, testing, threads};

    #[test]
    fn ids_are_d_and_six_base32_characters() {
        for _ in 0..100 {
            let id = new_id().unwrap();
            assert!(is_id(&id), "{id}");
            let rest = id.strip_prefix("d-").unwrap();
            assert_eq!(rest.len(), 6, "{id}");
            assert!(rest.bytes().all(|b| ID_ALPHABET.contains(&b)), "{id}");
        }
    }

    fn draft_in(db: &mut Connection, session: &Session) -> (ThreadId, IssueDraft) {
        let thread = threads::create(db, &session.id, AgentKind::Claude)
            .unwrap()
            .unwrap()
            .thread
            .id;
        let draft = create(
            db,
            DraftCreateParams {
                thread_id: thread.clone(),
                title: "Tick".into(),
                body: String::new(),
                labels: Vec::new(),
                assignees: Vec::new(),
            },
        )
        .unwrap()
        .unwrap();
        (thread, draft)
    }

    fn owned_by_laptop() -> [SessionPlace; 2] {
        let (device_id, device) = (DeviceId("ab12".into()), "Laptop".to_owned());
        [
            SessionPlace::Moved {
                device_id: device_id.clone(),
                device: device.clone(),
            },
            SessionPlace::Arriving { device_id, device },
        ]
    }

    #[test]
    fn a_moved_sessions_drafts_are_not_listed() {
        let mut db = testing::db();
        let session = testing::session(&db);
        let (_, draft) = draft_in(&mut db, &session);
        let moving = SessionPlace::Moving {
            device: "Laptop".into(),
        };
        sessions::set_place(&db, &session.id, &moving, 1).unwrap();
        assert_eq!(
            list(&db, &session.project_id).unwrap(),
            std::slice::from_ref(&draft)
        );

        for place in owned_by_laptop() {
            sessions::set_place(&db, &session.id, &place, 2).unwrap();
            assert!(
                list(&db, &session.project_id).unwrap().is_empty(),
                "{place:?}"
            );
            assert_eq!(open(&db, &draft.id).unwrap(), Err(Refused::Elsewhere));
            assert_eq!(discard(&db, &draft.id).unwrap(), Err(Refused::Elsewhere));
            assert_eq!(get(&db, &draft.id).unwrap(), Some(draft.clone()));
        }

        sessions::set_place(&db, &session.id, &SessionPlace::Here, 3).unwrap();
        assert_eq!(
            list(&db, &session.project_id).unwrap(),
            std::slice::from_ref(&draft)
        );
        assert_eq!(open(&db, &draft.id).unwrap(), Ok(draft));
    }

    #[test]
    fn deleting_a_moved_session_does_not_bring_its_drafts_back() {
        let mut db = testing::db();
        let kept = testing::session(&db);
        let (_, kept_draft) = draft_in(&mut db, &kept);
        for place in owned_by_laptop() {
            let session = testing::session(&db);
            let (_, draft) = draft_in(&mut db, &session);
            sessions::set_place(&db, &session.id, &place, 1).unwrap();
            assert!(sessions::delete(&mut db, &session.id).unwrap());
            assert!(
                list(&db, &session.project_id).unwrap().is_empty(),
                "{place:?}"
            );
            assert_eq!(open(&db, &draft.id).unwrap(), Err(Refused::Missing));
        }
        assert!(sessions::delete(&mut db, &kept.id).unwrap());
        assert_eq!(list(&db, &kept.project_id).unwrap(), [kept_draft]);
    }

    #[test]
    fn a_draft_whose_chat_was_deleted_is_still_listed() {
        let mut db = testing::db();
        let session = testing::session(&db);
        let (thread, draft) = draft_in(&mut db, &session);
        db.execute("DELETE FROM threads WHERE id = ?1", [&thread.0])
            .unwrap();
        assert_eq!(
            list(&db, &session.project_id).unwrap(),
            std::slice::from_ref(&draft)
        );
        assert_eq!(open(&db, &draft.id).unwrap(), Ok(draft));
    }
}
