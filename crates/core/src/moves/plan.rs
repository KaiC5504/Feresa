//! What each side keeps of a move, and how the windows see it.

use std::path::PathBuf;

use feresa_protocol::{
    Arrival, DeviceId, Move, MoveId, MovePhase, MoveRunning, OnMoveChanged, ProjectId, SessionId,
    ThreadId,
};
use rusqlite::Connection;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::Hashes;
use super::wire::Prepare;
use super::work::Work;
use crate::events::Outbox;
use crate::store::moves::{self as store, MoveRow, MoveState};
use crate::store::now_ms;

/// What the device a session leaves keeps.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Outgoing {
    /// What the other device was called.
    pub device: String,
    pub thread_id: Option<ThreadId>,
    pub running: Option<MoveRunning>,
    pub project_folder: Option<String>,
    pub continue_with: Option<String>,
    /// The other device may know of the move, so it has to hear how it ends.
    pub announced: bool,
    /// Why it failed; a cancelled move without one was called off by the owner.
    pub why: Option<String>,
    pub left_out: Vec<String>,
    pub notes: Vec<String>,
    /// What was sent, which tells whether the folder has changed since.
    pub work: Option<Work>,
    /// The ignored files that were sent.
    pub ignored: Hashes,
}

/// What the device a session comes to keeps.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Incoming {
    pub device: String,
    pub prepare: Option<Prepare>,
    pub target: Option<Target>,
    pub installing: bool,
    /// Nothing but its undo follows.
    pub undoing: bool,
    pub landed: Option<Landed>,
    /// Ignored files changed here, which stayed as they were.
    pub stayed: Vec<String>,
    /// How the default branch here compares with `origin`, in sentences for the owner.
    pub latest: Option<String>,
    /// The project it is in, once the session is there.
    pub project_id: Option<ProjectId>,
    pub notes: Vec<String>,
}

/// Which project the session lands in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Target {
    Here { id: ProjectId, path: PathBuf },
    New { folder: PathBuf },
}

