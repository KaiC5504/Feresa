//! The commands that go on in the background after their call, and so fail once it is over.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use feresa_agents::driver::{HookAsk, HookPoint};
use serde_json::json;

use super::{Cause, MAX_READ};
use crate::store::now_ms;

/// Those of one chat.
#[derive(Default)]
pub(crate) struct LeftRunning {
    /// By their calls, with when those were over.
    asks: HashMap<String, (i64, HookAsk)>,
    /// What failed in the background and has an answer, which nobody can be told before the next
    /// call, with the subagent it is for.
    untold: Vec<(Option<String>, Cause)>,
}

impl LeftRunning {
    /// Whether the command goes on. What it printed so far is in its file too.
    pub(super) fn keep(&mut self, ask: &HookAsk) -> bool {
        let goes_on = ask.point == HookPoint::AfterTool && file(ask).is_some();
        if let (true, Some(call)) = (goes_on, &ask.call) {
            self.asks.insert(call.clone(), (now_ms(), ask.clone()));
        }
        goes_on
    }

    pub(super) fn take(&mut self, call: &str) -> Option<(i64, HookAsk)> {
        self.asks.remove(call)
    }

    pub(crate) fn calls(&self) -> Vec<String> {
        self.asks.keys().cloned().collect()
    }

    pub(super) fn tell_later(&mut self, agent: Option<&str>, causes: Vec<Cause>) {
        for cause in causes {
            let one = (agent.map(str::to_owned), cause);
            if !self.untold.contains(&one) {
                self.untold.push(one);
            }
        }
    }

    pub(super) fn take_untold(&mut self, agent: Option<&str>) -> Vec<Cause> {
        let now = self.untold.extract_if(.., |(of, _)| of.as_deref() == agent);
        now.map(|(_, cause)| cause).collect()
    }
}

/// Where Claude Code has a command's output go that it does not wait for.
fn file(ask: &HookAsk) -> Option<PathBuf> {
    ask.output["backgroundTaskId"].as_str()?;
    ask.output["backgroundOutputPath"].as_str().map(Into::into)
}

/// The call as if it had ended only now, with all that the command printed.
pub(super) fn ended(ask: HookAsk) -> HookAsk {
    let printed = file(&ask).and_then(|file| match end_of(&file) {
        Ok(printed) => Some(printed),
        Err(err) => {
            tracing::info!("what a command in the background printed is gone: {err}");
            None
        }
    });
    let output = json!({ "stdout": printed.unwrap_or_default() });
    HookAsk { output, ..ask }
}

fn end_of(file: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(file)?;
    let length = file.metadata()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(MAX_READ as u64)))?;
    let mut printed = Vec::new();
    file.take(MAX_READ as u64).read_to_end(&mut printed)?;
    Ok(String::from_utf8_lossy(&printed).into_owned())
}

#[cfg(test)]
mod tests {
    use feresa_protocol::TripKind;

    use super::*;

    #[test]
    fn a_subagent_and_its_chat_are_each_told_their_own_once() {
        let cause = |name: &str| Cause {
            kind: TripKind::Program,
            name: name.into(),
            python: None,
            in_project: false,
        };
        let mut left = LeftRunning::default();
        left.tell_later(Some("a1"), vec![cause("jq"), cause("fd")]);
        left.tell_later(Some("a1"), vec![cause("jq")]);
        left.tell_later(None, vec![cause("rg")]);
        assert_eq!(left.take_untold(Some("a2")), []);
        assert_eq!(left.take_untold(None), [cause("rg")]);
        assert_eq!(left.take_untold(Some("a1")), [cause("jq"), cause("fd")]);
        assert_eq!(left.take_untold(Some("a1")), []);
    }
}
