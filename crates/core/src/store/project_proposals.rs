use feresa_protocol::{ProjectProposal, ProjectProposalState, ThreadId};
use rusqlite::{Connection, params};

use super::{exec, json, jsons, random_id};

const ID: &str = "p-";

pub fn new_id() -> anyhow::Result<String> {
    random_id(ID)
}

pub fn get(db: &Connection, id: &str) -> anyhow::Result<Option<ProjectProposal>> {
    json(db, "SELECT json FROM project_proposals WHERE id = ?1", [id])
}

/// The chat's proposals the owner has not decided on.
pub fn open_of(db: &Connection, thread: &ThreadId) -> anyhow::Result<Vec<ProjectProposal>> {
    let sql = "SELECT json FROM project_proposals WHERE thread_id = ?1";
    let mut found: Vec<ProjectProposal> = jsons(db, sql, [&thread.0])?;
    found.retain(|it| it.state == ProjectProposalState::Open);
    Ok(found)
}

/// Saves it as its next revision, without what is read anew each time it is shown.
pub fn save(db: &Connection, proposal: &mut ProjectProposal) -> anyhow::Result<()> {
    proposal.revision += 1;
    let kept = ProjectProposal {
        parent: String::new(),
        files: Vec::new(),
        ..proposal.clone()
    };
    let gone = "DELETE FROM project_proposals WHERE thread_id NOT IN (SELECT id FROM threads)";
    exec(db, gone, [])?;
    exec(
        db,
        "INSERT INTO project_proposals (id, thread_id, json) VALUES (?1, ?2, ?3)
         ON CONFLICT (id) DO UPDATE SET json = ?3",
        params![kept.id, kept.thread_id.0, serde_json::to_string(&kept)?],
    )
}
