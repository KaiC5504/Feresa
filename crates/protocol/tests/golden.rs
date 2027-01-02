use std::{collections::BTreeSet, path::Path};

use feresa_protocol::*;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

/// Parses `tests/golden/<name>` as `T`, serialises it back and requires the same JSON.
fn golden<T: Serialize + DeserializeOwned>(name: &str) -> T {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
    let expected: Value = serde_json::from_str(&text).unwrap();
    let parsed: T = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(serde_json::to_value(&parsed).unwrap(), expected, "{name}");
    parsed
}

fn round_trip<T: Serialize + DeserializeOwned>(value: &Value) -> T {
    let parsed: T = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(&serde_json::to_value(&parsed).unwrap(), value);
    parsed
}

/// Reads `tests/golden/<name>`, `{ method, params, result }`, and requires `method` to be `M`'s
/// name and the params and result to round trip as `M`'s types.
fn method<M: Method>(name: &str) -> (M::Params, M::Result) {
    let case: Value = golden(name);
    assert_eq!(case["method"], M::NAME, "{name}");
    (round_trip(&case["params"]), round_trip(&case["result"]))
}

/// Reads the event frame in `tests/golden/<name>` and requires it to be `E` with data that round
/// trips as `E::Data`.
fn event<E: EventKind>(name: &str) -> E::Data {
    let ServerFrame::Event { event, data } = golden(name) else {
        panic!("{name}: not an event frame");
    };
    assert_eq!(event, E::NAME, "{name}");
    round_trip(&data)
}

#[test]
fn request_thread_send() {
    let ClientFrame::Request {
        id, method, params, ..
    } = golden("request_thread_send.json");
    assert_eq!(id, 7);
    assert_eq!(method, ThreadSend::NAME);
    let params: ThreadSendParams = round_trip(&params);
    assert_eq!(params.thread_id, ThreadId("t1".into()));
    assert_eq!(params.text, "hi");
}

#[test]
fn result_frame() {
    let ServerFrame::Result { id: 7, result } = golden("result.json") else {
        panic!("not a result frame");
    };
    let result: ThreadSendResult = round_trip(&result);
    assert_eq!(result.item_id, ItemId("i9".into()));
}

#[test]
fn error_frame() {
    let frame: ServerFrame = golden("error.json");
    assert_eq!(
        frame,
        ServerFrame::Error {
            id: 7,
            error: RpcError {
                code: ErrorCode::NotFound,
                message: "no such thread".into(),
            },
        }
    );
}

#[test]
fn event_frame() {
    let ServerFrame::Event { event, data } = golden("event.json") else {
        panic!("not an event frame");
    };
    assert_eq!(event, "thread.event");
    let data: ThreadEventData = round_trip(&data);
    assert_eq!(data.seq, 41);
    assert_eq!(
        data.event,
        ThreadEvent::TextDelta {
            item_id: ItemId("i3".into()),
            field: DeltaField::Text,
            text: "Hel".into(),
        }
    );
}

#[test]
fn item_user_message() {
    let item: Item = golden("item_user_message.json");
    assert!(matches!(item.body, ItemBody::UserMessage { .. }));
}

#[test]
fn item_user_message_attachments() {
    let item: Item = golden("item_user_message_attachments.json");
    let ItemBody::UserMessage { attachments, .. } = item.body else {
        panic!("not a user message");
    };
    assert_eq!(
        attachments,
        [
            FileAttachment {
                path: r"C:\Users\me\Downloads\slip (2).pdf".into(),
                folder: false,
            },
            FileAttachment {
                path: "docs".into(),
                folder: true,
            },
        ]
    );
}

#[test]
fn item_assistant_text() {
    let item: Item = golden("item_assistant_text.json");
    assert!(matches!(item.body, ItemBody::AssistantText { .. }));
}

#[test]
fn item_thinking() {
    let item: Item = golden("item_thinking.json");
    assert!(matches!(item.body, ItemBody::Thinking { .. }));
}

#[test]
fn item_tool_step_diff() {
    let item: Item = golden("item_tool_step_diff.json");
    let ItemBody::ToolStep(step) = item.body else {
        panic!("not a tool step");
    };
    assert!(matches!(step.result, Some(ToolResult::Diff { .. })));
    assert_eq!(item.parent_id, None);
    assert_eq!(step.detail, None);
}

#[test]
fn item_tool_step_command() {
    let item: Item = golden("item_tool_step_command.json");
    let ItemBody::ToolStep(step) = item.body else {
        panic!("not a tool step");
    };
    assert!(matches!(
        step.result,
        Some(ToolResult::Command {
            exit_code: Some(101),
            ..
        })
    ));
}

#[test]
fn item_approval() {
    let item: Item = golden("item_approval.json");
    assert!(matches!(item.body, ItemBody::Approval(_)));
    let held: Item = golden("item_approval_held.json");
    let ItemBody::Approval(Approval { held, .. }) = held.body else {
        panic!("not an approval");
    };
    assert!(matches!(held.unwrap().check, HeldCheck::Said { .. }));
}

#[test]
fn item_question() {
    let item: Item = golden("item_question.json");
    assert!(matches!(item.body, ItemBody::Question(_)));
}

#[test]
fn item_plan_proposal() {
    let item: Item = golden("item_plan_proposal.json");
    assert!(matches!(item.body, ItemBody::PlanProposal { .. }));
}

#[test]
fn item_todo() {
    let item: Item = golden("item_todo.json");
    assert!(matches!(item.body, ItemBody::Todo { .. }));
}

#[test]
fn item_subagent() {
    let item: Item = golden("item_subagent.json");
    assert!(matches!(item.body, ItemBody::Subagent { .. }));
}

/// Stored sub-agent items from before background agents have neither field; `item_subagent`
/// loads one.
#[test]
fn item_subagent_in_the_background() {
    let item: Item = golden("item_subagent_background.json");
    let ItemBody::Subagent {
        background,
        latest_step,
        ..
    } = item.body
    else {
        panic!("not a subagent item");
    };
    assert!(background);
    assert_eq!(latest_step.as_deref(), Some("Finding *"));
}

