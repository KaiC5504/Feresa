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
mod load;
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
    AppUse, ApprovalAnswer, AttachTerminal, BrowserAddDownload, BrowserAnswer, BrowserBookmarks,
    BrowserDownloads, BrowserForget, BrowserHistory, BrowserServe, BrowserSetBookmark,
    BrowserSuggest, BrowserUse, BrowserVisit, ChangesDiff, ChangesDiscard, ChangesList, CoreAtWork,
    CoreHandover, CoreShutdown, CoreTakenBack, DeviceCheckProject, DeviceFoldersGet, DeviceList,
    DeviceLocalFiles, DevicePairAddress, DevicePairConfirm, DevicePairPick, DevicePairStart,
    DevicePairStop, DeviceRename, DeviceRun, DeviceSendFiles, DeviceSendProject,
    DeviceSetRunsFolder, DeviceStopFiles, DeviceTaskStop, DeviceTasksWatch, DeviceUnpair,
    DraftCreate, DraftDiscard, DraftGet, DraftList, DraftPost, DraftPostFound, DraftUpdate,
    FileAsk, FileReadGet, FileSearch, FileWrite, FilesExist, FilesFolder, FilesNamed, FolderAsk,
    FolderChecksGet, FolderDelete, FolderSizes, ForkCheckGet, GithubChangeIssue, GithubChangeItem,
    GithubCommentAdd, GithubCountsGet, GithubCreateIssue, GithubCreatePr, GithubImage,
    GithubIssueGet, GithubList, GithubMetaGet, GithubPrPreview, GithubPullChecksGet,
    GithubPullFiles, GithubPullGet, GithubSetState, GithubStatusGet, GithubSummaryGet,
    GithubWriteIssue, GithubWriteIssueStop, Hello, ImageGet, LoadWatch, LocalIssueChange,
    LocalIssueComment, LocalIssueFollow, LocalIssueGet, LocalIssuePost, LocalIssueSetState,
    LocalIssueSummary, LocalIssueUpdate, LocalIssuesCounts, LocalIssuesList, LocalIssuesMeta,
    LocalIssuesRead, MacClosedTell, MoveList, PhoneLogRead, PhonePairStart, PhonePairStop,
    PhoneRemove, PhoneSendFiles, PhoneSetPushKey, PhoneStatusGet, PhoneStopFiles, PhoneTestPush,
    PlanAnswer, ProgramStop, ProgramsList, ProgramsWatch, ProjectAdd, ProjectCommands, ProjectList,
    ProjectOwnWork, ProjectRemove, ProjectRemoveCheck, ProjectReorder, ProjectSetStartSettings,
    ProjectStartSettings, ProjectUntracked, ProjectUpdate, QuestionAnswer, QueueEdit, QueueHold,
    QueueMove, QueueRemove, RewindCheckGet, RpcError, ScreenUse, SessionCreate, SessionDelete,
    SessionDeleteCheck, SessionFinish, SessionFromOwn, SessionList, SessionMadeSizes, SessionMove,
    SessionMoveCancel, SessionMoveCheck, SessionReorder, SessionTake, SessionUpdate, SimulatorUse,
    SkillApprove, SkillFileGet, SkillGet, SkillPropose, SkillReject, SkillReviewAgain, SshFileGet,
    SshFolderGet, SshHosts, SshSave, SshSend, SshTransferStop, SshTransfers, TerminalClose,
    TerminalCreate, TerminalDetach, TerminalInput, TerminalList, TerminalResize, ThreadCards,
    ThreadClose, ThreadContext, ThreadCreate, ThreadFork, ThreadGet, ThreadItems, ThreadList,
    ThreadMarkRead, ThreadOpen, ThreadPrewarm, ThreadRead, ThreadRemoteControl, ThreadRename,
    ThreadRetry, ThreadRewind, ThreadRewindUndo, ThreadSend, ThreadSendNow, ThreadSetMode,
    ThreadSetModel, ThreadStop, ThreadStopTask, WebImage, WorkThroughClear, WorkThroughIssues,
    WorkThroughList, WorkThroughStart, WorkThroughStop,
};

