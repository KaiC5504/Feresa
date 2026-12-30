//! What a chat's sheet on the phone says of it.

use feresa_phone_protocol as phone;
use feresa_phone_protocol::About;
use feresa_protocol::{
    AgentKind, BackgroundTask, Choice, Item, ItemBody, TaskKind, Thread, ThreadMeta, ThreadStatus,
    TodoEntry, TodoStatus,
};

use super::rows::{self, Place};

/// The plan's own limits; the others Claude Code reports are parts of these.
const LIMITS: [&str; 2] = ["5-hour limit", "Weekly limit"];

pub(super) fn about(
    thread: &Thread,
    place: &Place,
    meta: &ThreadMeta,
    plan: &[TodoEntry],
    chats: &[Thread],
) -> About {
    let here = place.runs.is_here();
    let at_rest = matches!(thread.status, ThreadStatus::Idle | ThreadStatus::Failed);
    let is_claude = thread.agent == AgentKind::Claude;
    About {
        can_stop: here && !at_rest,
        starting: here
            && matches!(
                thread.status,
                ThreadStatus::Starting | ThreadStatus::Resuming
            ),
        can_retry: here && thread.status == ThreadStatus::Failed,
        plan: plan.iter().map(step).collect(),
        tasks: meta.background_tasks.iter().filter_map(task).collect(),
        model: meta.model.clone(),
        effort: meta.effort.clone(),
        mode: meta.mode.clone(),
        models: models(meta),
        modes: choices(&meta.modes),
        context: meta.context.as_ref().map(|context| phone::ContextUse {
            used: context.used_tokens,
            limit: meta.compact_at.unwrap_or(context.max_tokens),
        }),
        limits: meta
            .rate_limits
            .iter()
            .filter(|limit| LIMITS.contains(&limit.label.as_str()))
            .map(|limit| phone::Limit {
                label: limit.label.clone(),
                used_percent: limit.used_percent,
                resets_ms: limit.resets_ms,
            })
            .collect(),
        chats: chats
            .iter()
            .map(|chat| phone::ChatLink {
                thread_id: chat.id.0.clone(),
                title: chat.title.clone(),
                mark: rows::mark(chat, &place.runs),
            })
            .collect(),
        can_rewind: here && is_claude && at_rest,
        can_fork: here && is_claude,
        can_fork_session: here && is_claude && place.is_git,
        rewound: meta.rewound.map(|rewound| phone::Rewound {
            messages: rewound.messages,
            files: rewound.files,
        }),
        compacting: meta.compacting.as_ref().map(|now| phone::Compacting {
            started_ms: now.started_ms,
            from_tokens: now.from_tokens,
            last: now.last.map(rows::tokens_of),
        }),
    }
}

/// The main agent's latest list of steps among these items.
pub(super) fn plan_in(items: &[Item]) -> Option<&[TodoEntry]> {
    items.iter().rev().find_map(|item| match &item.body {
        ItemBody::Todo { entries } if item.parent_id.is_none() => Some(entries.as_slice()),
        _ => None,
    })
}

fn step(entry: &TodoEntry) -> phone::PlanStep {
    phone::PlanStep {
        text: entry.text.clone(),
        state: match entry.status {
            TodoStatus::Pending => phone::PlanState::Pending,
            TodoStatus::InProgress => phone::PlanState::Working,
            TodoStatus::Done => phone::PlanState::Done,
        },
    }
}

/// Agents whoever started them, the rest only from the main agent, as in the window's panel.
fn task(task: &BackgroundTask) -> Option<phone::RunningTask> {
    if task.ended.is_some() || (task.by_subagent && task.kind != TaskKind::Agent) {
        return None;
    }
    Some(phone::RunningTask {
        id: task.id.clone(),
        kind: match task.kind {
            TaskKind::Agent => phone::TaskKind::Agent,
            TaskKind::Command => phone::TaskKind::Command,
            TaskKind::Monitor => phone::TaskKind::Monitor,
            TaskKind::Workflow => phone::TaskKind::Workflow,
            TaskKind::Other => return None,
        },
        name: task.name.clone(),
        started_ms: task.started_ms,
    })
}

pub(super) fn models(meta: &ThreadMeta) -> Vec<phone::ModelChoice> {
    let models = meta.models.iter();
    models.map(|model| model_of(model, meta)).collect()
}

fn model_of(model: &Choice, meta: &ThreadMeta) -> phone::ModelChoice {
    let known = meta.model_efforts.iter().find(|of| of.model == model.id);
    let efforts = match known {
        Some(of) => &of.efforts[..],
        None if meta.model.as_ref() == Some(&model.id) => &meta.efforts,
        None => &[],
    };
    phone::ModelChoice {
        id: model.id.clone(),
        label: model.label.clone(),
        efforts: choices(efforts),
    }
}

pub(super) fn choices(all: &[Choice]) -> Vec<phone::Choice> {
    all.iter()
        .map(|choice| phone::Choice {
            id: choice.id.clone(),
            label: choice.label.clone(),
        })
        .collect()
}
