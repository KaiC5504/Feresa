use std::collections::HashMap;
use std::time::Duration;

use feresa_protocol::ThreadId;
use tokio::time::Instant;

/// How many times in a row an agent that dies in the middle of a turn is started again.
pub(crate) const MAX_RESUMES: u32 = 3;
/// While a turn runs, changes reach the database at most this often.
pub(crate) const SAVE_INTERVAL: Duration = Duration::from_secs(1);
pub(crate) const DEFAULT_TAIL: u32 = 200;
/// The most items `thread.open` and `thread.items` return at once.
pub(crate) const MAX_PAGE: u32 = 1000;

/// When agents with nothing to do are let go, and how long an agent's answer is waited for. A
/// running agent is never let go.
#[derive(Debug, Clone)]
pub struct Policy {
    pub idle_timeout: Duration,
    pub max_idle_agents: usize,
    /// How long `thread.context` waits for the agent's report before answering with the last
    /// one kept.
    pub context_timeout: Duration,
    /// An agent whose tape holds more stdout than this is let go at its next quiet moment, so
    /// a later core never has to replay more; the next message resumes it.
    pub max_tape_bytes: u64,
    /// How long an agent with nothing else to do gets to start on a message it was given before
    /// the message goes to a new one. Claude Code has taken 19 s to get to one.
    pub unread_timeout: Duration,
    /// How long a new agent waits for the chat's earlier one to exit. A killed process can take many
    /// seconds to end on a busy PC, and the chat does not try again by itself. Opening the chat
    /// can wait for this too.
    pub earlier_timeout: Duration,
    /// How often the PC's load is read while a chat works or a window shows it.
    pub load_every: Duration,
    /// How long CPU or RAM stays at the limit before it counts as too high.
    pub load_hold: Duration,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            idle_timeout: Duration::from_secs(30 * 60),
            max_idle_agents: 5,
            context_timeout: Duration::from_secs(5),
            max_tape_bytes: 1 << 30,
            unread_timeout: Duration::from_secs(2 * 60),
            earlier_timeout: Duration::from_secs(20),
            load_every: Duration::from_secs(2),
            load_hold: Duration::from_secs(30),
        }
    }
}

/// An agent with nothing to do. One under Remote Control never times out, since the phone may
/// drive it at any time, but it still counts toward the limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Idle {
    pub since: Instant,
    pub remote: bool,
}

impl Idle {
    /// When it times out, if it does.
    pub fn due(&self, policy: &Policy) -> Option<Instant> {
        (!self.remote).then(|| self.since + policy.idle_timeout)
    }
}

/// The idle agents to let go now: those idle too long, and the longest idle beyond the limit.
pub(crate) fn to_drop(
    idle: &HashMap<ThreadId, Idle>,
    now: Instant,
    policy: &Policy,
) -> Vec<(ThreadId, Instant)> {
    let mut by_age: Vec<(ThreadId, Idle)> =
        idle.iter().map(|(id, idle)| (id.clone(), *idle)).collect();
    by_age.sort_by_key(|(_, idle)| idle.since);
    let excess = by_age.len().saturating_sub(policy.max_idle_agents);
    by_age
        .into_iter()
        .enumerate()
        .filter(|(index, (_, idle))| {
            *index < excess || idle.due(policy).is_some_and(|at| now >= at)
        })
        .map(|(_, (id, idle))| (id, idle.since))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_agents_go_by_age_and_by_count() {
        let now = Instant::now();
        let policy = Policy {
            idle_timeout: Duration::from_secs(60),
            max_idle_agents: 2,
            ..Policy::default()
        };
        let idle_for = |secs| Idle {
            since: now - Duration::from_secs(secs),
            remote: false,
        };
        let id = |name: &str| ThreadId(name.into());
        let ids = |dropped: Vec<(ThreadId, Instant)>| {
            let mut ids: Vec<String> = dropped.into_iter().map(|(id, _)| id.0).collect();
            ids.sort();
            ids
        };

        let idle = HashMap::from([(id("a"), idle_for(10)), (id("b"), idle_for(20))]);
        assert!(to_drop(&idle, now, &policy).is_empty());

        let idle = HashMap::from([
            (id("a"), idle_for(10)),
            (id("b"), idle_for(30)),
            (id("c"), idle_for(20)),
            (id("d"), idle_for(5)),
        ]);
        assert_eq!(ids(to_drop(&idle, now, &policy)), ["b", "c"]);

        let idle = HashMap::from([(id("a"), idle_for(60)), (id("b"), idle_for(59))]);
        assert_eq!(ids(to_drop(&idle, now, &policy)), ["a"]);
    }

    #[test]
    fn only_the_five_latest_remote_chats_stay_warm() {
        let now = Instant::now();
        let policy = Policy::default();
        let remote = |hours: u64| Idle {
            since: now - Duration::from_secs(hours * 3600),
            remote: true,
        };
        let idle: HashMap<ThreadId, Idle> = (1..=7)
            .map(|n| (ThreadId(format!("r{n}")), remote(n)))
            .collect();
        let mut dropped: Vec<String> = to_drop(&idle, now, &policy)
            .into_iter()
            .map(|(id, _)| id.0)
            .collect();
        dropped.sort();
        // Hours past the idle timeout, the five used last stay; the two oldest go.
        assert_eq!(dropped, ["r6", "r7"]);
    }
}