#[test]
fn item_notice() {
    let item: Item = golden("item_notice.json");
    assert!(matches!(
        item.body,
        ItemBody::Notice {
            compacted: None,
            ..
        }
    ));
}

#[test]
fn item_notice_of_a_compaction() {
    let item: Item = golden("item_notice_compacted.json");
    let ItemBody::Notice { compacted, .. } = item.body else {
        panic!("not a notice");
    };
    assert_eq!(
        compacted,
        Some(Compacted {
            before: 522_564,
            after: 35_670,
            duration_ms: Some(14_200),
        })
    );
}

#[test]
fn item_other() {
    let item: Item = golden("item_other.json");
    let ItemBody::Other { raw, .. } = item.body else {
        panic!("not an other item");
    };
    assert_eq!(
        raw,
        serde_json::json!({ "anything": [1, 2, { "x": null }] })
    );
}

#[test]
fn error_code_agent_busy() {
    let code: ErrorCode = round_trip(&json!("agent_busy"));
    assert_eq!(code, ErrorCode::AgentBusy);
}

#[test]
fn thread_meta_remote_control() {
    let meta: ThreadMeta = golden("meta_remote_control.json");
    let remote = meta.remote_control.expect("remote control is on");
    assert_eq!(remote.name.as_deref(), Some("Feresa: Fix the login"));
}

/// Stored meta from protocol 1 has no `remote_control`; it must still load.
#[test]
fn thread_meta_without_remote_control_loads() {
    let meta: ThreadMeta = round_trip(&json!({
        "model": "opus",
        "models": [],
        "efforts": [],
        "modes": [],
        "slash_commands": [],
        "rate_limits": [],
        "mcp_servers": [],
        "account": "subscription"
    }));
    assert_eq!(meta.remote_control, None);
    assert_eq!(meta.compacting, None);
}

#[test]
fn thread_meta_while_compacting() {
    let meta: ThreadMeta = golden("meta_compacting.json");
    let compacting = meta.compacting.expect("compacting");
    assert_eq!(compacting.started_ms, 1_766_200_000_000);
    assert_eq!(compacting.from_tokens, Some(522_564));
    assert_eq!(
        compacting.last,
        Some(Compacted {
            before: 51_000,
            after: 16_000,
            duration_ms: Some(21_000),
        })
    );
}

#[test]
fn core_shutdown() {
    let (Empty {}, Empty {}) = method::<CoreShutdown>("method_core_shutdown.json");
}

#[test]
fn core_handover() {
    let (params, Empty {}) = method::<CoreHandover>("method_core_handover.json");
    assert_eq!(params.next, Some(4242));
    let older: CoreHandoverParams = serde_json::from_str("{}").unwrap();
    assert_eq!(older.next, None);
}

#[test]
fn core_taken_back() {
    let (Empty {}, taken) = method::<CoreTakenBack>("method_core_taken_back.json");
    assert_eq!(taken, TakenBack { all: true });
}

#[test]
fn core_at_work() {
    let (Empty {}, work) = method::<CoreAtWork>("method_core_at_work.json");
    assert_eq!((work.agents, work.commands, work.files), (2, 1, 1));
}

#[test]
fn a_device_with_an_update_on_its_way() {
    for (state, wanted) in [
        (json!({ "type": "off" }), DeviceUpdateState::Off),
        (
            json!({ "type": "sending", "sent": 1, "total": 2 }),
            DeviceUpdateState::Sending { sent: 1, total: 2 },
        ),
    ] {
        let device: Device = round_trip(&json!({
            "id": "5f0c", "name": "Laptop", "kind": "laptop", "online": true, "built_ms": 1000,
            "update": { "built_ms": 2000, "state": state },
        }));
        assert_eq!(device.update.unwrap().state, wanted);
    }
}

#[test]
fn a_device_with_files_on_their_way() {
    for (state, wanted) in [
        (
            json!({ "type": "sending", "sent": 1, "total": 2 }),
            FilesSentState::Sending { sent: 1, total: 2 },
        ),
        (json!({ "type": "packing" }), FilesSentState::Packing),
        (json!({ "type": "placing" }), FilesSentState::Placing),
        (
            json!({ "type": "done", "ended_ms": 1000, "placed": 1, "notes": ["b.txt stayed."] }),
            FilesSentState::Done {
                ended_ms: 1000,
                placed: 1,
                notes: vec!["b.txt stayed.".into()],
            },
        ),
    ] {
        let device: Device = round_trip(&json!({
            "id": "5f0c", "name": "Laptop", "kind": "laptop", "online": true,
            "files": { "count": 2, "to": "feresa", "whole_project": true, "state": state },
        }));
        assert_eq!(device.files.unwrap().state, wanted);
    }
}

#[test]
fn session_create_in_a_worktree() {
    let (params, session) = method::<SessionCreate>("method_session_create.json");
    assert!(params.worktree);
    assert_eq!(session.worktree.map(|w| w.made_by_feresa), Some(true));
}

#[test]
fn reordering_sessions_and_projects() {
    let (params, Empty {}) = method::<SessionReorder>("method_session_reorder.json");
    assert_eq!(
        params.session_ids,
        [SessionId("s2".into()), SessionId("s1".into())]
    );
    let (params, Empty {}) = method::<ProjectReorder>("method_project_reorder.json");
    assert_eq!(
        params.project_ids,
        [ProjectId("p2".into()), ProjectId("p1".into())]
    );
}

#[test]
fn collapsing_a_project() {
    let (params, project) = method::<ProjectUpdate>("method_project_update.json");
    assert_eq!(params.collapsed, Some(true));
    assert!(project.collapsed);
    assert_eq!(project.position, 1);
}

/// A session or project from a core that kept no order sits at position 0.
#[test]
fn a_record_without_a_position_sits_at_0() {
    let session: Session = serde_json::from_value(json!({
        "id": "s1", "project_id": "p1", "title": "Old", "workdir": "C:/app",
        "pinned": false, "archived": false, "status": "idle",
        "created_ms": 1, "updated_ms": 1
    }))
    .unwrap();
    assert_eq!(session.position, 0);
    let project: Project = serde_json::from_value(json!({
        "id": "p1", "name": "app", "path": "C:/app", "is_git": false, "created_ms": 1
    }))
    .unwrap();
    assert_eq!(project.position, 0);
    assert!(!project.collapsed);
}