use crate::router::{Router, bad_request};

pub(crate) fn register(router: &mut Router) {
    router.on::<Hello, _, _>(hello::hello);
    router.on::<CoreShutdown, _, _>(core::shutdown);
    router.on::<CoreHandover, _, _>(core::handover);
    router.on::<CoreTakenBack, _, _>(core::taken_back);
    router.on::<CoreAtWork, _, _>(core::at_work);
    router.on::<LoadWatch, _, _>(load::watch);
    router.on::<ProgramsList, _, _>(programs::list);
    router.on::<ProgramsWatch, _, _>(programs::watch);
    router.on::<ProgramStop, _, _>(programs::stop);
    router.on::<ProjectList, _, _>(projects::list);
    router.on::<ProjectAdd, _, _>(projects::add);
    router.on::<ProjectRemove, _, _>(projects::remove);
    router.on::<ProjectRemoveCheck, _, _>(projects::remove_check);
    router.on::<ProjectCommands, _, _>(projects::commands);
    router.on::<ProjectStartSettings, _, _>(projects::start_settings);
    router.on::<ProjectSetStartSettings, _, _>(projects::set_start_settings);
    router.on::<ProjectUntracked, _, _>(projects::untracked);
    router.on::<ProjectUpdate, _, _>(projects::update);
    router.on::<ProjectReorder, _, _>(projects::reorder);
    router.on::<ProjectOwnWork, _, _>(projects::own_work);
    router.on::<SessionList, _, _>(sessions::list);
    router.on::<SessionCreate, _, _>(sessions::create);
    router.on::<SessionFromOwn, _, _>(sessions::create_from_own);
    router.on::<SessionUpdate, _, _>(sessions::update);
    router.on::<SessionReorder, _, _>(sessions::reorder);
    router.on::<SessionDelete, _, _>(sessions::delete);
    router.on::<SessionDeleteCheck, _, _>(sessions::delete_check);
    router.on::<SessionMadeSizes, _, _>(sessions::made_sizes);
    router.on::<ThreadList, _, _>(threads::list);
    router.on::<ThreadGet, _, _>(threads::get);
    router.on::<ThreadCreate, _, _>(threads::create);
    router.on::<ThreadRename, _, _>(threads::rename);
    router.on::<ThreadMarkRead, _, _>(threads::mark_read);
    router.on::<ThreadRead, _, _>(threads::read);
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
    router.on::<ForkCheckGet, _, _>(fork::check);
    router.on::<ThreadFork, _, _>(fork::fork);
    router.on::<ThreadSetModel, _, _>(thread_live::set_model);
    router.on::<ThreadSetMode, _, _>(thread_live::set_mode);
    router.on::<ThreadRemoteControl, _, _>(thread_live::remote_control);
    router.on::<ThreadContext, _, _>(thread_live::context);
    router.on::<ApprovalAnswer, _, _>(thread_live::answer_approval);
    router.on::<QuestionAnswer, _, _>(thread_live::answer_question);
    router.on::<PlanAnswer, _, _>(thread_live::answer_plan);
    router.on::<FileSearch, _, _>(files::search);
    router.on::<FilesExist, _, _>(files::exist);
    router.on::<FilesFolder, _, _>(files::folder);
    router.on::<FilesNamed, _, _>(files::named);
    router.on::<FileReadGet, _, _>(files::read);
    router.on::<FileWrite, _, _>(files::write);
    router.on::<FileAsk, _, _>(files::ask);
    router.on::<ImageGet, _, _>(images::get);
    router.on::<TerminalList, _, _>(terminals::list);
    router.on::<TerminalCreate, _, _>(terminals::create);
    router.on::<AttachTerminal, _, _>(terminals::attach);
    router.on::<TerminalDetach, _, _>(terminals::detach);
    router.on::<TerminalInput, _, _>(terminals::input);
    router.on::<TerminalResize, _, _>(terminals::resize);
    router.on::<TerminalClose, _, _>(terminals::close);
    router.on::<SshHosts, _, _>(ssh::hosts);
    router.on::<SshFolderGet, _, _>(ssh::folder);
    router.on::<SshFileGet, _, _>(ssh::file);
    router.on::<SshSave, _, _>(ssh::save);
    router.on::<SshSend, _, _>(ssh::send);
    router.on::<SshTransfers, _, _>(ssh::transfers);
    router.on::<SshTransferStop, _, _>(ssh::transfer_stop);
    router.on::<ChangesList, _, _>(changes::list);
    router.on::<ChangesDiff, _, _>(changes::diff);
    router.on::<ChangesDiscard, _, _>(changes::discard);
    router.on::<GithubStatusGet, _, _>(github::status);
    router.on::<GithubCountsGet, _, _>(github::counts);
    router.on::<GithubMetaGet, _, _>(github::meta);
    router.on::<GithubList, _, _>(github::list);
    router.on::<GithubIssueGet, _, _>(github::issue);
    router.on::<GithubPullGet, _, _>(github::pull);
    router.on::<GithubPullChecksGet, _, _>(github::pull_checks);
    router.on::<GithubPullFiles, _, _>(github::pull_files);
    router.on::<GithubSummaryGet, _, _>(github::summary);
    router.on::<GithubCreateIssue, _, _>(github::create_issue);
    router.on::<GithubWriteIssue, _, _>(github::write_issue);
    router.on::<GithubWriteIssueStop, _, _>(github::write_issue_stop);
    router.on::<GithubCommentAdd, _, _>(github::comment);
    router.on::<GithubSetState, _, _>(github::set_state);
    router.on::<GithubChangeItem, _, _>(github::change);
    router.on::<GithubPrPreview, _, _>(github::pr_preview);
    router.on::<GithubCreatePr, _, _>(github::create_pr);
    router.on::<GithubImage, _, _>(github::image);
    router.on::<WebImage, _, _>(github::web_image);
    router.on::<SessionFinish, _, _>(sessions::finish);
    router.on::<WorkThroughIssues, _, _>(work_through::issues);
    router.on::<WorkThroughList, _, _>(work_through::list);
    router.on::<WorkThroughStart, _, _>(work_through::start);
    router.on::<WorkThroughStop, _, _>(work_through::stop);
    router.on::<WorkThroughClear, _, _>(work_through::clear);
    router.on::<FolderAsk, _, _>(folders::ask);
    router.on::<FolderChecksGet, _, _>(folders::check);
    router.on::<FolderSizes, _, _>(folders::sizes);
    router.on::<FolderDelete, _, _>(folders::delete);
    router.on::<LocalIssuesCounts, _, _>(local_issues::counts);
    router.on::<LocalIssuesMeta, _, _>(local_issues::meta);
    router.on::<LocalIssuesList, _, _>(local_issues::list);
    router.on::<LocalIssueGet, _, _>(local_issues::issue);
    router.on::<LocalIssueSummary, _, _>(local_issues::summary);
    router.on::<LocalIssueFollow, _, _>(local_issues::follow);
    router.on::<LocalIssueComment, _, _>(local_issues::comment);
    router.on::<LocalIssueSetState, _, _>(local_issues::set_state);
    router.on::<LocalIssueChange, _, _>(local_issues::change);
    router.on::<LocalIssuePost, _, _>(local_issues::post);
    router.on::<LocalIssuesRead, _, _>(local_issues::read);
    router.on::<LocalIssueUpdate, _, _>(local_issues::update);
    router.on::<GithubChangeIssue, _, _>(github::change_issue);
    router.on::<DraftList, _, _>(drafts::list);
    router.on::<DraftGet, _, _>(drafts::get);
    router.on::<DraftCreate, _, _>(drafts::create);
    router.on::<DraftUpdate, _, _>(drafts::update);
    router.on::<DraftDiscard, _, _>(drafts::discard);
    router.on::<DraftPost, _, _>(drafts::post);
    router.on::<DraftPostFound, _, _>(drafts::post_found);
    router.on::<SkillPropose, _, _>(skills::propose);
    router.on::<SkillGet, _, _>(skills::get);
    router.on::<SkillFileGet, _, _>(skills::file);
    router.on::<SkillReviewAgain, _, _>(skills::review_again);
    router.on::<SkillApprove, _, _>(skills::approve);
    router.on::<SkillReject, _, _>(skills::reject);
    router.on::<DeviceList, _, _>(devices::list);
    router.on::<DevicePairStart, _, _>(devices::pair_start);
    router.on::<DevicePairStop, _, _>(devices::pair_stop);
    router.on::<DevicePairPick, _, _>(devices::pair_pick);
    router.on::<DevicePairAddress, _, _>(devices::pair_address);
    router.on::<DevicePairConfirm, _, _>(devices::pair_confirm);
    router.on::<DeviceRename, _, _>(devices::rename);
    router.on::<DeviceSetRunsFolder, _, _>(devices::set_runs_folder);
    router.on::<DeviceUnpair, _, _>(devices::unpair);
    router.on::<DeviceLocalFiles, _, _>(devices::local_files);
    router.on::<DeviceSendFiles, _, _>(devices::send_files);
    router.on::<DeviceSendProject, _, _>(devices::send_project);
    router.on::<DeviceStopFiles, _, _>(devices::stop_files);
    router.on::<DeviceFoldersGet, _, _>(devices::folders);
    router.on::<DeviceCheckProject, _, _>(devices::check_project);
    router.on::<DeviceRun, _, _>(devices::run);
    router.on::<DeviceTasksWatch, _, _>(devices::watch_tasks);
    router.on::<DeviceTaskStop, _, _>(devices::stop_task);
    router.on::<SessionMoveCheck, _, _>(moves::check);
    router.on::<SessionMove, _, _>(moves::start);
    router.on::<SessionMoveCancel, _, _>(moves::cancel);
    router.on::<SessionTake, _, _>(moves::take);
    router.on::<MoveList, _, _>(moves::list);
    router.on::<BrowserVisit, _, _>(browser::visit);
    router.on::<BrowserHistory, _, _>(browser::history);
    router.on::<BrowserSuggest, _, _>(browser::suggest);
    router.on::<BrowserForget, _, _>(browser::forget);
    router.on::<BrowserBookmarks, _, _>(browser::bookmarks);
    router.on::<BrowserSetBookmark, _, _>(browser::set_bookmark);
    router.on::<BrowserDownloads, _, _>(browser::downloads);
    router.on::<BrowserAddDownload, _, _>(browser::add_download);
    router.on::<BrowserServe, _, _>(browser::serve);
    router.on::<BrowserUse, _, _>(browser::run);
    router.on::<BrowserAnswer, _, _>(browser::answer);
    router.on::<SimulatorUse, _, _>(browser::run_simulator);
    router.on::<ScreenUse, _, _>(browser::run_screen);
    router.on::<AppUse, _, _>(browser::run_app);
    router.on::<MacClosedTell, _, _>(browser::mac_closed);
    router.on::<PhoneStatusGet, _, _>(phone::status);
    router.on::<PhonePairStart, _, _>(phone::pair_start);
    router.on::<PhonePairStop, _, _>(phone::pair_stop);
    router.on::<PhoneRemove, _, _>(phone::remove);
    router.on::<PhoneSendFiles, _, _>(phone::send_files);
    router.on::<PhoneStopFiles, _, _>(phone::stop_files);
    router.on::<PhoneSetPushKey, _, _>(phone::set_push_key);
    router.on::<PhoneTestPush, _, _>(phone::test_push);
    router.on::<PhoneLogRead, _, _>(phone::log);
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

fn title(raw: &str) -> Result<String, RpcError> {
    let title = raw.trim();
    if title.is_empty() {
        return Err(bad_request("A title cannot be empty."));
    }
    Ok(title.to_owned())
}
