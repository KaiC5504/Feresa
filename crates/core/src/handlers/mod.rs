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
mod landing;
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
mod trips;
mod work_through;

use feresa_protocol::{Hello, Project, RpcError};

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
    landing::register(router);
    local_issues::register(router);
    moves::register(router);
    phone::register(router);
    programs::register(router);
    projects::register(router);
    sessions::register(router);
    skills::register(router);
    ssh::register(router);
    terminals::register(router);
    thread_live::register(router);
    threads::register(router);
    trips::register(router);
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