#[test]
fn session_delete_with_its_branch() {
    let (params, deleted) = method::<SessionDelete>("method_session_delete.json");
    assert!(params.delete_branch && params.force);
    assert_eq!(deleted.branch_stays, None);
    let stays: SessionDeleted = round_trip(&json!({ "branch_stays": "It is in use." }));
    assert_eq!(stays.branch_stays.as_deref(), Some("It is in use."));
    let agreed: SessionDeleteParams = round_trip(&json!({
        "session_id": "s1",
        "agreed": "c1"
    }));
    assert_eq!(agreed.agreed.as_deref(), Some("c1"));
}

/// A session from a core that does not report branches has none.
#[test]
fn session_without_branch_loads() {
    let session: Session = round_trip(&json!({
        "id": "s1",
        "project_id": "p1",
        "title": "Fix the login",
        "workdir": r"D:\Repos\Apps\Feresa",
        "pinned": false,
        "archived": false,
        "status": "idle",
        "unread": false,
        "position": 0,
        "created_ms": 1766200000000i64,
        "updated_ms": 1766200000000i64
    }));
    assert_eq!(session.branch, None);
}

/// A session from a core that does not derive an unread mark is read.
#[test]
fn session_without_unread_loads() {
    let session: Session = serde_json::from_value(json!({
        "id": "s1",
        "project_id": "p1",
        "title": "Fix the login",
        "workdir": r"D:\Repos\Apps\Feresa",
        "pinned": false,
        "archived": false,
        "status": "idle",
        "created_ms": 1766200000000i64,
        "updated_ms": 1766200000000i64
    }))
    .unwrap();
    assert!(!session.unread);
}

/// Protocol 1 clients send neither flag.
#[test]
fn session_flags_default_to_off() {
    let create: SessionCreateParams = round_trip(&json!({ "project_id": "p1" }));
    assert!(!create.worktree);
    let delete: SessionDeleteParams = round_trip(&json!({ "session_id": "s1" }));
    assert!(!delete.delete_branch && !delete.force && delete.agreed.is_none());
}

#[test]
fn session_delete_check() {
    let (params, check) = method::<SessionDeleteCheck>("method_session_delete_check.json");
    assert_eq!(params.session_id, SessionId("s1".into()));
    let worktree = check.worktree.expect("the session has a worktree");
    assert_eq!((worktree.uncommitted, worktree.unpushed), (2, 1));
    assert!(!worktree.merged);

    let without: DeleteCheck = round_trip(&json!({}));
    assert_eq!(without.worktree, None);
    let unreadable: DeleteCheck =
        round_trip(&json!({ "id": "c1", "unreadable": "Git could not read it." }));
    assert!(unreadable.id.is_some() && unreadable.unreadable.is_some());
}

#[test]
fn thread_mark_read() {
    let (params, Empty {}) = method::<ThreadMarkRead>("method_thread_mark_read.json");
    assert_eq!(params.thread_id, ThreadId("t1".into()));
}

#[test]
fn thread_read() {
    let (params, Empty {}) = method::<ThreadRead>("method_thread_read.json");
    assert_eq!(params.read.after, [ItemId("i9".into())]);
}

#[test]
fn thread_remote_control() {
    let (params, Empty {}) = method::<ThreadRemoteControl>("method_thread_remote_control.json");
    assert!(params.enabled);
}

#[test]
fn terminal_list() {
    let (params, terminals) = method::<TerminalList>("method_terminal_list.json");
    assert_eq!(params.session_id, SessionId("s1".into()));
    let states: Vec<_> = terminals.iter().map(|t| (t.status, t.exit_code)).collect();
    assert_eq!(
        states,
        [
            (TerminalStatus::Running, None),
            (TerminalStatus::Exited, Some(1))
        ]
    );
}

#[test]
fn terminal_create() {
    let (params, terminal) = method::<TerminalCreate>("method_terminal_create.json");
    assert_eq!(terminal.session_id, params.session_id);
    assert_eq!(terminal.id, TerminalId("m1".into()));
}

#[test]
fn terminal_create_on_a_host() {
    let (params, terminal) = method::<TerminalCreate>("method_terminal_create_on_host.json");
    assert_eq!(params.host.as_deref(), Some("vps"));
    assert_eq!(terminal.host, params.host);
}

#[test]
fn terminal_create_to_run_a_file() {
    let (params, terminal) = method::<TerminalCreate>("method_terminal_create_to_run.json");
    assert_eq!(params.run.as_deref(), Some("tools/build.cmd"));
    assert_eq!(terminal.title, "build.cmd");
}

#[test]
fn ssh() {
    let (_, hosts) = method::<SshHosts>("method_ssh_hosts.json");
    assert_eq!(hosts, ["vps", "backup-box"]);
    let (_, folder) = method::<SshFolderGet>("method_ssh_folder.json");
    assert_eq!(folder.entries[1].size, Some(6120));
    let (_, file) = method::<SshFileGet>("method_ssh_file.json");
    assert!(matches!(file, SshFile::Text { size: 3, .. }));
    method::<SshSave>("method_ssh_save.json");
    let (_, sent) = method::<SshSend>("method_ssh_send.json");
    assert_eq!(sent.there, ["notes.md"]);
    let (_, transfers) = method::<SshTransfers>("method_ssh_transfers.json");
    assert_eq!(transfers[0].way, SshWay::Send);
    method::<SshTransferStop>("method_ssh_transfer_stop.json");
    let transfer = event::<OnSshTransfer>("event_ssh_transfer.json");
    assert_eq!(transfer.state, SshTransferState::Failed);
}

#[test]
fn terminal_attach() {
    let (params, attach) = method::<AttachTerminal>("method_terminal_attach.json");
    assert_eq!(attach.terminal.id, params.terminal_id);
    assert_eq!(attach.scrollback, "PS D:\\Repos\\Apps\\Feresa> ");
}

