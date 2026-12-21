//! Claude Code's background tasks (sub-agents, shell commands, monitors, workflows) kept as the
//! thread's list. `background_tasks_changed` gives the whole live set each time it changes; the
//! `task_*` lines around it add what the set leaves out: when a task started, the tool call
//! behind it, and how it ended.
#![deny(clippy::iter_over_hash_type)]

use std::collections::BTreeMap;

use feresa_protocol::{BackgroundTask, ItemId, TaskEnd, TaskKind, TaskOutcome};
use serde_json::Value;

use super::wire::{LiveTask, TaskLine};

/// How long an ended task stays in the list, long enough for the window to show it leaving.
const KEEP_ENDED_MS: i64 = 10_000;
/// The most of a command line kept as a task's detail.
const MAX_DETAIL: usize = 200;

#[derive(Default)]
pub(super) struct Tasks {
    /// What `task_started` said, by task id. It can come just before or just after the task
    /// joins the live set.
    started: BTreeMap<String, Started>,
    /// How each task ended, from `task_updated` or `task_notification`, which come before it
    /// leaves the live set.
    outcomes: BTreeMap<String, TaskOutcome>,
    /// Whether this process has reported its live set; a CLI that predates it never does.
    seen: bool,
}

struct Started {
    task_type: Option<String>,
    tool: Option<String>,
    detail: Option<String>,
    item_id: Option<ItemId>,
    by_subagent: bool,
    at_ms: i64,
}

impl Tasks {
    pub fn seen(&self) -> bool {
        self.seen
    }

    /// `tool` is the name and input of the tool call that started the task, when known.
    pub fn started(
        &mut self,
        list: &mut [BackgroundTask],
        line: TaskLine,
        tool: Option<(&str, &Value)>,
        at_ms: i64,
    ) {
        let Some(id) = line.task_id else {
            return;
        };
        let task_type = line.task_type;
        let kind = kind_of(task_type.as_deref().unwrap_or_default(), tool.map(|t| t.0));
        let detail = match kind {
            TaskKind::Agent => line.subagent_type,
            TaskKind::Command | TaskKind::Monitor => tool
                .and_then(|(_, input)| input.get("command"))
                .and_then(Value::as_str)
                .map(one_line),
            TaskKind::Workflow => line.workflow_name,
            TaskKind::Other => None,
        };
        let started = Started {
            task_type,
            tool: tool.map(|t| t.0.to_string()),
            detail,
            item_id: line.tool_use_id.map(ItemId),
            by_subagent: line.parent_task_id.is_some() || line.owned_by_subagent,
            at_ms,
        };
        if let Some(task) = list.iter_mut().find(|t| t.id == id && t.ended.is_none()) {
            started.fill(task);
        }
        self.outcomes.remove(&id);
        self.started.insert(id, started);
    }

    /// A status from `task_updated` or `task_notification`; only how a task ended is kept.
    pub fn status(&mut self, list: &mut [BackgroundTask], id: String, status: &str) {
        let Some(outcome) = outcome_of(status) else {
            return;
        };
        let task = list.iter_mut().find(|t| t.id == id);
        match task {
            Some(BackgroundTask {
                ended: Some(end), ..
            }) => end.outcome = outcome,
            Some(_) => {
                self.outcomes.insert(id, outcome);
            }
            // Never in the live set, as a sub-agent's foreground command: nothing to keep.
            None => {
                self.started.remove(&id);
                self.outcomes.remove(&id);
            }
        }
    }

    /// Takes a new live set in place of the last one.
    pub fn live(&mut self, list: &mut Vec<BackgroundTask>, tasks: Vec<LiveTask>, at_ms: i64) {
        self.seen = true;
        let tasks: Vec<LiveTask> = tasks
            .into_iter()
            .filter(|t| !t.ambient && !t.task_id.is_empty())
            .collect();
        for task in list.iter_mut().filter(|t| t.ended.is_none()) {
            if !tasks.iter().any(|t| t.task_id == task.id) {
                let outcome = self.outcomes.remove(&task.id).unwrap_or(TaskOutcome::Done);
                task.ended = Some(TaskEnd { outcome, at_ms });
                self.started.remove(&task.id);
            }
        }
        for live in tasks {
            let started = self.started.get(&live.task_id);
            let at = list.iter().position(|t| t.id == live.task_id);
            let task = match at {
                Some(at) => &mut list[at],
                None => {
                    list.push(BackgroundTask {
                        id: live.task_id.clone(),
                        kind: TaskKind::Other,
                        name: String::new(),
                        detail: None,
                        by_subagent: false,
                        item_id: None,
                        started_ms: at_ms,
                        ended: None,
                    });
                    list.last_mut().expect("just pushed")
                }
            };
            // A task that ended and is back, as a resumed agent is, starts a new run.
            if task.ended.take().is_some() {
                task.started_ms = at_ms;
            }
            task.kind = kind_of(&live.task_type, started.and_then(|s| s.tool.as_deref()));
            task.name = live.description;
            task.by_subagent = live.parent_task_id.is_some();
            if task.kind == TaskKind::Agent {
                task.detail = live.subagent_type;
            }
            match started {
                Some(started) => started.fill(task),
                None => drop_repeated_detail(task),
            }
        }
        list.retain(|t| t.ended.is_none_or(|end| at_ms - end.at_ms < KEEP_ENDED_MS));
    }
}

impl Started {
    fn fill(&self, task: &mut BackgroundTask) {
        if let Some(task_type) = &self.task_type {
            task.kind = kind_of(task_type, self.tool.as_deref());
        }
        if self.detail.is_some() {
            task.detail.clone_from(&self.detail);
        }
        if self.item_id.is_some() {
            task.item_id.clone_from(&self.item_id);
        }
        task.by_subagent |= self.by_subagent;
        task.started_ms = task.started_ms.min(self.at_ms);
        drop_repeated_detail(task);
    }
}

/// A command given no description is named by its command line already.
fn drop_repeated_detail(task: &mut BackgroundTask) {
    if task.detail.as_deref() == Some(task.name.as_str()) {
        task.detail = None;
    }
}

/// Claude Code runs a Monitor as a shell task; only the tool call behind it tells them apart.
fn kind_of(task_type: &str, tool: Option<&str>) -> TaskKind {
    if tool == Some("Monitor") {
        return TaskKind::Monitor;
    }
    match task_type {
        "local_agent" | "remote_agent" => TaskKind::Agent,
        "local_bash" => TaskKind::Command,
        "local_workflow" => TaskKind::Workflow,
        t if t.starts_with("monitor") => TaskKind::Monitor,
        _ => TaskKind::Other,
    }
}

/// `task_updated` says `killed` where `task_notification` says `stopped`; a paused task has
/// left the live set too.
fn outcome_of(status: &str) -> Option<TaskOutcome> {
    match status {
        "completed" => Some(TaskOutcome::Done),
        "failed" => Some(TaskOutcome::Failed),
        "killed" | "stopped" | "paused" => Some(TaskOutcome::Stopped),
        _ => None,
    }
}

fn one_line(text: &str) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    match line.char_indices().nth(MAX_DETAIL) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_string(),
    }
}
