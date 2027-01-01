//! The commands that go on in the background after their call, and so fail once it is over.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use feresa_agents::driver::{HookAsk, HookPoint};
use serde_json::json;

use super::{Cause, MAX_READ};

/// Those of one chat.
#[derive(Default)]
pub(crate) struct LeftRunning {
    /// By their calls.
    asks: HashMap<String, HookAsk>,
    /// What failed in the background and has an answer, which nobody can be told before the next
    /// call, with the subagent it is for.
    untold: Vec<(Option<String>, Cause)>,
}

impl LeftRunning {
    /// Whether the command goes on. What it printed so far is in its file too.
    pub(super) fn keep(&mut self, ask: &HookAsk) -> bool {
        let goes_on = ask.point == HookPoint::AfterTool && file(ask).is_some();
        if let (true, Some(call)) = (goes_on, &ask.call) {
            self.asks.insert(call.clone(), ask.clone());
        }
        goes_on
    }

    pub(super) fn take(&mut self, call: &str) -> Option<HookAsk> {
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

    pub(super) fn to_tell(&mut self, agent: Option<&str>) -> Vec<Cause> {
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