#[test]
fn terminal_detach() {
    let (params, Empty {}) = method::<TerminalDetach>("method_terminal_detach.json");
    assert_eq!(params.terminal_id, TerminalId("m1".into()));
}

#[test]
fn terminal_close() {
    let (params, Empty {}) = method::<TerminalClose>("method_terminal_close.json");
    assert_eq!(params.terminal_id, TerminalId("m1".into()));
}

#[test]
fn terminal_input() {
    let (params, Empty {}) = method::<TerminalInput>("method_terminal_input.json");
    assert_eq!(params.data, "git status\r");
}

#[test]
fn terminal_resize() {
    let (params, Empty {}) = method::<TerminalResize>("method_terminal_resize.json");
    assert_eq!((params.cols, params.rows), (120, 30));
}

#[test]
fn changes_list() {
    let (params, changes) = method::<ChangesList>("method_changes_list.json");
    assert_eq!(params.session_id, SessionId("s1".into()));
    assert!(changes.is_git);
    let renamed = &changes.files[1];
    assert_eq!(renamed.change, FileChange::Renamed);
    assert_eq!(renamed.old_path.as_deref(), Some("src/github/prs.rs"));
    assert!(changes.files[2].binary);
}

#[test]
fn changes_diff() {
    let (params, diff) = method::<ChangesDiff>("method_changes_diff.json");
    assert_eq!(diff.path, params.path);
    assert_eq!(diff.hunks[0].lines.len(), 4);
}

#[test]
fn changes_discard() {
    let (params, Empty {}) = method::<ChangesDiscard>("method_changes_discard.json");
    assert_eq!(params.path, "src/github/issues.rs");
}

#[test]
fn terminal_output_event() {
    let output = event::<OnTerminalOutput>("event_terminal_output.json");
    assert_eq!(output.terminal_id, TerminalId("m1".into()));
    assert_eq!(output.data, "On branch main\r\n");
}

#[test]
fn terminal_changed_event() {
    let terminal = event::<OnTerminalChanged>("event_terminal_changed.json");
    assert_eq!(
        (terminal.status, terminal.exit_code),
        (TerminalStatus::Exited, Some(0))
    );
}

#[test]
fn terminal_removed_event() {
    let removed = event::<OnTerminalRemoved>("event_terminal_removed.json");
    assert_eq!(removed.terminal_id, TerminalId("m1".into()));
}

#[test]
fn thread_alert_event() {
    let alert = event::<OnThreadAlert>("event_thread_alert.json");
    assert_eq!(alert.kind, AlertKind::Approval);
    assert_eq!(alert.item_id, Some(ItemId("i4".into())));
    assert_eq!(alert.session_id, SessionId("s1".into()));

    let finished: ThreadAlert = round_trip(&json!({
        "thread_id": "t1",
        "session_id": "s1",
        "kind": "finished",
        "text": "Done"
    }));
    assert_eq!(finished.item_id, None);
}

#[test]
fn method_names_are_unique_and_match_the_table() {
    let unique: BTreeSet<&str> = METHOD_NAMES.iter().copied().collect();
    assert_eq!(
        unique.len(),
        METHOD_NAMES.len(),
        "a method name is used twice"
    );
    let table = BTreeSet::from([
        "hello",
        "project.list",
        "project.add",
        "project.remove",
        "project.remove_check",
        "folder.ask",
        "folder.check",
        "folder.sizes",
        "folder.delete",
        "project.reorder",
        "project.commands",
        "project.start_settings",
        "project.set_start_settings",
        "project.untracked",
        "project.own_work",
        "project.chats",
        "project.propose",
        "project.proposal",
        "project.dismiss",
        "project.create",
        "project.update",
        "session.list",
        "session.create",
        "session.create_from_own",
        "session.update",
        "session.reorder",
        "session.delete",
        "thread.list",
        "thread.get",
        "thread.create",
        "thread.open",
        "thread.close",
        "thread.items",
        "thread.cards",
        "thread.send",
        "thread.stop",
        "thread.send_now",
        "thread.queue_hold",
        "thread.queue_remove",
        "thread.queue_move",
        "thread.queue_edit",
        "thread.stop_task",
        "thread.rewind_check",
        "thread.rewind",
        "thread.rewind_undo",
        "thread.fork_check",
        "thread.fork",
        "thread.prewarm",
        "thread.retry",
        "thread.rename",
        "thread.set_model",
        "thread.set_mode",
        "thread.answer_approval",
        "thread.check_held",
        "thread.answer_question",
        "thread.answer_plan",
        "files.search",
        "files.exist",
        "files.folder",
        "files.named",
        "files.read",
        "files.write",
        "files.ask",
        "image.get",
        "core.shutdown",
        "core.handover",
        "core.taken_back",
        "core.at_work",
        "thread.mark_read",
        "thread.read",
        "thread.remote_control",
        "thread.context",
        "session.delete_check",
        "session.made_sizes",
        "session.finish",
        "terminal.list",
        "terminal.create",
        "terminal.attach",
        "terminal.detach",
        "terminal.close",
        "terminal.input",
        "terminal.resize",
        "ssh.hosts",
        "ssh.folder",
        "ssh.file",
        "ssh.save",
        "ssh.send",
        "ssh.transfers",
        "ssh.transfer_stop",
        "changes.list",
        "changes.diff",
        "changes.discard",
        "load.watch",
        "programs.list",
        "programs.watch",
        "programs.stop",
        "trips.list",
        "trips.install",
        "trips.clear",
        "trips.fix",
        "trips.fixed",
        "trips.by_itself",
        "trips.set_by_itself",
        "github.status",
        "github.counts",
        "github.meta",
        "github.outside_allow",
        "github.outside_ask",
        "github.read",
        "github.list",
        "github.issue",
        "github.pull",
        "github.pull_checks",
        "github.pull_files",
        "github.summary",
        "github.create_issue",
        "github.write_issue",
        "github.write_issue_stop",
        "github.comment",
        "github.set_state",
        "github.change",
        "github.pr_preview",
        "github.create_pr",
        "github.image",
        "web.image",
        "local_issues.counts",
        "local_issues.meta",
        "local_issues.list",
        "local_issues.issue",
        "local_issues.summary",
        "local_issues.follow",
        "local_issues.comment",
        "local_issues.set_state",
        "local_issues.change",
        "local_issues.post",
        "local_issues.read",
        "local_issues.update",
        "github.change_issue",
        "draft.list",
        "draft.get",
        "draft.create",
        "draft.update",
        "draft.discard",
        "draft.post",
        "draft.post_found",
        "skill.propose",
        "skill.get",
        "skill.file",
        "skill.review",
        "skill.approve",
        "skill.reject",
        "skill.lock",
        "skill.set_lock",
        "device.list",
        "device.pair_start",
        "device.pair_stop",
        "device.pair_pick",
        "device.pair_address",
        "device.pair_confirm",
        "device.rename",
        "device.set_runs_folder",
        "device.unpair",
        "device.local_files",
        "device.default_branch",
        "device.send_files",
        "device.send_project",
        "device.stop_files",
        "device.folders",
        "device.check_up",
        "device.check_ups",
        "device.check_project",
        "device.run",
        "device.watch_tasks",
        "device.stop_task",
        "session.move_check",
        "session.move",
        "session.move_cancel",
        "session.take",
        "move.list",
        "browser.visit",
        "browser.history",
        "browser.suggest",
        "browser.forget",
        "browser.bookmarks",
        "browser.set_bookmark",
        "browser.downloads",
        "browser.add_download",
        "browser.serve",
        "browser.use",
        "browser.answer",
        "browser.looked",
        "browser.picture",
        "simulator.use",
        "screen.use",
        "app.use",
        "landing.ask",
        "landing.list",
        "landing.cancel",
        "landing.stop",
        "landing.output",
        "after_merge.propose",
        "after_merge.get",
        "after_merge.decide",
        "mac.closed",
        "phone.log",
        "phone.status",
        "phone.pair_start",
        "phone.pair_stop",
        "phone.remove",
        "phone.send_files",
        "phone.stop_files",
        "phone.set_push_key",
        "phone.test_push",
        "work_through.issues",
        "work_through.list",
        "work_through.start",
        "work_through.pick",
        "work_through.start_picked",
        "work_through.stop",
        "work_through.clear",
    ]);
    assert_eq!(unique, table);
}

