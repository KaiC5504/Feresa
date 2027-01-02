use feresa_protocol::{AfterMerge, AfterMergeState, FinishCard, ProjectId, SessionId, ThreadId};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use super::{exec, json, random_id};

/// A pull request a chat handed over, until nothing is left to do for it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    /// The row's own, so not in its JSON.
    #[serde(skip)]
    pub id: i64,
    pub project: ProjectId,
    pub session: SessionId,
    pub chat: ThreadId,
    /// Absent for work that was on the main branch already.
    pub pull: Option<u32>,
    /// The commit the chat handed over. No other one is merged.
    pub head: String,
    pub subject: String,
    pub body: String,
    pub step: Step,
    /// Claude finished the session already, and this is what it wrote for the card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<FinishCard>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Checks {
        since_ms: i64,
        done: u32,
        total: u32,
        /// How often GitHub would not merge it.
        refused: u8,
    },
    /// It is merged, and not all that follows has been done.
    Merged {
        at_ms: i64,
        /// The project's command has ended, or there is none.
        #[serde(default)]
        ran: bool,
        /// The project's iPhone app was tried, or needs no install.
        #[serde(default)]
        installed: bool,
    },
    /// All of that is done, and the session has yet to be checked for the card.
    Ended,
}

/// What follows a merge. Neither holds the other one up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Job {
    Command,
    Install,
}

impl Step {
    /// `installs` is whether the project has an iPhone app to install.
    pub fn merged(at_ms: i64, installs: bool) -> Step {
        Step::Merged {
            at_ms,
            ran: false,
            installed: !installs,
        }
    }

    /// Since when the job is due; `None` when it is not.
    pub fn due(&self, job: Job) -> Option<i64> {
        let Step::Merged {
            at_ms,
            ran,
            installed,
        } = *self
        else {
            return None;
        };
        let done = match job {
            Job::Command => ran,
            Job::Install => installed,
        };
        (!done).then_some(at_ms)
    }

    pub fn did(&mut self, job: Job) {
        let Step::Merged { ran, installed, .. } = self else {
            return;
        };
        match job {
            Job::Command => *ran = true,
            Job::Install => *installed = true,
        }
        if *ran && *installed {
            *self = Step::Ended;
        }
    }
}

impl Kept {
    pub fn waits(&self) -> bool {
        matches!(self.step, Step::Checks { .. })
    }
}

pub fn list(db: &Connection) -> anyhow::Result<Vec<Kept>> {
    let mut rows = db.prepare_cached("SELECT id, json FROM landings ORDER BY id")?;
    let rows = rows.query_map([], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))?;
    rows.map(|row| {
        let (id, text) = row?;
        let kept: Kept = serde_json::from_str(&text)?;
        Ok(Kept { id, ..kept })
    })
    .collect()
}

pub fn get(db: &Connection, id: i64) -> anyhow::Result<Option<Kept>> {
    Ok(list(db)?.into_iter().find(|kept| kept.id == id))
}

/// The session's pull request that waits for its checks.
pub fn waiting(db: &Connection, session: &SessionId) -> anyhow::Result<Option<Kept>> {
    let mut all = list(db)?.into_iter();
    Ok(all.find(|kept| kept.waits() && kept.session == *session))
}

/// All that is still to come for the session: the merge, or what runs after one.
pub fn of_session(db: &Connection, session: &SessionId) -> anyhow::Result<Vec<Kept>> {
    let mut all = list(db)?;
    all.retain(|kept| kept.session == *session);
    Ok(all)
}

pub fn add(db: &Connection, kept: &Kept) -> anyhow::Result<()> {
    exec(
        db,
        "INSERT INTO landings (project_id, json) VALUES (?1, ?2)",
        params![kept.project.0, serde_json::to_string(kept)?],
    )
}

/// `false` when it is not kept any more. Its card stays as it is now: only `set_card` changes it.
pub fn set(db: &Connection, kept: &Kept) -> anyhow::Result<bool> {
    let Some(now) = get(db, kept.id)? else {
        return Ok(false);
    };
    let card = now.card;
    write(
        db,
        &Kept {
            card,
            ..kept.clone()
        },
    )?;
    Ok(true)
}

pub fn set_card(db: &Connection, mut kept: Kept, card: Option<FinishCard>) -> anyhow::Result<()> {
    kept.card = card;
    write(db, &kept)
}

/// The session works again, so what Claude wrote for its card is not all of it any more.
pub fn forget_cards(db: &Connection, session: &SessionId) -> anyhow::Result<()> {
    for kept in of_session(db, session)? {
        if kept.card.is_some() {
            set_card(db, kept, None)?;
        }
    }
    Ok(())
}

fn write(db: &Connection, kept: &Kept) -> anyhow::Result<()> {
    exec(
        db,
        "UPDATE landings SET json = ?2 WHERE id = ?1",
        params![kept.id, serde_json::to_string(kept)?],
    )
}

/// `false` when it was not kept any more.
pub fn remove(db: &Connection, id: i64) -> anyhow::Result<bool> {
    Ok(db.execute("DELETE FROM landings WHERE id = ?1", [id])? > 0)
}

pub fn new_suggestion_id() -> anyhow::Result<String> {
    random_id("a-")
}

pub fn suggestion(db: &Connection, id: &str) -> anyhow::Result<Option<AfterMerge>> {
    let sql = "SELECT json FROM after_merge_suggestions WHERE id = ?1";
    json(db, sql, [id])
}

pub fn open_suggestions(db: &Connection, project: &ProjectId) -> anyhow::Result<Vec<AfterMerge>> {
    let sql = "SELECT json FROM after_merge_suggestions WHERE project_id = ?1";
    let mut found: Vec<AfterMerge> = super::jsons(db, sql, [&project.0])?;
    found.retain(|it| it.state == AfterMergeState::Open);
    Ok(found)
}

/// Saves it as its next revision.
pub fn save_suggestion(db: &Connection, it: &mut AfterMerge) -> anyhow::Result<()> {
    it.revision += 1;
    exec(
        db,
        "INSERT INTO after_merge_suggestions (id, project_id, json) VALUES (?1, ?2, ?3)
         ON CONFLICT (id) DO UPDATE SET json = ?3",
        params![it.id, it.project_id.0, serde_json::to_string(it)?],
    )
}
