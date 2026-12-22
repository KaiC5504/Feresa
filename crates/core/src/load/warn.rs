//! What a Claude is told about the load, and how often.

use std::time::Duration;

use serde::{Deserialize, Serialize};

const GAP: Duration = Duration::from_secs(30 * 60);
const MOST_IN_TURN: u32 = 3;
/// The subagents remembered as told; far more than run in one chat at a time.
const AGENTS_KEPT: usize = 200;

/// When a chat was told, kept with it so a restart of the core tells nobody twice.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Told {
    at_ms: Option<i64>,
    turn: String,
    in_turn: u32,
    agents: Vec<String>,
}

impl Told {
    /// Whether to tell now, noted as done when so. The main agent hears it once in `GAP` and
    /// `MOST_IN_TURN` times in one turn; a subagent once in its life.
    pub fn take(&mut self, now_ms: i64, turn: &str, agent: Option<&str>) -> bool {
        if let Some(agent) = agent {
            if self.agents.iter().any(|told| told == agent) {
                return false;
            }
            if self.agents.len() == AGENTS_KEPT {
                self.agents.remove(0);
            }
            self.agents.push(agent.to_owned());
            return true;
        }
        // A clock set back must not keep a chat from ever hearing it again.
        let lately = |at: i64| now_ms.abs_diff(at) < GAP.as_millis() as u64;
        if self.at_ms.is_some_and(lately) {
            return false;
        }
        if self.turn != turn {
            self.turn = turn.to_owned();
            self.in_turn = 0;
        }
        if self.in_turn == MOST_IN_TURN {
            return false;
        }
        self.at_ms = Some(now_ms);
        self.in_turn += 1;
        true
    }
}

/// A limit that is passed, and the part of the load that is the chat's own.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Cause {
    /// In percent of the whole PC.
    pub load: u8,
    pub own: f32,
}

/// `None` when the chat causes neither.
pub(super) fn text(cpu: Option<Cause>, ram: Option<Cause>) -> Option<String> {
    let part = |name: &str, cause: Cause| {
        let own = (cause.own * 100.0 / f32::from(cause.load.max(1))).min(100.0);
        format!(
            "{name} {}%, {own:.0}% of it from this chat's commands",
            cause.load
        )
    };
    let parts: Vec<String> = [("CPU", cpu), ("RAM", ram)]
        .into_iter()
        .filter_map(|(name, cause)| cause.map(|cause| part(name, cause)))
        .collect();
    (!parts.is_empty()).then(|| {
        format!(
            "Feresa: the PC is overloaded: {}. Start nothing heavy at the same time as something \
             else. Run builds and tests one at a time, with fewer jobs and at low priority.",
            parts.join("; ")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: i64 = 60_000;

    #[test]
    fn a_hundred_tools_in_a_row_bring_one_warning() {
        let mut told = Told::default();
        let count = (0..100).filter(|n| told.take(n * 5000, "t", None)).count();
        assert_eq!(count, 1);
    }

    #[test]
    fn a_five_hour_turn_brings_three_half_an_hour_apart() {
        let mut told = Told::default();
        let at: Vec<i64> = (0..300)
            .filter(|minute| told.take(minute * MINUTE, "t", None))
            .collect();
        assert_eq!(at, [0, 30, 60]);
        assert!(told.take(301 * MINUTE, "next turn", None));
    }

    #[test]
    fn a_new_turn_does_not_shorten_the_half_hour() {
        let mut told = Told::default();
        assert!(told.take(0, "t1", None));
        assert!(!told.take(29 * MINUTE, "t2", None));
        assert!(told.take(30 * MINUTE, "t2", None));
    }

    #[test]
    fn a_subagent_hears_it_once_apart_from_the_main_agent() {
        let mut told = Told::default();
        assert!(told.take(0, "t", Some("a")));
        assert!(told.take(0, "t", None));
        assert!(told.take(0, "t", Some("b")));
        assert!(!told.take(600 * MINUTE, "t9", Some("a")));
    }

    #[test]
    fn a_clock_set_back_does_not_silence_a_chat() {
        let mut told = Told::default();
        assert!(told.take(600 * MINUTE, "t", None));
        assert!(told.take(0, "t2", None));
    }

    #[test]
    fn the_text_names_the_load_and_the_chats_part_in_few_words() {
        let cpu = Cause {
            load: 98,
            own: 61.0,
        };
        let ram = Cause {
            load: 100,
            own: 30.0,
        };
        assert_eq!(text(None, None), None);
        assert_eq!(
            text(Some(cpu), None).unwrap(),
            "Feresa: the PC is overloaded: CPU 98%, 62% of it from this chat's commands. Start \
             nothing heavy at the same time as something else. Run builds and tests one at a time, \
             with fewer jobs and at low priority."
        );
        let both = text(Some(cpu), Some(ram)).unwrap();
        assert!(both.contains("CPU 98%, 62% of it from this chat's commands; RAM 100%, 30% of it"));
        assert!(both.len() <= 400, "{} characters", both.len());
    }
}