#[test]
fn event_names_are_unique_and_match_the_table() {
    let unique: BTreeSet<&str> = EVENT_NAMES.iter().copied().collect();
    assert_eq!(
        unique.len(),
        EVENT_NAMES.len(),
        "an event name is used twice"
    );
    let table = BTreeSet::from([
        "thread.event",
        "thread.changed",
        "session.changed",
        "project.changed",
        "session.making",
        "session.removed",
        "project.removed",
        "terminal.output",
        "terminal.changed",
        "terminal.removed",
        "ssh.transfer",
        "thread.alert",
        "draft.changed",
        "github.issue_so_far",
        "local_issues.changed",
        "files.asked",
        "skill.changed",
        "project.proposal_changed",
        "trips.changed",
        "landing.changed",
        "after_merge.changed",
        "devices.changed",
        "device.run_output",
        "device.tasks_changed",
        "move.changed",
        "phone.changed",
        "load.changed",
        "programs.changed",
        "browser.asked",
        "browser.owner_asked",
        "browser.look",
        "browser.look_over",
        "browser.seen",
        "simulator.asked",
        "screen.asked",
        "mac.commands",
        "app.asked",
        "app.programs",
        "work_through.changed",
    ]);
    assert_eq!(unique, table);
}

#[test]
fn github_summary() {
    let summary: GithubSummary = golden("github_summary.json");
    assert_eq!(summary.kind, GithubKind::Pull);
    assert_eq!(summary.checks.map(|c| c.state), Some(CheckState::Pending));
    assert_eq!(summary.review, Some(ReviewDecision::Approved));
    assert!(summary.avatar_url.is_some());
}

#[test]
fn method_github_issue_cached() {
    let (params, issue) = method::<GithubIssueGet>("method_github_issue_cached.json");
    assert_eq!(params.cached, Some(true));
    assert!(issue.summary.avatar_url.is_some());
    let TimelineEntry::Event(event) = &issue.timeline[1] else {
        panic!("not an event");
    };
    assert_eq!(event.actor.as_deref(), Some("octocat"));
    assert!(event.avatar_url.is_some());
    assert_eq!(issue.closed_as, Some(GithubClosedAs::Duplicate));
    assert_eq!(issue.sub_issues[0].state, Some(GithubState::Completed));
}

#[test]
fn method_github_change() {
    let (params, _) = method::<GithubChangeItem>("method_github_change.json");
    assert!(matches!(params.change, GithubChange::EditComment { .. }));
}

#[test]
fn method_github_meta() {
    let (_, meta) = method::<GithubMetaGet>("method_github_meta.json");
    assert_eq!(meta.viewer, "KaiC5504");
    assert!(meta.viewer_avatar_url.is_some());
}

#[test]
fn timeline_entry_review() {
    let entry: TimelineEntry = golden("timeline_entry_review.json");
    let TimelineEntry::Review(review) = entry else {
        panic!("not a review");
    };
    assert_eq!(review.state, ReviewState::ChangesRequested);
    assert!(review.avatar_url.is_some());
    assert_eq!(review.comments[0].line, Some(42));
}

#[test]
fn issue_draft() {
    let draft: IssueDraft = golden("issue_draft.json");
    assert_eq!(draft.state, DraftState::Posted);
    assert_eq!(draft.posted.map(|link| link.number), Some(61));
}

#[test]
fn item_issue_draft() {
    let item: Item = golden("item_issue_draft.json");
    let ItemBody::IssueDraft { draft_id, .. } = item.body else {
        panic!("not an issue draft");
    };
    assert_eq!(draft_id.as_deref(), Some("d-k3x9qa"));
}

