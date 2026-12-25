//! An agent keeps the `feresa-core mcp` it started with across updates. `golden/agent_calls.json`
//! holds what those of the oldest protocol still answered send and read. Samples are added to it,
//! never changed: a failure here means that change would take Feresa's tools from running agents.

use std::collections::BTreeSet;

use feresa_protocol::*;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

#[derive(Deserialize)]
struct Recorded {
    protocol: u32,
    requests: Vec<Value>,
    answers: Vec<Value>,
    updating: Value,
    maybe_done: Value,
    events: Vec<Value>,
    calls: Vec<Sample>,
}

#[derive(Deserialize)]
struct Sample {
    method: String,
    params: Value,
    result: Value,
}

fn recorded() -> Recorded {
    serde_json::from_str(include_str!("golden/agent_calls.json")).unwrap()
}

/// What `now` lacks of `recorded`, or holds otherwise. Fields that are new are no loss.
fn lost(recorded: &Value, now: &Value, at: &str) -> Vec<String> {
    match (recorded, now) {
        (Value::Object(old), Value::Object(new)) => old
            .iter()
            .flat_map(|(key, old)| match new.get(key) {
                Some(new) => lost(old, new, &format!("{at}.{key}")),
                None => vec![format!("{at}.{key} is gone")],
            })
            .collect(),
        (Value::Array(old), Value::Array(new)) if old.len() == new.len() => old
            .iter()
            .zip(new)
            .enumerate()
            .flat_map(|(index, (old, new))| lost(old, new, &format!("{at}[{index}]")))
            .collect(),
        (old, new) if old == new => Vec::new(),
        (old, new) => vec![format!("{at} was {old} and is {new}")],
    }
}

/// What is lost of `recorded` once it has gone through today's `T`.
fn through<T: serde::Serialize + DeserializeOwned>(recorded: &Value, at: &str) -> Vec<String> {
    match serde_json::from_value::<T>(recorded.clone()) {
        Ok(parsed) => lost(recorded, &serde_json::to_value(parsed).unwrap(), at),
        Err(err) => vec![format!("{at} cannot be read any more: {err}")],
    }
}

struct Check {
    samples: Vec<Sample>,
    listed: BTreeSet<&'static str>,
    problems: Vec<String>,
}

impl AgentCallVisitor for Check {
    fn visit<M: AgentCall>(&mut self) {
        self.listed.insert(M::NAME);
        let mut sampled = false;
        for sample in self.samples.iter().filter(|it| it.method == M::NAME) {
            sampled = true;
            let at = |part: &str| format!("{} {part}", M::NAME);
            self.problems
                .extend(through::<M::Params>(&sample.params, &at("params")));
            self.problems
                .extend(through::<M::Result>(&sample.result, &at("result")));
        }
        if !sampled {
            self.problems.push(format!(
                "{} has no sample in golden/agent_calls.json",
                M::NAME
            ));
        }
    }
}

#[test]
fn every_call_of_a_running_agent_stays_readable() {
    let recorded = recorded();
    assert_eq!(recorded.protocol, OLDEST_AGENT_PROTOCOL);
    let mut check = Check {
        samples: recorded.calls,
        listed: BTreeSet::new(),
        problems: Vec::new(),
    };
    visit_agent_calls(&mut check);
    let unlisted = check
        .samples
        .iter()
        .filter(|it| !check.listed.contains(it.method.as_str()))
        .map(|it| format!("{} is no longer answered", it.method));
    check.problems.extend(unlisted);
    assert!(check.problems.is_empty(), "{:#?}", check.problems);
}

#[test]
fn the_frames_around_them_stay_readable() {
    let recorded = recorded();
    let mut problems = Vec::new();
    for request in &recorded.requests {
        problems.extend(through::<ClientFrame>(request, "request"));
    }
    let failures = [&recorded.updating, &recorded.maybe_done];
    for answer in recorded.answers.iter().chain(failures) {
        problems.extend(through::<ServerFrame>(answer, "answer"));
    }
    assert_eq!(recorded.updating["error"]["message"], UPDATING);
    assert_eq!(recorded.maybe_done["error"]["message"], MAYBE_DONE);
    for event in &recorded.events {
        problems.extend(through::<ServerFrame>(event, "event"));
        assert_eq!(event["event"], OnDeviceRunOutput::NAME);
        problems.extend(through::<DeviceRunOutput>(&event["data"], "event data"));
    }
    assert!(problems.is_empty(), "{problems:#?}");
}
