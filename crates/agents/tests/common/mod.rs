//! Reading the recordings of real Claude Code sessions in `tests/fixtures`, and turning the
//! host's recorded lines into the inputs a user would have given.
#![allow(dead_code, reason = "each test file uses its own share of these")]

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use feresa_agents::claude::control;
use feresa_agents::{Input, ThreadStart};
use feresa_protocol::{Decision, ImageInput, ItemBody, ItemId, ThreadState};
use serde_json::Value;

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

#[derive(Clone)]
pub struct Record {
    pub ts: i64,
    pub proc_id: u64,
    pub dir: String,
    pub line: String,
}

pub fn records(name: &str) -> Vec<Record> {
    let text = fs::read_to_string(fixtures().join(name)).unwrap();
    text.lines()
        .map(|l| {
            let v: Value = serde_json::from_str(l).unwrap();
            Record {
                ts: v["ts"].as_i64().unwrap(),
                proc_id: v["proc"].as_u64().unwrap(),
                dir: v["dir"].as_str().unwrap().to_string(),
                line: v["line"].as_str().unwrap().to_string(),
            }
        })
        .collect()
}

pub fn all_fixtures() -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(fixtures())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".jsonl"))
        .collect();
    names.sort();
    names
}

pub fn spec_from_args(args: &[String]) -> ThreadStart {
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    ThreadStart {
        cwd: std::env::temp_dir(),
        resume: value("--resume"),
        model: value("--model"),
        effort: None,
        mode: value("--permission-mode"),
        continue_interrupted: false,
        mcp: None,
        rules: None,
        temp: None,
        sets_progress: false,
        without_folders_own: false,
    }
}

/// The input a user would have given for a recorded host line, given the thread so far.
pub fn host_input(line: &Value, state: &ThreadState, n: usize) -> Option<Input> {
    match line["type"].as_str()? {
        "user" => {
            let mut text = String::new();
            let mut images = Vec::new();
            for block in line["message"]["content"].as_array()? {
                match block["type"].as_str()? {
                    "text" => text.push_str(block["text"].as_str()?),
                    "image" => images.push(ImageInput {
                        media_type: block["source"]["media_type"].as_str()?.to_string(),
                        data_base64: block["source"]["data"].as_str()?.to_string(),
                    }),
                    _ => {}
                }
            }
            Some(Input::Send {
                item_id: ItemId(format!("user-{n}")),
                text,
                images,
                uuid: line["uuid"]
                    .as_str()
                    .map_or_else(|| format!("uuid-{n}"), String::from),
            })
        }
        "control_request" => {
            let request = &line["request"];
            match request["subtype"].as_str()? {
                "interrupt" => Some(Input::Stop),
                "stop_task" => Some(Input::StopTask {
                    task_id: request["task_id"].as_str()?.to_string(),
                }),
                "set_model" => Some(Input::SetModel {
                    model: request["model"].as_str()?.to_string(),
                    effort: None,
                }),
                "set_permission_mode" => Some(Input::SetMode {
                    mode: request["mode"].as_str()?.to_string(),
                }),
                "remote_control" => Some(Input::RemoteControl {
                    enabled: request["enabled"].as_bool()?,
                }),
                _ => None,
            }
        }
        "control_response" => {
            let answer = &line["response"]["response"];
            if answer.get("behavior").is_none() {
                return Some(Input::Hook {
                    id: line["response"]["request_id"].as_str()?.to_string(),
                    answer: control::hook_answer(answer),
                });
            }
            let allow = answer["behavior"] == "allow";
            let pending = state.items.iter().rev().find(|item| match &item.body {
                ItemBody::Approval(a) => a.state == Decision::Pending,
                ItemBody::Question(q) => q.state == Decision::Pending,
                ItemBody::PlanProposal { state, .. } => *state == Decision::Pending,
                _ => false,
            })?;
            let item_id = pending.id.clone();
            Some(match &pending.body {
                ItemBody::Approval(_) => Input::Approval {
                    item_id,
                    decision: if !allow {
                        Decision::Denied
                    } else if answer.get("updatedPermissions").is_some() {
                        Decision::AllowedForSession
                    } else {
                        Decision::Allowed
                    },
                },
                ItemBody::Question(q) => {
                    let given = &answer["updatedInput"]["answers"];
                    let answers = q
                        .prompts
                        .iter()
                        .map(|p| {
                            given[&p.question]
                                .as_str()
                                .map(|s| s.split(", ").map(String::from).collect())
                                .unwrap_or_default()
                        })
                        .collect();
                    Input::Question { item_id, answers }
                }
                _ => Input::Plan {
                    item_id,
                    approve: allow,
                    feedback: answer["message"].as_str().map(String::from),
                },
            })
        }
        _ => None,
    }
}

/// The recordings were made by another host with its own request ids; a reply from the CLI is
/// given the id this side used for the same request.
pub fn with_our_ids(line: &str, our_ids: &HashMap<String, String>) -> String {
    if let Ok(mut reply) = serde_json::from_str::<Value>(line)
        && reply["type"] == "control_response"
        && let Some(ours) = reply["response"]["request_id"]
            .as_str()
            .and_then(|theirs| our_ids.get(theirs))
    {
        reply["response"]["request_id"] = ours.clone().into();
        return reply.to_string();
    }
    line.to_string()
}

/// Notes the id this side gave the request a recorded host line stands for.
pub fn learn_ids(recorded: &Value, written: &[Value], our_ids: &mut HashMap<String, String>) {
    if let (Some(theirs), Some(ours)) = (
        recorded["request_id"].as_str(),
        written
            .iter()
            .find(|w| w["type"] == "control_request")
            .and_then(|w| w["request_id"].as_str()),
    ) {
        our_ids.insert(theirs.to_string(), ours.to_string());
    }
}