#[test]
fn item_issue_batch() {
    let item: Item = golden("item_issue_batch.json");
    let ItemBody::IssueBatch {
        issues,
        kept,
        status,
        ..
    } = item.body
    else {
        panic!("not an issue batch");
    };
    assert_eq!((issues, status), (vec![14, 15, 16], StepStatus::Done));
    assert_eq!(kept, None);

    let kept_here: Item = golden("item_issue_batch_kept.json");
    let ItemBody::IssueBatch { kept, .. } = kept_here.body else {
        panic!("not an issue batch");
    };
    let one = KeptIssue {
        number: 1,
        title: "Crash on save".into(),
    };
    assert_eq!(kept, Some(vec![one]));
}

#[test]
fn item_safe_to_remove() {
    let item: Item = golden("item_safe_to_remove.json");
    let ItemBody::SafeToRemove { facts, status, .. } = item.body else {
        panic!("not a session that is safe to remove");
    };
    assert_eq!((facts.len(), status), (2, StepStatus::Done));

    let told: Item = golden("item_safe_to_remove_told.json");
    let ItemBody::SafeToRemove {
        completed,
        how_to_test,
        ..
    } = told.body
    else {
        panic!("not a session that is safe to remove");
    };
    assert_eq!((completed[0].issue, how_to_test.len()), (Some(118), 2));
}

#[test]
fn work_through_changed_event() {
    let changed = event::<OnWorkThroughChanged>("event_work_through_changed.json");
    let now = changed.now.unwrap();
    assert_eq!((now.state, now.at_once), (WorkState::On, 2));
    let states: Vec<_> = now.issues.iter().map(|issue| issue.state).collect();
    use WorkIssueState::{Done, NeedsYou, Waiting};
    assert_eq!(states, [Done, NeedsYou, Waiting]);
    let group = now.issues[2].group.as_ref();
    assert_eq!(group.map(|group| group.number), Some(1));
    assert_eq!(now.pick.unwrap().how_many, Some(3));
    let cleared: WorkThroughChanged = round_trip(&json!({ "project_id": "p1" }));
    assert_eq!(cleared.now, None);
}

#[test]
fn a_finish_answer_gives_its_facts_back_only_when_safe() {
    let report = |safe| FinishReport {
        safe,
        later: false,
        left: vec!["A file is not committed.".into()],
        facts: vec!["All work is committed".into(), "Two".into()],
        still_here: vec![r"D:\r\a".into()],
    };
    assert_eq!(
        finish_facts_in(&report(true).text()),
        Some(report(true).facts)
    );
    assert_eq!(
        finish_still_here_in(&report(true).text()),
        report(true).still_here
    );
    assert_eq!(finish_facts_in(&report(false).text()), None);
    let unsafe_text = report(false).text();
    assert!(unsafe_text.contains("- A file is not committed."));
    assert_eq!(finish_still_here_in(&unsafe_text), report(false).still_here);
    assert!(unsafe_text.find("Sort these out") < unsafe_text.find("Still here"));
}

#[test]
fn session_with_links() {
    let session: Session = golden("session_with_links.json");
    assert_eq!(session.issue.map(|link| link.number), Some(57));
    assert_eq!(session.pull.map(|link| link.kind), Some(GithubKind::Pull));
}

#[test]
fn github_image_full_size() {
    let (params, image) = method::<GithubImage>("method_github_image.json");
    assert!(params.full);
    assert_eq!(image.media_type, "image/png");

    // Protocol 3 windows ask without it, for the copy sized for the page.
    let page: GithubImageParams = round_trip(&json!({ "url": params.url }));
    assert!(!page.full);
}

#[test]
fn web_image() {
    let (_, image) = method::<WebImage>("method_web_image.json");
    assert_eq!(image.media_type, "image/svg+xml");
}

#[test]
fn error_code_github_unavailable() {
    let code: ErrorCode = round_trip(&json!("github_unavailable"));
    assert_eq!(code, ErrorCode::GithubUnavailable);
}

#[test]
fn session_move() {
    let (params, moving) = method::<SessionMove>("method_session_move.json");
    assert_eq!(params.running, Some(MoveRunning::Stop));
    assert_eq!(
        params.continue_with.as_deref(),
        Some("Run the tests again.")
    );
    assert_eq!(moving.device_id, params.device_id);
    assert_eq!(moving.phase, MovePhase::Waiting);

    let bare: SessionMoveParams = round_trip(&json!({ "session_id": "s1", "device_id": "5f0c" }));
    assert_eq!(
        (bare.thread_id, bare.running, bare.project_folder),
        (None, None, None)
    );
}

#[test]
fn session_move_check() {
    let (_, check) = method::<SessionMoveCheck>("method_session_move_check.json");
    assert_eq!(check.problem, None);
    let kinds: Vec<_> = check.running.iter().map(|thing| thing.kind).collect();
    assert_eq!(
        kinds,
        [
            RunningKind::Chat,
            RunningKind::Question,
            RunningKind::BackgroundAgent,
            RunningKind::BackgroundCommand,
            RunningKind::Terminal,
            RunningKind::OtherSession,
        ]
    );
    let missing = check.missing_project.expect("the project is not there");
    assert_eq!(missing.bytes, 125_829_120);
    assert_eq!(check.shares_folder, ["Menu tick"]);
}

#[test]
fn devices_changed_event() {
    let devices = event::<OnDevicesChanged>("event_devices_changed.json");
    let online: Vec<_> = devices.devices.iter().map(|d| d.online).collect();
    assert_eq!(online, [true, false]);
    let kinds: Vec<_> = devices.devices.iter().map(|d| d.kind).collect();
    assert_eq!(kinds, [DeviceKind::Laptop, DeviceKind::Desktop]);
    let pairing = devices.pairing.expect("pairing is open");
    assert_eq!(pairing.failed, None);
    let confirm = pairing.confirm.expect("a device is picked");
    assert_eq!(confirm.digits, "048213");
    assert_eq!(confirm.device, pairing.found[0]);
}

#[test]
fn move_changed_event() {
    let moving = event::<OnMoveChanged>("event_move_changed.json");
    assert_eq!(
        moving.phase,
        MovePhase::Sending {
            sent: 88_080_384,
            total: 125_829_120,
        }
    );
    assert_eq!(moving.thread_id, None);

    let failed: MovePhase = round_trip(&json!({ "type": "failed", "why": "Laptop went away." }));
    assert!(matches!(failed, MovePhase::Failed { .. }));
    let handing: MovePhase = round_trip(&json!({ "type": "handing_over" }));
    assert_eq!(handing, MovePhase::HandingOver);
}

