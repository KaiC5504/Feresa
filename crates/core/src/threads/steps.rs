//! Holds a chat's Claude to the list of steps the owner follows as Progress.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use feresa_agents::ThreadStart;
use feresa_protocol::{Item, ItemBody, ItemId, MCP_SERVER, McpServer};

/// The tool calls that make a message's work worth a list.
const FIRST: u32 = 5;
/// The tool calls after which one that did not change is asked about.
const STALE: u32 = 15;
/// Calls made together are refused together; one this much later is a new try.
const ROUND: Duration = Duration::from_secs(3);
/// The refused rounds with no change of the list after which its work goes first, as something
/// keeps it from the tool.
const MOST: u32 = 2;

const NO_LIST: &str = "Feresa held this call; nothing is wrong with it. The owner follows your work as Progress, and has no list for it yet. Call set_progress (mcp__feresa__set_progress) with 3 to 7 short steps for all you are doing now, then make this call again. If you do not have that tool, just make this call again: it runs the third time at the latest.";
const NOT_MOVED: &str = "Feresa held this call; nothing is wrong with it. Progress has not moved for a while. Call set_progress (mcp__feresa__set_progress) with the step you are at now, also when it is still the same one, then make this call again. If you do not have that tool, just make this call again: it runs the third time at the latest.";

#[derive(Debug, Default)]
pub(super) struct Steps {
    /// Its Claude has the tool; one an older core started may not.
    has_tool: bool,
    /// The main agent's tool calls since the owner's message or the last change of the list.
    calls: u32,
    /// Those counted already, as each is told of more than once.
    counted: HashSet<ItemId>,
    /// The list is for the owner's last message.
    listed: bool,
    refused: u32,
    refused_at: Option<Instant>,
}

impl Steps {
    pub fn of(start: &ThreadStart) -> Steps {
        Steps {
            has_tool: start.sets_progress,
            ..Steps::default()
        }
    }

    pub fn message(&mut self) {
        self.calls = 0;
        self.listed = false;
        self.refused = 0;
        self.refused_at = None;
    }

    pub fn saw(&mut self, item: &Item) {
        match &item.body {
            ItemBody::Todo { .. } => self.set(),
            ItemBody::ToolStep(_) | ItemBody::Subagent { .. }
                if item.parent_id.is_none() && self.counted.insert(item.id.clone()) =>
            {
                self.calls += 1;
            }
            _ => {}
        }
    }

    fn set(&mut self) {
        self.calls = 0;
        self.listed = true;
        self.refused = 0;
        self.refused_at = None;
    }

    /// What to refuse the main agent's next call with, given the servers its Claude named.
    pub fn hold(&mut self, servers: &[McpServer], now: Instant) -> Option<&'static str> {
        // The first turn may begin while the server still starts.
        let there = |s: &McpServer| {
            s.name == MCP_SERVER && matches!(s.status.as_str(), "connected" | "pending")
        };
        if !servers.iter().any(there) {
            return None;
        }
        let text = match self.listed {
            _ if !self.has_tool => return None,
            false if self.calls > FIRST => NO_LIST,
            true if self.calls > STALE => NOT_MOVED,
            _ => return None,
        };
        let same_round = self
            .refused_at
            .is_some_and(|at| now.duration_since(at) < ROUND);
        if !same_round {
            if self.refused == MOST {
                return None;
            }
            self.refused += 1;
            if self.refused == MOST {
                tracing::warn!("Claude does not set its steps, so this message's calls go on");
            }
        }
        self.refused_at = Some(now);
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn servers(status: &str) -> [McpServer; 1] {
        [McpServer {
            name: MCP_SERVER.into(),
            status: status.into(),
        }]
    }

    fn after(calls: u32, steps: &mut Steps) -> Option<&'static str> {
        for _ in 0..calls {
            steps.calls += 1;
        }
        steps.hold(&servers("connected"), Instant::now())
    }

    fn new() -> Steps {
        Steps {
            has_tool: true,
            ..Steps::default()
        }
    }

    #[test]
    fn work_is_held_until_there_is_a_list_and_again_when_it_does_not_move() {
        let mut steps = new();
        assert_eq!(after(FIRST, &mut steps), None);
        assert_eq!(after(1, &mut steps), Some(NO_LIST));
        assert_eq!(after(1, &mut steps), Some(NO_LIST));
        steps.set();
        assert_eq!(after(STALE, &mut steps), None);
        assert_eq!(after(1, &mut steps), Some(NOT_MOVED));
        steps.set();
        assert_eq!(after(1, &mut steps), None);
        steps.message();
        assert_eq!(after(FIRST, &mut steps), None);
        assert_eq!(after(1, &mut steps), Some(NO_LIST));
    }

    #[test]
    fn a_claude_that_cannot_set_it_is_let_go() {
        let mut steps = new();
        let begun = Instant::now();
        after(FIRST + 1, &mut steps);
        for round in 1..=MOST {
            let at = begun + ROUND * 2 * round;
            // Two calls made together count once.
            for _ in 0..2 {
                let held = steps.hold(&servers("connected"), at);
                assert_eq!(held, (round < MOST).then_some(NO_LIST), "{round}");
            }
        }
        steps.message();
        assert_eq!(after(FIRST + 1, &mut steps), Some(NO_LIST));
        let mut old = Steps::default();
        assert_eq!(after(FIRST + 1, &mut old), None);
    }

    #[test]
    fn work_is_held_only_while_feresas_server_is_there() {
        let mut steps = new();
        after(FIRST + 1, &mut steps);
        let now = Instant::now();
        assert_eq!(steps.hold(&[], now), None);
        assert_eq!(steps.hold(&servers("failed"), now), None);
        assert_eq!(steps.hold(&servers("pending"), now), Some(NO_LIST));
    }
}