impl Target {
    pub fn repo(&self) -> &PathBuf {
        match self {
            Target::Here { path, .. } => path,
            Target::New { folder } => folder,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Landed {
    pub folder: PathBuf,
    pub branch: String,
    pub made_branch: bool,
    /// What the landing could not clear away after itself.
    #[serde(default)]
    pub left: Vec<String>,
}

/// A move with what this side keeps of it.
#[derive(Debug, Clone)]
pub(super) struct Kept<P> {
    pub id: MoveId,
    pub session_id: SessionId,
    pub device_id: DeviceId,
    pub state: MoveState,
    /// When it came to its phase.
    pub since_ms: i64,
    /// The bytes that are over, of how many.
    pub bytes: (u64, u64),
    pub plan: P,
}

pub(super) type Leaving = Kept<Outgoing>;
pub(super) type Coming = Kept<Incoming>;

/// The plan as it is stored, beside the time that belongs to the move whatever its direction.
#[derive(Serialize, Deserialize)]
struct Stored<P> {
    #[serde(default)]
    since_ms: i64,
    #[serde(flatten)]
    plan: P,
}

pub(super) trait Side: Serialize + DeserializeOwned + Clone + Send + 'static {
    const OUTGOING: bool;
    fn phase(state: MoveState, plan: &Self, bytes: (u64, u64)) -> MovePhase;
    fn shown(kept: &Kept<Self>) -> Move;
}

impl Side for Outgoing {
    const OUTGOING: bool = true;

    fn phase(state: MoveState, plan: &Self, (sent, total): (u64, u64)) -> MovePhase {
        match state {
            MoveState::Waiting => MovePhase::Waiting,
            MoveState::Closing => MovePhase::Closing,
            MoveState::Sending => MovePhase::Sending { sent, total },
            MoveState::Installing => MovePhase::Starting,
            MoveState::Moved => MovePhase::HandingOver,
            MoveState::Cancelled => match &plan.why {
                Some(why) => MovePhase::Failed { why: why.clone() },
                None => MovePhase::Cancelled,
            },
            _ => MovePhase::Done,
        }
    }

    fn shown(kept: &Leaving) -> Move {
        let Outgoing {
            device,
            thread_id,
            left_out,
            notes,
            ..
        } = kept.plan.clone();
        Move {
            id: kept.id.clone(),
            session_id: kept.session_id.clone(),
            thread_id,
            device_id: kept.device_id.clone(),
            device,
            phase: kept.phase(),
            updated_ms: kept.since_ms,
            left_out,
            notes,
            arriving: None,
        }
    }
}

impl Side for Incoming {
    const OUTGOING: bool = false;

    fn phase(state: MoveState, plan: &Self, (sent, total): (u64, u64)) -> MovePhase {
        match state {
            MoveState::Receiving if plan.installing => MovePhase::Starting,
            MoveState::Receiving => MovePhase::Sending { sent, total },
            MoveState::Ready => MovePhase::HandingOver,
            MoveState::Live => MovePhase::Done,
            _ => MovePhase::Cancelled,
        }
    }

    fn shown(kept: &Coming) -> Move {
        let plan = &kept.plan;
        let of = |text: fn(&Prepare) -> &String| {
            let prepare = plan.prepare.as_ref();
            prepare.map(text).cloned().unwrap_or_default()
        };
        let project_id = plan.project_id.clone().or(match &plan.target {
            Some(Target::Here { id, .. }) => Some(id.clone()),
            _ => None,
        });
        Move {
            id: kept.id.clone(),
            session_id: kept.session_id.clone(),
            thread_id: None,
            device_id: kept.device_id.clone(),
            device: plan.device.clone(),
            phase: kept.phase(),
            updated_ms: kept.since_ms,
            left_out: Vec::new(),
            notes: plan.notes.clone(),
            arriving: Some(Arrival {
                title: of(|it| &it.title),
                project: of(|it| &it.project),
                project_id,
            }),
        }
    }
}

impl<P: Side> Kept<P> {
    /// `None` for a move the other way.
    pub fn read(row: MoveRow) -> anyhow::Result<Option<Kept<P>>> {
        if row.outgoing != P::OUTGOING {
            return Ok(None);
        }
        let Stored { since_ms, plan } = serde_json::from_value(row.plan)?;
        Ok(Some(Kept {
            id: row.id,
            session_id: row.session_id,
            device_id: row.device_id,
            state: row.state,
            since_ms,
            bytes: (0, 0),
            plan,
        }))
    }

    pub fn get(db: &Connection, id: &MoveId) -> anyhow::Result<Option<Kept<P>>> {
        match store::get(db, id)? {
            Some(row) => Kept::read(row),
            None => Ok(None),
        }
    }

    pub fn phase(&self) -> MovePhase {
        P::phase(self.state, &self.plan, self.bytes)
    }

    /// Saves how far the move has come, and tells the windows.
    pub fn save(&mut self, db: &Connection, out: &mut Outbox) -> anyhow::Result<()> {
        let kind = |phase: &MovePhase| std::mem::discriminant(phase);
        let before = Kept::<P>::get(db, &self.id)?;
        let was = before.as_ref().map(|it| it.phase());
        // The session went when it was handed over, however long the answer took.
        let handed_over = before.is_some_and(|it| it.state == MoveState::Moved);
        if was.as_ref().map(kind) != Some(kind(&self.phase())) && !handed_over {
            self.since_ms = now_ms();
        }
        let stored = Stored {
            since_ms: self.since_ms,
            plan: self.plan.clone(),
        };
        store::save(
            db,
            &MoveRow {
                id: self.id.clone(),
                session_id: self.session_id.clone(),
                outgoing: P::OUTGOING,
                device_id: self.device_id.clone(),
                state: self.state,
                plan: serde_json::to_value(stored)?,
            },
        )?;
        out.broadcast::<OnMoveChanged>(&P::shown(self));
        Ok(())
    }

    pub fn shown(&self) -> Move {
        P::shown(self)
    }
}

pub(super) fn show(row: MoveRow) -> anyhow::Result<Move> {
    Ok(if row.outgoing {
        let kept: Option<Leaving> = Kept::read(row)?;
        kept.map(|it| it.shown())
    } else {
        let kept: Option<Coming> = Kept::read(row)?;
        kept.map(|it| it.shown())
    }
    .expect("read as the direction it has"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{testing, threads};
    use feresa_protocol::AgentKind;

    fn leaving(session: &SessionId) -> Leaving {
        Kept {
            id: MoveId("m".into()),
            session_id: session.clone(),
            device_id: DeviceId("ab12".into()),
            state: MoveState::Installing,
            since_ms: 0,
            bytes: (0, 0),
            plan: Outgoing::default(),
        }
    }

    #[test]
    fn the_time_is_that_of_the_phase() {
        let mut db = testing::db();
        let session = testing::session(&db).id;
        threads::create(&mut db, &session, AgentKind::Claude).unwrap();
        let mut out = Outbox::default();
        let mut kept = leaving(&session);
        kept.save(&db, &mut out).unwrap();
        assert!(kept.since_ms > 0);

        kept.since_ms = 7;
        kept.plan.notes.push("Something.".into());
        kept.save(&db, &mut out).unwrap();
        assert_eq!(kept.since_ms, 7, "only the plan changed");

        kept.state = MoveState::Moved;
        kept.save(&db, &mut out).unwrap();
        assert!(kept.since_ms > 7);
        kept.since_ms = 9;
        kept.save(&db, &mut out).unwrap();
        kept.state = MoveState::Done;
        kept.save(&db, &mut out).unwrap();
        let done = Leaving::get(&db, &kept.id).unwrap().unwrap();
        assert_eq!(
            done.shown().updated_ms,
            9,
            "it went when it was handed over"
        );
        assert_eq!(done.phase(), MovePhase::Done);
    }
}