#[test]
fn a_move_on_the_device_it_comes_to() {
    let moving = event::<OnMoveChanged>("event_move_arriving.json");
    let arriving = moving.arriving.expect("the session comes here");
    assert_eq!(arriving.project_id, Some(ProjectId("p1".into())));

    let sent_along: Arrival = round_trip(&json!({ "title": "Fix the login", "project": "Feresa" }));
    assert_eq!(sent_along.project_id, None);
}

#[test]
fn a_device_without_a_kind_reads_as_a_desktop() {
    let device: Device =
        serde_json::from_value(json!({ "id": "5f0c", "name": "Laptop", "online": true })).unwrap();
    assert_eq!(device.kind, DeviceKind::Desktop);
}

#[test]
fn session_moved_to_another_device() {
    let session: Session = golden("session_moved.json");
    assert_eq!(
        session.place,
        SessionPlace::Moved {
            device_id: DeviceId("5f0c".into()),
            device: "Laptop".into(),
        }
    );
}

#[test]
fn a_session_without_place_reads_as_here() {
    let session: Session = golden("session_with_links.json");
    assert_eq!(session.place, SessionPlace::Here);
}

#[test]
fn method_browser_visit() {
    let (params, Empty {}) = method::<BrowserVisit>("method_browser_visit.json");
    assert_eq!((params.title.as_str(), params.retitles), ("Example", false));

    let late: BrowserVisitParams =
        round_trip(&json!({ "url": params.url, "title": "Late", "retitles": true }));
    assert!(late.retitles);
}

#[test]
fn method_browser_history() {
    let (params, visits) = method::<BrowserHistory>("method_browser_history.json");
    assert_eq!(params.query.as_deref(), Some("exam"));
    assert_eq!(visits[0].visited_ms, 1_790_000_000_000);

    let newest: BrowserHistoryParams = round_trip(&json!({ "limit": 50 }));
    assert_eq!((newest.query, newest.before_ms), (None, None));
}

#[test]
fn method_browser_suggest() {
    let (params, pages) = method::<BrowserSuggest>("method_browser_suggest.json");
    assert_eq!(params.limit, 8);
    assert!(pages[0].bookmarked && !pages[1].bookmarked);
}

#[test]
fn method_browser_forget() {
    let (params, Empty {}) = method::<BrowserForget>("method_browser_forget.json");
    assert_eq!(params.url.as_deref(), Some("https://example.com/"));

    let everything: BrowserForgetParams = round_trip(&json!({}));
    assert_eq!(everything.url, None);
}

#[test]
fn method_browser_bookmarks() {
    let (Empty {}, bookmarks) = method::<BrowserBookmarks>("method_browser_bookmarks.json");
    assert_eq!(bookmarks[0].title, "My app");
}

#[test]
fn method_browser_set_bookmark() {
    let (params, bookmarks) = method::<BrowserSetBookmark>("method_browser_set_bookmark.json");
    assert!(params.on);
    assert_eq!(bookmarks[0].url, params.url);
}

#[test]
fn method_browser_downloads() {
    let (Empty {}, downloads) = method::<BrowserDownloads>("method_browser_downloads.json");
    assert_eq!(
        downloads.iter().map(|d| d.state).collect::<Vec<_>>(),
        [
            DownloadState::Done,
            DownloadState::Cancelled,
            DownloadState::Failed
        ]
    );
}

#[test]
fn method_browser_add_download() {
    let (download, Empty {}) = method::<BrowserAddDownload>("method_browser_add_download.json");
    assert_eq!(download.state, DownloadState::Done);
}

#[test]
fn claudes_use_of_the_browser() {
    let (Empty {}, Empty {}) = method::<BrowserServe>("method_browser_serve.json");
    let (asked, answer) = method::<BrowserUse>("method_browser_use.json");
    assert!(matches!(
        asked.task,
        PageTask::Act {
            action: PageDeed::Click,
            ..
        }
    ));
    assert!(answer.image.is_some() && !answer.failed);
    let (told, Empty {}) = method::<BrowserAnswer>("method_browser_answer.json");
    assert!(told.answer.failed);
    let asked = event::<OnBrowserAsked>("event_browser_asked.json");
    assert!(matches!(asked.task, PageTask::Open { page: None, .. }));
}

#[test]
fn a_phones_look_at_the_browser() {
    let look = event::<OnPageLook>("event_browser_look.json");
    assert_eq!((look.width, look.scale), (393, 3.0));
    let over = event::<OnPageLookOver>("event_browser_look_over.json");
    let seen = event::<OnPageSeen>("event_browser_seen.json");
    assert_eq!((over.id, seen.id), (look.id, look.id));
    let (looked, Empty {}) = method::<BrowserLooked>("method_browser_looked.json");
    assert_eq!(looked.pages[0].field, Some(PageFieldKind::Email));
    assert!(looked.pages[1].claude.is_some() && looked.pages[1].field.is_none());
    let (picture, Empty {}) = method::<BrowserPicture>("method_browser_picture.json");
    assert_eq!(looked.shown, Some(picture.page));
    let asked = event::<OnOwnerAsked>("event_browser_owner_asked.json");
    assert_eq!(asked.deed, OwnerDeed::Tap { x: 12.5, y: 40.0 });
    let opens: OwnerAsked = round_trip(&json!({
        "id": 8, "session_id": "s1", "deed": { "deed": "open", "url": "example.com" }
    }));
    assert_eq!(opens.page, None);
    let picks: OwnerDeed = round_trip(&json!({
        "deed": "answer", "ask": "list-1", "reply": { "reply": "pick", "at": 3 }
    }));
    let reply = OwnerReply::Pick { at: 3 };
    assert!(matches!(picks, OwnerDeed::Answer { reply: is, .. } if is == reply));
    let list: LookedAsk = round_trip(&json!({
        "id": "list-1",
        "what": { "kind": "list", "title": "Country", "options": [
            { "text": "Malaysia", "group": "Asia", "chosen": true, "disabled": false }
        ], "several": true }
    }));
    assert!(matches!(list.what, LookedAskKind::List { options, .. } if options[0].chosen));
    let moment: LookedAsk = round_trip(&json!({
        "id": "moment-1",
        "what": { "kind": "moment", "title": "Arrives", "of": "date_time", "value": "2027-01-02T09:30",
            "min": "2027-01-01T00:00", "step": 900.0, "required": true }
    }));
    assert!(matches!(
        moment.what,
        LookedAskKind::Moment {
            of: MomentKind::DateTime,
            max: None,
            ..
        }
    ));
}

