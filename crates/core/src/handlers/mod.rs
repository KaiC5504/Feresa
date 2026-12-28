mod browser;
mod changes;
mod core;
mod devices;
mod drafts;
pub(crate) mod files;
mod folders;
mod fork;
mod github;
mod hello;
pub(crate) mod images;
mod local_issues;
mod moves;
mod phone;
mod programs;
mod projects;
pub(crate) mod sessions;
mod skills;
mod ssh;
mod terminals;
mod thread_live;
pub(crate) mod threads;
mod work_through;

use feresa_protocol::{
    ApprovalAnswer, Hello, PlanAnswer, Project, QuestionAnswer, QueueEdit, QueueHold, QueueMove,
    QueueRemove, RewindCheckGet, RpcError, ThreadCards, ThreadClose, ThreadContext, ThreadItems,
    ThreadOpen, ThreadPrewarm, ThreadRemoteControl, ThreadRetry, ThreadRewind, ThreadRewindUndo,
    ThreadSend, ThreadSendNow, ThreadSetMode, ThreadSetModel, ThreadStop, ThreadStopTask,
};

use crate::router::{Router, bad_request};

pub(crate) fn register(router: &mut Router) {
    router.on::<Hello, _, _>(hello::hello);
    browser::register(router);
    changes::register(router);
    core::register(router);
    devices::register(router);
    drafts::register(router);
    files::register(router);
    folders::register(router);
    fork::register(router);
    github::register(router);
    images::register(router);
    local_issues::register(router);
    moves::register(router);
    phone::register(router);
    programs::register(router);
    projects::register(router);
    sessions::register(router);
    skills::register(router);
    ssh::register(router);
    terminals::register(router);
    router.on::<ThreadOpen, _, _>(thread_live::open);
    router.on::<ThreadClose, _, _>(thread_live::close);
    router.on::<ThreadItems, _, _>(thread_live::items);
    router.on::<ThreadCards, _, _>(thread_live::cards);
    router.on::<ThreadSend, _, _>(thread_live::send);
    router.on::<ThreadStop, _, _>(thread_live::stop);
    router.on::<ThreadSendNow, _, _>(thread_live::send_now);
    router.on::<QueueHold, _, _>(thread_live::queue_hold);
    router.on::<QueueRemove, _, _>(thread_live::queue_remove);
    router.on::<QueueMove, _, _>(thread_live::queue_move);
    router.on::<QueueEdit, _, _>(thread_live::queue_edit);
    router.on::<ThreadStopTask, _, _>(thread_live::stop_task);
    router.on::<ThreadPrewarm, _, _>(thread_live::prewarm);
    router.on::<ThreadRetry, _, _>(thread_live::retry);
    router.on::<RewindCheckGet, _, _>(thread_live::rewind_check);
    router.on::<ThreadRewind, _, _>(thread_live::rewind);
    router.on::<ThreadRewindUndo, _, _>(thread_live::rewind_undo);
    router.on::<ThreadSetModel, _, _>(thread_live::set_model);
    router.on::<ThreadSetMode, _, _>(thread_live::set_mode);
    router.on::<ThreadRemoteControl, _, _>(thread_live::remote_control);
    router.on::<ThreadContext, _, _>(thread_live::context);
    router.on::<ApprovalAnswer, _, _>(thread_live::answer_approval);
    router.on::<QuestionAnswer, _, _>(thread_live::answer_question);
    router.on::<PlanAnswer, _, _>(thread_live::answer_plan);
    threads::register(router);
    work_through::register(router);
}

/// A reorder names each id once.
fn each_once<T: Eq + std::hash::Hash>(ids: &[T]) -> Result<(), RpcError> {
    let mut seen = std::collections::HashSet::new();
    if ids.iter().all(|id| seen.insert(id)) {
        Ok(())
    } else {
        Err(bad_request("An id is given twice."))
    }
}

fn ensure_git(project: &Project) -> Result<(), RpcError> {
    if project.is_git {
        Ok(())
    } else {
        Err(bad_request("This project folder is not a git repository."))
    }
}

fn title(raw: &str) -> Result<String, RpcError> {
    let title = raw.trim();
    if title.is_empty() {
        return Err(bad_request("A title cannot be empty."));
    }
    Ok(title.to_owned())
}