#[test]
fn claudes_use_of_the_simulator() {
    let (asked, answer) = method::<SimulatorUse>("method_simulator_use.json");
    assert!(matches!(
        asked.task,
        SimulatorTask::Act {
            action: SimulatorDeed::Swipe,
            ..
        }
    ));
    assert!(answer.image.is_some());
    let asked = event::<OnSimulatorAsked>("event_simulator_asked.json");
    assert!(matches!(asked.task, SimulatorTask::Look {}));
    let (closed, _) = method::<MacClosedTell>("method_mac_closed.json");
    assert_eq!(closed.what, MacProgram::Emulator);
    let mac = event::<OnMacCommands>("event_mac_commands.json");
    assert_eq!(mac.commands[0].port, 49584);
}

#[test]
fn claudes_use_of_another_devices_screen() {
    let (asked, answer) = method::<ScreenUse>("method_screen_use.json");
    assert!(matches!(
        asked.task,
        ScreenTask::Act {
            action: ScreenDeed::DoubleClick,
            ..
        }
    ));
    assert!(answer.image.is_some());
    let asked = event::<OnScreenAsked>("event_screen_asked.json");
    assert!(matches!(asked.task, ScreenTask::Open { device: Some(_) }));
}

#[test]
fn claudes_use_of_a_windows_app() {
    let (asked, answer) = method::<AppUse>("method_app_use.json");
    assert!(matches!(
        asked.task,
        AppTask::Open {
            app: AppKind::Godot,
            editor: false,
            ..
        }
    ));
    assert!(answer.image.is_some());
    let asked = event::<OnAppAsked>("event_app_asked.json");
    assert!(matches!(
        asked.task,
        AppTask::Act {
            action: AppDeed::Press,
            ms: Some(500),
            ..
        }
    ));
    let running = event::<OnAppPrograms>("event_app_programs.json");
    assert_eq!(running.programs[0].pid, 4242);
}

#[test]
fn load_changed_event() {
    let load = event::<OnLoad>("event_load_changed.json");
    assert_eq!((load.cpu, load.cpu_high, load.ram_high), (97, true, false));
    assert!(load.drives[0].low);
}

#[test]
fn device_tasks_changed_event() {
    let tasks = event::<OnDeviceTasks>("event_device_tasks_changed.json");
    let busy = &tasks.devices[0];
    assert_eq!(busy.load.as_ref().map(|load| load.cpu), Some(64));
    assert_eq!(
        busy.tasks[0].progress.map(|it| it.unit),
        Some(ProgressUnit::Tests)
    );
    let why = "Exit code 101".to_owned();
    assert_eq!(busy.tasks[1].state, DeviceTaskState::Failed { why });
    assert_eq!(tasks.helping, ["PC"]);
}

#[test]
fn item_skill_card() {
    let item: Item = golden("item_skill_card.json");
    let ItemBody::SkillCard { skill_id, .. } = item.body else {
        panic!("not a skill's card");
    };
    assert_eq!(skill_id.as_deref(), Some("s-k3x9qa"));
}

#[test]
fn skill_proposal() {
    let proposal: SkillProposal = golden("skill_proposal.json");
    assert_eq!(proposal.installed, Some(SkillPlace::AllProjects));
    assert_eq!(proposal.files[1].change, Some(FileChange::Modified));
    let SkillReview::Done { verdict, .. } = proposal.review else {
        panic!("not reviewed");
    };
    assert_eq!(verdict, SkillVerdict::LookCloser);
}

#[test]
fn item_project_card() {
    let item: Item = golden("item_project_card.json");
    let ItemBody::ProjectCard { proposal_id, .. } = item.body else {
        panic!("not a new project's card");
    };
    assert_eq!(proposal_id.as_deref(), Some("p-k3x9qa"));
}

#[test]
fn item_after_merge_card() {
    let item: Item = golden("item_after_merge_card.json");
    let ItemBody::AfterMergeCard { suggestion_id, .. } = item.body else {
        panic!("not the card of a command after a merge");
    };
    assert_eq!(suggestion_id.as_deref(), Some("a-k3x9qa"));
}

#[test]
fn project_proposal() {
    let proposal: ProjectProposal = golden("project_proposal.json");
    assert_eq!(proposal.state, ProjectProposalState::Open);
    assert_eq!(proposal.files, ["PLAN.md", "sketches/"]);
    assert_eq!(proposal.project_id, None);
}

#[test]
fn a_sessions_files() {
    let (_, listing) = method::<FilesFolder>("method_files_folder.json");
    assert!(listing.entries[0].folder && listing.entries[1].ignored);
    let (_, named) = method::<FilesNamed>("method_files_named.json");
    assert_eq!(named, [Some("src/a.rs".into()), None]);
    let (params, read) = method::<FileReadGet>("method_files_read.json");
    assert_eq!(params.known.as_deref(), Some("ab12"));
    assert!(matches!(read.content, FileContent::Text { .. }));
    for content in [
        json!({"type": "same"}),
        json!({"type": "image", "media_type": "image/png", "data_base64": "iVBO"}),
        json!({"type": "other"}),
        json!({"type": "too_big", "bytes": 20_000_000}),
    ] {
        round_trip::<FileContent>(&content);
    }
    let (params, _) = method::<FileWrite>("method_files_write.json");
    assert_eq!(params.version.as_deref(), Some("ab12"));
    let (_, asked) = method::<FileAsk>("method_files_ask.json");
    assert_eq!(asked, event::<OnFileAsked>("event_files_asked.json"));
}
