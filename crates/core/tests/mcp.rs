//! Feresa's MCP server as Claude Code runs it: `feresa-core mcp` over stdio, against a real core
//! it finds through `core.json`. And the chats that start it.

#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

#[path = "common/tools.rs"]
mod tools;

use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feresa_agents::driver::Output;
use feresa_agents::{AgentDriver, Input, McpLaunch, Running, ThreadStart};
use feresa_core::github::{FakeGh, GhError, GhOutput};
use feresa_core::instance::INSTANCE_FILE;
use feresa_core::router::Router;
use feresa_core::store::projects::{self, NewProject};
use feresa_core::store::sessions::{self, Place};
use feresa_core::store::threads;
use feresa_core::{Core, CoreConfig, RunningCore, Stop, base_router, drafts, start};
use feresa_protocol::*;
use futures_util::future::BoxFuture;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{accept_hdr_async, connect_async};

use crate::tools::Server;
use feresa_testing::pause;

const LABELS: [&str; 2] = ["bug", "priority: medium"];
const TIMEOUT: Duration = Duration::from_secs(60);
const INSTRUCTIONS: &str = include_str!("told/main.md");
const MOVE_LINE: &str =
    "- Moving this session to another device: move_session, only when the owner asks.\n";

async fn start_in(dir: &Path, config: impl FnOnce(&mut CoreConfig)) -> RunningCore {
    let mut core_config = CoreConfig::new(dir.to_path_buf(), true);
    config(&mut core_config);
    start(core_config, base_router()).await.unwrap()
}

/// A Claude chat in a session of a project whose folder is `folder`.
async fn seed(core: &Core, folder: &Path) -> (ProjectId, ThreadId) {
    let path = folder.to_string_lossy().into_owned();
    core.store
        .call(move |db| {
            let project = projects::insert(
                db,
                NewProject {
                    name: "app".into(),
                    path_key: path.to_lowercase(),
                    path,
                    is_git: false,
                    github: Some(GithubRepo {
                        owner: "owner".into(),
                        repo: "app".into(),
                    }),
                },
            )?
            .unwrap();
            let session =
                sessions::create(db, &project.id, None, Place::Folder { branch: None })?.unwrap();
            let thread = threads::create(db, &session.id, AgentKind::Claude)?
                .unwrap()
                .thread;
            Ok((project.id, thread.id))
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn progress_takes_three_to_seven_steps() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut server = Server::start(dir.path(), &ThreadId("t-1".into()));
    server.initialize().await;
    for (steps, current, fine) in [
        (2, 1, false),
        (3, 3, true),
        (7, 1, true),
        (8, 1, false),
        (3, 4, false),
    ] {
        let steps: Vec<String> = (1..=steps).map(|n| format!("Step {n}")).collect();
        let call =
            json!({"name": "set_progress", "arguments": {"steps": steps, "current": current}});
        let reply = server.request("tools/call", call).await;
        assert_eq!(reply["result"]["isError"] != true, fine, "{reply}");
    }
    let steps = ["One", "Two", "Three"];
    let long = "x".repeat(121);
    for arguments in [
        json!({"steps": steps}),
        json!({"steps": steps, "current": 1, "done": "true"}),
        json!({"steps": ["One", "Two", long], "current": 1}),
    ] {
        let call = json!({"name": "set_progress", "arguments": arguments});
        let reply = server.request("tools/call", call).await;
        assert_eq!(reply["result"]["isError"], true, "{reply}");
    }
}

#[tokio::test]
async fn initialize_lists_the_tools_with_instructions() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut server = Server::start(dir.path(), &ThreadId("t-1".into()));
    let reply = server.initialize().await;
    let result = &reply["result"];
    assert_eq!(result["protocolVersion"], "2025-06-18");
    assert_eq!(result["serverInfo"]["name"], "feresa");
    assert_eq!(result["instructions"], INSTRUCTIONS);
    assert!(INSTRUCTIONS.contains(MOVE_LINE));
    assert!(result["capabilities"]["tools"].is_object(), "{reply}");

    let reply = server.request("tools/list", json!({})).await;
    let tools = reply["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "draft_issue",
            "update_draft_issue",
            "post_issue",
            "read_local_issues",
            "read_issue",
            "update_local_issue",
            "change_issue",
            "propose_issue_batch",
            "finish_session",
            "merge_when_passed",
            "propose_after_merge",
            "ask_to_delete",
            "open_file",
            "set_progress",
            "list_programs",
            "stop_program",
            "move_session",
            "browser_open",
            "browser_read",
            "browser_act",
            "browser_screenshot",
            "browser_script",
            "browser_log",
            "simulator_open",
            "simulator_look",
            "simulator_act",
            "screen_open",
            "screen_look",
            "screen_act",
            "app_open",
            "app_look",
            "app_act",
            "guide"
        ]
    );
    let required = |tool: &Value| -> Vec<String> {
        serde_json::from_value(tool["inputSchema"]["required"].clone()).unwrap()
    };
    assert_eq!(
        required(&tools[0]),
        ["title", "body", "labels", "owner_brought_it_up"]
    );
    assert_eq!(required(&tools[1]), ["draft"]);
    assert_eq!(required(&tools[2]), ["draft"]);
    assert_eq!(required(&tools[4]), ["number"]);
    assert_eq!(required(&tools[5]), ["issue"]);
    assert_eq!(required(&tools[6]), ["issue"]);
    assert_eq!(required(&tools[7]), ["issues", "reason"]);
    assert_eq!(required(&tools[8]), ["summary", "completed", "how_to_test"]);
    let finish = tools[8]["inputSchema"]["properties"].as_object().unwrap();
    let given: Vec<&String> = finish.keys().collect();
    assert_eq!(
        given,
        [
            "completed",
            "how_to_test",
            "scratch_repositories",
            "summary"
        ],
        "Claude names no folder"
    );
    assert_eq!(required(&tools[9]), ["subject", "body"]);
    assert_eq!(required(&tools[10]), ["command", "why"]);
    assert_eq!(required(&tools[11]), ["folders"]);
    assert_eq!(required(&tools[12]), ["path", "message"]);
    for tool in tools {
        assert!(!tool["description"].as_str().unwrap().is_empty());
        assert_eq!(tool["inputSchema"]["type"], "object");
    }
    let line = INSTRUCTIONS.len();
    let whole: usize = tools[16..].iter().map(|tool| tool.to_string().len()).sum();
    let deferred: usize = names[15..].iter().map(|name| name.len() + 13).sum();
    println!(
        "tokens of the instructions, the browser's tools and the guide: {} whole, {} deferred",
        (whole + line).div_ceil(4),
        (deferred + line).div_ceil(4)
    );
    let draft = &tools[0]["inputSchema"]["properties"];
    assert_eq!(draft["labels"]["type"], "array");
    assert_eq!(draft["assignees"]["items"]["type"], "string");
    let update = &tools[1]["inputSchema"]["properties"];
    for field in ["draft", "title", "body", "labels", "assignees"] {
        assert!(
            update[field].is_object(),
            "update_draft_issue lacks {field}"
        );
    }

    let ping = server.request("ping", json!({})).await;
    assert_eq!(ping["result"], json!({}));
    let unknown = server.request("resources/list", json!({})).await;
    assert_eq!(unknown["error"]["code"], -32601);
    let garbled = server
        .exchange("this is not json".into(), true)
        .await
        .unwrap();
    assert_eq!(garbled["error"]["code"], -32700);
    assert_eq!(garbled["id"], Value::Null);
    // Still answering after the bad line.
    let again = server.request("tools/list", json!({})).await;
    assert_eq!(again["result"]["tools"].as_array().unwrap().len(), 33);
}

#[tokio::test]
async fn a_skill_can_be_proposed_only_where_the_lock_is() {
    let dir = feresa_testing::tempdir().unwrap();
    let lock = feresa_testing::tempdir().unwrap();
    for has_script in [false, true] {
        if has_script {
            std::fs::write(lock.path().join("pin.ps1"), "").unwrap();
        }
        let mut server = Server::start_with_lock(dir.path(), &ThreadId("t-1".into()), lock.path());
        let reply = server.initialize().await;
        let instructions = reply["result"]["instructions"].as_str().unwrap();
        assert_eq!(instructions.contains("propose_skill"), has_script);
        let reply = server.request("tools/list", json!({})).await;
        let tools = reply["result"]["tools"].as_array().unwrap();
        let tool = tools.iter().find(|tool| tool["name"] == "propose_skill");
        assert_eq!(tool.is_some(), has_script);
        if let Some(tool) = tool {
            assert_eq!(tool["inputSchema"]["required"], json!(["name", "source"]));
        }
    }
}

#[tokio::test]
async fn move_session_is_described_as_the_owners_choice() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut server = Server::start(dir.path(), &ThreadId("t-1".into()));
    server.initialize().await;
    let reply = server.request("tools/list", json!({})).await;
    let tools = reply["result"]["tools"].as_array().unwrap();
    let tool = tools
        .iter()
        .find(|it| it["name"] == "move_session")
        .unwrap();
    assert_eq!(
        tool["description"],
        "Move this session, with its chats and files, to another of the owner's paired devices, where it carries on. Only when the owner asks. Never choose the device: without one, this lists them for you to ask the owner. Pass continue_with as two short plain-text lists: State, then Next, numbered."
    );
    let schema = &tool["inputSchema"];
    assert!(schema.get("required").is_none(), "{schema}");
    let fields = schema["properties"].as_object().unwrap();
    let mut names: Vec<_> = fields.keys().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        ["continue_with", "device", "project_folder", "running"]
    );
    assert_eq!(fields["running"]["enum"], json!(["wait", "stop"]));

    let (whole, deferred) = (tool.to_string().len(), "mcp__feresa__move_session".len());
    println!(
        "tokens: {} with the whole tool, {} while Claude Code defers it",
        (whole + MOVE_LINE.len()).div_ceil(4),
        (deferred + MOVE_LINE.len()).div_ceil(4)
    );
}

#[tokio::test]
async fn move_session_with_no_paired_device_says_so() {
    let dir = feresa_testing::tempdir().unwrap();
    let folder = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path(), |_| {}).await;
    let (_, thread) = seed(&running.core, folder.path()).await;
    let mut server = Server::start(dir.path(), &thread);
    server.initialize().await;
    let (text, is_error) = server
        .call_tool("move_session", json!({"device": "Laptop"}))
        .await;
    assert!(is_error, "{text}");
    assert!(text.starts_with("No other device is paired"), "{text}");
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn ask_to_delete_shows_the_owner_a_folder_and_deletes_nothing() {
    let dir = feresa_testing::tempdir().unwrap();
    let folders = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path(), |_| {}).await;
    let (_, thread) = seed(&running.core, folders.path()).await;
    let plain = folders.path().join("plain");
    let repo = folders.path().join("repo");
    std::fs::create_dir(&plain).unwrap();
    for args in [
        &["init", "-q", repo.to_str().unwrap()][..],
        &[
            "-C",
            repo.to_str().unwrap(),
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "one",
        ],
        &[
            "-C",
            repo.to_str().unwrap(),
            "worktree",
            "add",
            "-q",
            "../owners",
        ],
    ] {
        let mut command = std::process::Command::new("git");
        command
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args);
        let run = feresa_agents::spawn_alone_std(&mut command).unwrap().wait();
        assert!(run.unwrap().success());
    }
    let owners = dunce::canonicalize(folders.path().join("owners")).unwrap();
    let mut server = Server::start(dir.path(), &thread);
    server.initialize().await;

    let (text, is_error) = server
        .call_tool("ask_to_delete", json!({"folders": [plain]}))
        .await;
    assert!(
        is_error && text.contains("neither a worktree nor a project"),
        "{text}"
    );
    let (text, is_error) = server
        .call_tool("ask_to_delete", json!({"folders": [owners, plain]}))
        .await;
    assert!(!is_error, "{text}");
    let shown = asked_folders_in(&text);
    assert_eq!(shown[0], owners.to_str().unwrap());
    assert!(text.contains("Only the owner's click"), "{text}");
    assert!(owners.exists() && plain.exists());
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_guide_is_read_by_its_topic_and_names_only_real_tools() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut server = Server::start(dir.path(), &ThreadId("t-1".into()));
    server.initialize().await;
    let reply = server.request("tools/list", json!({})).await;
    let tools = reply["result"]["tools"].as_array().unwrap();
    let mut names: Vec<_> = tools.iter().filter_map(|it| it["name"].as_str()).collect();
    let fields = tools
        .iter()
        .filter_map(|it| it["inputSchema"]["properties"].as_object());
    for (field, schema) in fields.flatten() {
        names.push(field);
        let values = schema["enum"].as_array().into_iter().flatten();
        names.extend(values.filter_map(Value::as_str));
    }
    let topics = &tools.last().unwrap()["inputSchema"]["properties"]["topic"]["enum"];
    let topics: Vec<String> = serde_json::from_value(topics.clone()).unwrap();
    assert_eq!(topics, ["browser", "issues", "finish", "devices"]);
    for topic in topics {
        let (text, is_error) = server.call_tool("guide", json!({"topic": topic})).await;
        assert!(!is_error && text.starts_with("# "), "{text}");
        // The command for another device has this one's paths in it.
        let words = text
            .lines()
            .filter(|line| !line.contains(" on <device> "))
            .flat_map(|line| line.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')));
        for word in words.filter(|word| word.contains('_')) {
            assert!(names.contains(&word), "{topic} names {word}");
        }
    }
    let (text, is_error) = server.call_tool("guide", json!({"topic": "x"})).await;
    assert!(
        is_error && text.contains("browser, issues, finish, devices"),
        "{text}"
    );
}

#[tokio::test]
async fn the_devices_guide_has_the_command_as_this_device_runs_it() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut server = Server::start(dir.path(), &ThreadId("t-1".into()));
    server.initialize().await;
    let (text, is_error) = server.call_tool("guide", json!({"topic": "devices"})).await;
    assert!(!is_error, "{text}");
    assert!(
        text.contains("feresa-core.exe on <device> --data-dir "),
        "{text}"
    );
    assert!(
        text.contains(" -- '<command>'`") && !text.contains('{'),
        "{text}"
    );
}

#[tokio::test]
async fn finish_session_is_not_taken_without_what_the_owner_reads_on_the_card() {
    let dir = feresa_testing::tempdir().unwrap();
    let folder = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path(), |_| {}).await;
    let (_, thread) = seed(&running.core, folder.path()).await;
    let mut server = Server::start(dir.path(), &thread);
    server.initialize().await;
    let done = json!([{"done": ["A smaller readout"]}]);
    for (arguments, says) in [
        (json!({"summary": "Built."}), "Say in completed"),
        (
            json!({"summary": "Built.", "completed": [{"issue": 5, "done": [" "]}], "how_to_test": ["x"]}),
            "Say in completed",
        ),
        (
            json!({"summary": "Built.", "completed": done}),
            "Say in how_to_test",
        ),
        (
            json!({"summary": "Built.", "completed": done, "how_to_test": []}),
            "Say in how_to_test",
        ),
    ] {
        let (text, is_error) = server.call_tool("finish_session", arguments).await;
        assert!(is_error && text.starts_with(says), "{text}");
    }
    let given = json!({"summary": "Built.", "completed": done, "how_to_test": ["Look at it."]});
    let (text, is_error) = server.call_tool("finish_session", given).await;
    assert!(!is_error, "{text}");
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn propose_issue_batch_answers_without_the_core() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut server = Server::start(dir.path(), &ThreadId("t-1".into()));
    server.initialize().await;

    let (text, is_error) = server
        .call_tool(
            "propose_issue_batch",
            json!({"issues": [14, 15], "reason": "Both in the chat start."}),
        )
        .await;
    assert!(!is_error, "{text}");
    assert!(text.starts_with("Shown to the owner as a card"), "{text}");

    for (arguments, says) in [
        (json!({"issues": [], "reason": "x"}), "at least one issue"),
        (json!({"issues": [0], "reason": "x"}), "at least one issue"),
        (json!({"issues": [3], "reason": " "}), "why"),
        (json!({"issues": [3]}), "reason"),
    ] {
        let (text, is_error) = server.call_tool("propose_issue_batch", arguments).await;
        assert!(is_error, "{text}");
        assert!(text.contains(says), "{text}");
    }
}

#[tokio::test]
async fn draft_issue_creates_and_answers_drafted_id() {
    let dir = feresa_testing::tempdir().unwrap();
    let folder = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path(), |_| {}).await;
    let (project, thread) = seed(&running.core, folder.path()).await;
    let mut server = Server::start(dir.path(), &thread);
    server.initialize().await;

    let (text, is_error) = server
        .call_tool(
            "draft_issue",
            json!({"title": "[BUG] Crash on save", "body": "Steps to reproduce.", "labels": ["bug", "priority: high"], "owner_brought_it_up": true}),
        )
        .await;
    assert!(!is_error, "{text}");
    let listed = drafts::list(&running.core, project.clone()).await.unwrap();
    assert_eq!(listed.len(), 1);
    let draft = &listed[0];
    assert_eq!(text, draft_result_text(&draft.id));
    assert_eq!(draft_id_in(&text), Some(draft.id.as_str()));
    assert_eq!(
        (draft.title.as_str(), draft.body.as_str()),
        ("[BUG] Crash on save", "Steps to reproduce.")
    );
    assert_eq!(draft.labels, ["bug", "priority: high"]);
    assert!(draft.assignees.is_empty());
    assert_eq!(draft.thread_id, Some(thread.clone()));

    let (text, is_error) = server
        .call_tool(
            "update_draft_issue",
            json!({"draft": draft.id, "body": "Better steps."}),
        )
        .await;
    assert!(!is_error, "{text}");
    assert_eq!(text, format!("Changed {}.", draft.id));
    let changed = drafts::get(&running.core, draft.id.clone()).await.unwrap();
    assert_eq!(changed.title, "[BUG] Crash on save");
    assert_eq!(changed.body, "Better steps.");

    // The core's own words come back as the tool's error, so Claude can say what went wrong.
    drafts::discard(&running.core, draft.id.clone())
        .await
        .unwrap();
    let (text, is_error) = server
        .call_tool("post_issue", json!({"draft": draft.id}))
        .await;
    assert!(is_error);
    assert_eq!(text, "That draft was discarded.");
    let (text, is_error) = server
        .call_tool(
            "update_draft_issue",
            json!({"draft": "d-nosuch", "title": "[BUG] x"}),
        )
        .await;
    assert!(is_error);
    assert_eq!(text, "That draft is gone.");
    let (text, is_error) = server
        .call_tool("draft_issue", json!({"title": "No body"}))
        .await;
    assert!(is_error);
    assert!(text.contains("body"), "{text}");
    let unknown = server
        .request(
            "tools/call",
            json!({"name": "delete_repo", "arguments": {}}),
        )
        .await;
    assert_eq!(unknown["error"]["code"], -32602);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_draft_needs_one_priority_and_its_label_follows_the_title() {
    let dir = feresa_testing::tempdir().unwrap();
    let folder = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path(), |_| {}).await;
    let (project, thread) = seed(&running.core, folder.path()).await;
    let mut server = Server::start(dir.path(), &thread);
    server.initialize().await;
    let wrong = [
        json!([]),
        json!(["bug"]),
        json!(["bug", "priority: urgent"]),
        json!(["help wanted"]),
        json!(["bug", "priority: high", "priority: low"]),
    ];

    let mut arguments = json!({"title": "[BUG] Crash", "body": "On save.", "owner_brought_it_up": true, "left_because": "other_part", "why_not_now": "It is in the installer."});
    let (text, is_error) = server.call_tool("draft_issue", arguments.clone()).await;
    assert!(is_error && text.contains("\"priority: medium\""), "{text}");
    for labels in &wrong {
        arguments["labels"] = labels.clone();
        for brought_up in [false, true] {
            arguments["owner_brought_it_up"] = json!(brought_up);
            let (text, is_error) = server.call_tool("draft_issue", arguments.clone()).await;
            assert!(
                is_error && !text.starts_with("Not filed."),
                "{labels}: {text}"
            );
        }
    }
    let listed = drafts::list(&running.core, project.clone()).await.unwrap();
    assert!(listed.is_empty());

    arguments["labels"] = json!(["bug", "priority: low"]);
    let (text, is_error) = server.call_tool("draft_issue", arguments.clone()).await;
    assert!(is_error && text.contains("why_low"), "{text}");
    arguments["labels"] = json!(LABELS);
    let (text, is_error) = server.call_tool("draft_issue", arguments).await;
    assert!(!is_error, "{text}");
    let id = draft_id_in(&text).unwrap().to_owned();
    for labels in &wrong {
        let change = json!({"draft": id, "labels": labels});
        let (text, is_error) = server.call_tool("update_draft_issue", change).await;
        assert!(is_error, "{labels}: {text}");
    }
    let kept = drafts::get(&running.core, id.clone()).await.unwrap();
    assert_eq!(kept.labels, LABELS);
    let mut change =
        json!({"draft": id, "title": "[DESIGN] Crash", "labels": ["enhancement", "priority: low"]});
    let (text, is_error) = server.call_tool("update_draft_issue", change.clone()).await;
    assert!(is_error && text.contains("why_low"), "{text}");
    change["why_low"] = json!("Waits for the Mac.");
    let (text, is_error) = server.call_tool("update_draft_issue", change).await;
    assert!(!is_error, "{text}");
    let changed = drafts::get(&running.core, id.clone()).await.unwrap();
    assert_eq!(changed.labels, ["design", "priority: low"]);
    for (part, is_right, labels) in [
        (
            json!({"body": "On close.", "why_low": "", "why_rare": " "}),
            true,
            vec!["design", "priority: low"],
        ),
        (
            json!({"labels": ["priority: low", "rare"]}),
            false,
            vec!["design", "priority: low"],
        ),
        (
            json!({"why_rare": "Takes a full disk."}),
            true,
            vec!["design", "priority: low", "rare"],
        ),
        (
            json!({"labels": ["priority: low", "ui"]}),
            true,
            vec!["design", "priority: low", "ui", "rare"],
        ),
        (
            json!({"labels": ["priority: high"], "why_rare": "x"}),
            false,
            vec!["design", "priority: low", "ui", "rare"],
        ),
        (
            json!({"why_low": "Waits for the Mac."}),
            true,
            vec!["design", "priority: low", "ui"],
        ),
    ] {
        let mut change = part.clone();
        change["draft"] = json!(id);
        let (text, is_error) = server.call_tool("update_draft_issue", change).await;
        assert_eq!(is_error, !is_right, "{part}: {text}");
        let now = drafts::get(&running.core, id.clone()).await.unwrap();
        assert_eq!(now.labels, labels, "{part}");
    }

    // As a draft from before it was asked for.
    let unlabelled = DraftUpdateParams {
        draft_id: changed.id.clone(),
        title: None,
        body: None,
        labels: Some(vec!["enhancement".into()]),
        assignees: None,
    };
    drafts::update(&running.core, unlabelled).await.unwrap();
    let post = json!({"draft": changed.id});
    let (text, is_error) = server.call_tool("post_issue", post).await;
    assert!(is_error && text.starts_with("Not posted."), "{text}");
    let kept = drafts::get(&running.core, changed.id).await.unwrap();
    assert_eq!(kept.state, DraftState::Draft);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_draft_needs_a_title_with_one_category_but_the_owners_does_not() {
    let dir = feresa_testing::tempdir().unwrap();
    let folder = feresa_testing::tempdir().unwrap();
    let (running, gh, mut server) = with_repo(dir.path(), folder.path(), true).await;
    let url = "https://github.com/owner/app/issues/61";
    gh.reply(
        "repos/owner/app/issues",
        json!({"number": 61, "title": "Crash", "html_url": url}).to_string(),
    );
    let wrong = ["Crash", "[CRASH] On save", "[BUG] [DESIGN] Crash", "[BUG]"];

    let mut arguments = issue(true);
    for title in wrong {
        arguments["title"] = json!(title);
        for brought_up in [false, true] {
            arguments["owner_brought_it_up"] = json!(brought_up);
            let (text, is_error) = server.call_tool("draft_issue", arguments.clone()).await;
            assert!(
                is_error && text.contains("[PERFORMANCE]"),
                "{title}: {text}"
            );
        }
    }
    assert!(gh.calls().is_empty());

    let (text, is_error) = server.call_tool("draft_issue", issue(true)).await;
    assert!(!is_error, "{text}");
    let id = draft_id_in(&text).unwrap().to_owned();
    for title in wrong {
        let change = json!({"draft": id, "title": title});
        let (text, is_error) = server.call_tool("update_draft_issue", change).await;
        assert!(
            is_error && text.starts_with("Nothing was changed."),
            "{text}"
        );
    }
    let kept = drafts::get(&running.core, id.clone()).await.unwrap();
    assert_eq!(kept.title, "[BUG] Crash");

    // From here as the card asks, on the owner's click.
    let edited = json!({"draft_id": id, "title": "Crash"});
    let edited = json!({"id": 2, "method": DraftUpdate::NAME, "params": edited});
    let answer = ask(&running, &edited).await;
    assert_eq!(answer["result"]["title"], "Crash", "{answer}");
    let (text, is_error) = server.call_tool("post_issue", json!({"draft": id})).await;
    assert!(is_error && text.starts_with("Not posted."), "{text}");
    assert!(posts(&gh).is_empty());
    let post = json!({"id": 3, "method": DraftPost::NAME, "params": {"draft_id": id}});
    let answer = ask(&running, &post).await;
    assert_eq!(answer["result"]["state"], "posted", "{answer}");
    assert_eq!(posts(&gh)[0]["title"], "Crash");
    running.stop(Stop::Quit).await;
}

/// A core whose `gh` says whether the owner may push to `owner/app`, and a chat's server on it.
async fn with_repo(dir: &Path, folder: &Path, push: bool) -> (RunningCore, Arc<FakeGh>, Server) {
    let gh = FakeGh::new();
    gh.reply(
        "repos/owner/app",
        json!({"permissions": {"pull": true, "push": push}}).to_string(),
    );
    let fake = gh.clone();
    let running = start_in(dir, move |config| config.gh = fake).await;
    let (_, thread) = seed(&running.core, folder).await;
    let mut server = Server::start(dir, &thread);
    server.initialize().await;
    (running, gh, server)
}

fn issue(owner_brought_it_up: bool) -> Value {
    json!({"title": "[BUG] Crash", "body": "On save.", "labels": LABELS, "owner_brought_it_up": owner_brought_it_up, "left_because": "other_part", "why_not_now": "It is in the installer."})
}

#[tokio::test]
async fn a_posted_issue_changes_with_its_label_to_match() {
    let dir = feresa_testing::tempdir().unwrap();
    let folder = feresa_testing::tempdir().unwrap();
    let (running, gh, mut server) = with_repo(dir.path(), folder.path(), true).await;
    let labels = ["bug", "ui", "enhancement", "priority: low"].map(|name| json!({"name": name}));
    let issue = json!({"title": "[BUG] The list jumps", "labels": labels});
    gh.reply("repos/owner/app/issues/5", issue.to_string());
    let pull = json!({"title": "Fix", "labels": [], "pull_request": {}});
    gh.reply("repos/owner/app/issues/6", pull.to_string());

    for (wrong, says) in [
        (json!({"issue": 5}), "Give a title"),
        (json!({"issue": 5, "title": "The list jumps"}), "[DESIGN]"),
        (json!({"issue": 5, "priority": "urgent"}), "priority: high"),
        (json!({"issue": 5, "priority": "low"}), "why_low"),
        (
            json!({"issue": 5, "priority": "high", "why_rare": "x"}),
            "why_rare",
        ),
        (json!({"issue": 5, "why_rare": "x"}), "why_rare"),
        (json!({"issue": 6, "priority": "high"}), "pull request"),
    ] {
        let (text, is_error) = server.call_tool("change_issue", wrong).await;
        assert!(is_error && text.contains(says), "{text}");
    }
    assert!(posts(&gh).is_empty());

    let link = GithubLink {
        kind: GithubKind::Issue,
        number: 5,
        title: "[BUG] The list jumps".into(),
        url: "https://github.com/owner/app/issues/5".into(),
        state: None,
        head: None,
    };
    let linked = running.core.store.call(move |db| {
        let id = sessions::list(db, None)?[0].id.clone();
        sessions::set_links(db, &id, Some(&link), None)
    });
    linked.await.unwrap();
    assert_eq!(held_title(&running.core).await, "[BUG] The list jumps");
    let change = json!({"issue": 5, "title": "[DESIGN] The list is cramped"});
    let (text, is_error) = server.call_tool("change_issue", change).await;
    assert!(!is_error, "{text}");
    assert_eq!(
        held_title(&running.core).await,
        "[DESIGN] The list is cramped"
    );
    let change = json!({"issue": 5, "priority": "low", "why_rare": "Takes a full disk."});
    let (text, is_error) = server.call_tool("change_issue", change).await;
    assert!(!is_error, "{text}");
    let change = json!({"issue": 5, "priority": "high"});
    let (text, is_error) = server.call_tool("change_issue", change).await;
    assert!(!is_error, "{text}");
    assert_eq!(
        posts(&gh),
        [
            json!({"title": "[DESIGN] The list is cramped", "labels": ["design", "ui", "priority: low"]}),
            json!({"title": "[BUG] The list jumps", "labels": ["bug", "ui", "priority: low", "rare"]}),
            json!({"title": "[BUG] The list jumps", "labels": ["bug", "ui", "priority: high"]}),
        ]
    );
    running.stop(Stop::Quit).await;
}

/// The title the only session knows its issue by.
async fn held_title(core: &Core) -> String {
    let all = core.store.call(|db| sessions::list(db, None)).await;
    all.unwrap()[0].issue.clone().unwrap().title
}

/// What was sent to be posted, without the question whose repository it is.
fn posts(gh: &FakeGh) -> Vec<Value> {
    let calls = gh.calls().into_iter();
    calls
        .filter(|call| call.stdin.is_some())
        .map(|call| call.stdin_json())
        .collect()
}

#[tokio::test]
async fn only_what_claude_found_itself_is_posted_at_once() {
    let dir = feresa_testing::tempdir().unwrap();
    let folder = feresa_testing::tempdir().unwrap();
    let (running, gh, mut server) = with_repo(dir.path(), folder.path(), true).await;
    let url = "https://github.com/owner/app/issues/61";
    gh.reply(
        "repos/owner/app/issues",
        json!({"number": 61, "title": "[BUG] Crash", "html_url": url}).to_string(),
    );

    let (text, is_error) = server.call_tool("draft_issue", issue(true)).await;
    assert!(!is_error, "{text}");
    let theirs = draft_id_in(&text).unwrap();
    assert_eq!(text, draft_result_text(theirs));
    let kept = drafts::get(&running.core, theirs.into()).await.unwrap();
    assert_eq!((kept.state, kept.posted), (DraftState::Draft, None));

    let mut unsaid = issue(true);
    unsaid
        .as_object_mut()
        .unwrap()
        .remove("owner_brought_it_up");
    let (text, is_error) = server.call_tool("draft_issue", unsaid).await;
    assert!(is_error && text.contains("owner_brought_it_up"), "{text}");
    let rare = json!(["bug", "priority: low"]);
    for (part, value) in [
        ("left_because", Value::Null),
        ("left_because", json!("not_asked_for")),
        ("why_not_now", json!(" ")),
        ("labels", rare),
    ] {
        let mut unreasoned = issue(false);
        unreasoned[part] = value;
        unreasoned["why_rare"] = match part {
            "labels" => json!("Takes a full disk."),
            _ => Value::Null,
        };
        let (text, is_error) = server.call_tool("draft_issue", unreasoned).await;
        assert!(is_error && text.starts_with("Not filed."), "{part}: {text}");
    }
    assert!(gh.calls().is_empty());

    let (text, is_error) = server.call_tool("draft_issue", issue(false)).await;
    assert!(!is_error, "{text}");
    let found = draft_id_in(&text).unwrap();
    assert_eq!(
        text,
        drafted_text(found, &format!("Posted {found} as #61: {url}"))
    );
    let posted = drafts::get(&running.core, found.into()).await.unwrap();
    assert_eq!(posted.state, DraftState::Posted);
    assert_eq!(posted.posted.map(|link| link.number), Some(61));
    assert_eq!(
        posts(&gh),
        [
            json!({"title": "[BUG] Crash", "body": "On save.\n\n**Why it was not fixed right away:** It is in the installer.", "labels": LABELS, "assignees": []})
        ]
    );

    for (priority, why_rare, labelled) in [
        (
            "priority: high",
            Value::Null,
            json!(["bug", "priority: high"]),
        ),
        (
            "priority: low",
            json!("Takes a full disk."),
            json!(["bug", "priority: low", "rare"]),
        ),
    ] {
        let mut serious = issue(false);
        serious["left_because"] = json!("rare_but_serious");
        serious["labels"] = json!(["bug", priority]);
        serious["why_rare"] = why_rare;
        let (text, is_error) = server.call_tool("draft_issue", serious).await;
        assert!(!is_error, "{text}");
        assert_eq!(posts(&gh).last().unwrap()["labels"], labelled);
    }
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_found_issue_that_cannot_be_posted_stays_a_draft() {
    let refused = GhOutput {
        status: 1,
        stdout: Vec::new(),
        stderr: b"gh: Issues are disabled (HTTP 410)".to_vec(),
    };
    let garbled = GhOutput {
        status: 0,
        stdout: b"<html>".to_vec(),
        stderr: Vec::new(),
    };
    for (push, answer, sent, says) in [
        (
            false,
            None,
            0,
            "Not posted: owner/app is not the owner's repository",
        ),
        (
            true,
            Some(Ok(refused)),
            1,
            "Not posted: GitHub said: Issues are disabled",
        ),
        (true, Some(Err(GhError::TimedOut)), 1, MAYBE_DONE),
        (true, Some(Ok(garbled)), 1, MAYBE_DONE),
    ] {
        let dir = feresa_testing::tempdir().unwrap();
        let folder = feresa_testing::tempdir().unwrap();
        let (running, gh, mut server) = with_repo(dir.path(), folder.path(), push).await;
        match answer {
            Some(Ok(output)) => gh.reply_with("repos/owner/app/issues", output),
            Some(Err(err)) => gh.fail("repos/owner/app/issues", err),
            None => {}
        }
        let (text, is_error) = server.call_tool("draft_issue", issue(false)).await;
        assert!(!is_error, "{text}");
        let (_, became) = text.split_once('\n').unwrap();
        assert!(became.starts_with(says), "{text}");
        let id = draft_id_in(&text).unwrap().to_owned();
        let kept = drafts::get(&running.core, id).await.unwrap();
        assert_eq!((kept.state, kept.posted), (DraftState::Draft, None));
        assert_eq!(posts(&gh).len(), sent);
        running.stop(Stop::Quit).await;
    }
}

#[tokio::test]
async fn mcp_reconnects_after_core_restart() {
    let dir = feresa_testing::tempdir().unwrap();
    let folder = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path(), |_| {}).await;
    let (project, thread) = seed(&running.core, folder.path()).await;
    let first_port = running.port;
    let mut server = Server::start(dir.path(), &thread);
    server.initialize().await;
    let draft = json!({"title": "[BUG] Before", "body": "One.", "labels": LABELS, "owner_brought_it_up": true});
    let (text, is_error) = server.call_tool("draft_issue", draft).await;
    assert!(!is_error, "{text}");
    running.stop(Stop::Quit).await;

    let away = tokio::spawn(async move {
        let draft = json!({"title": "[BUG] While away", "body": "Two.", "labels": LABELS, "owner_brought_it_up": true});
        let answer = server.call_tool("draft_issue", draft).await;
        (server, answer)
    });
    pause(
        Duration::from_millis(300),
        "the call may as well come after the core",
    )
    .await;
    let running = start_in(dir.path(), |_| {}).await;
    assert_ne!(running.port, first_port);
    let (mut server, (text, is_error)) = away.await.unwrap();
    assert!(!is_error, "{text}");
    let (text, is_error) = server
        .call_tool(
            "draft_issue",
            json!({"title": "[BUG] After", "body": "Three.", "labels": LABELS, "owner_brought_it_up": true}),
        )
        .await;
    assert!(!is_error, "{text}");
    let titles: Vec<String> = drafts::list(&running.core, project)
        .await
        .unwrap()
        .into_iter()
        .map(|draft| draft.title)
        .collect();
    assert_eq!(titles, ["[BUG] Before", "[BUG] While away", "[BUG] After"]);
    running.stop(Stop::Quit).await;
}

async fn drafts_of(core: &Core, project: &ProjectId) -> Vec<IssueDraft> {
    drafts::list(core, project.clone()).await.unwrap()
}

/// The answer to one request, on a connection of its own.
async fn ask(running: &RunningCore, request: &Value) -> Value {
    let mut ws = window(running, &[]).await;
    ws.send(Message::text(request.to_string())).await.unwrap();
    loop {
        let frame = next(&mut ws).await;
        if frame["id"] == request["id"] {
            return frame;
        }
    }
}

#[tokio::test]
async fn a_request_asked_again_is_done_once_also_by_the_next_core() {
    let dir = feresa_testing::tempdir().unwrap();
    let folder = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path(), |_| {}).await;
    let (project, thread) = seed(&running.core, folder.path()).await;
    let create = |once: &str, title: &str| {
        let params =
            json!({"thread_id": thread, "title": title, "body": "Late.", "labels": LABELS});
        json!({"id": 2, "once": once, "method": DraftCreate::NAME, "params": params})
    };
    let made = ask(&running, &create("a", "[BUG] Tick")).await;
    assert!(made["result"]["id"].is_string(), "{made}");
    assert_eq!(ask(&running, &create("a", "[BUG] Tick")).await, made);
    let refused = ask(&running, &create("b", "")).await;
    assert!(refused["error"].is_object(), "{refused}");
    running.stop(Stop::Handover).await;

    let running = start_in(dir.path(), |_| {}).await;
    assert_eq!(ask(&running, &create("a", "[BUG] Tick")).await, made);
    assert_eq!(ask(&running, &create("b", "")).await, refused);
    assert_eq!(drafts_of(&running.core, &project).await.len(), 1);
    ask(&running, &create("c", "[BUG] Tock")).await;
    assert_eq!(drafts_of(&running.core, &project).await.len(), 2);
    running.stop(Stop::Quit).await;
}

/// Stands between an MCP server and `core`: passes its request on, and goes away instead of giving
/// it the answer. Returns that answer.
async fn lose_one_answer(listener: TcpListener, core: &RunningCore) -> Value {
    let (stream, _) = listener.accept().await.unwrap();
    let accept = |_: &Request, mut response: Response| {
        response.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_static("feresa.v1"),
        );
        Ok(response)
    };
    let mut ws = accept_hdr_async(stream, accept).await.unwrap();
    loop {
        let message = ws.next().await.unwrap().unwrap();
        let request: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
        if request["method"] != Hello::NAME {
            return ask(core, &request).await;
        }
        let hello = json!({"id": request["id"], "result": {}});
        ws.send(Message::text(hello.to_string())).await.unwrap();
    }
}

#[tokio::test]
async fn a_tool_whose_answer_was_lost_gets_it_from_the_next_core() {
    let dir = feresa_testing::tempdir().unwrap();
    let folder = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path(), |_| {}).await;
    let (project, thread) = seed(&running.core, folder.path()).await;
    let mut server = Server::start(dir.path(), &thread);
    server.initialize().await;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let file = dir.path().join(INSTANCE_FILE);
    let mut instance: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    instance["port"] = listener.local_addr().unwrap().port().into();
    std::fs::write(&file, instance.to_string()).unwrap();
    let draft = json!({"title": "[BUG] Tick", "body": "Late.", "labels": LABELS, "owner_brought_it_up": true});
    let asking = tokio::spawn(async move {
        let answer = server.call_tool("draft_issue", draft).await;
        (server, answer)
    });
    let lost = lose_one_answer(listener, &running).await;
    running.stop(Stop::Handover).await;

    let running = start_in(dir.path(), |_| {}).await;
    let (mut server, (text, is_error)) = asking.await.unwrap();
    assert!(!is_error, "{text}");
    let made = drafts_of(&running.core, &project).await;
    assert_eq!(made.len(), 1);
    assert_eq!(lost["result"]["id"], made[0].id);
    assert_eq!(text, draft_result_text(&made[0].id));

    // It reads the draft before it changes it, and only the change is written down.
    let change = json!({"draft": made[0].id, "title": "[BUG] Tock"});
    let (text, is_error) = server.call_tool("update_draft_issue", change).await;
    assert!(!is_error, "{text}");
    let written = running.core.store.call(|db| {
        let count = db.query_row("SELECT count(*) FROM once", [], |row| row.get::<_, i64>(0))?;
        Ok(count)
    });
    assert_eq!(written.await.unwrap(), 2);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_tool_cut_off_by_a_crash_is_not_done_again_and_says_so() {
    let dir = feresa_testing::tempdir().unwrap();
    let folder = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path(), |_| {}).await;
    let (project, thread) = seed(&running.core, folder.path()).await;
    running.stop(Stop::Quit).await;

    let (made, mut making) = mpsc::unbounded_channel();
    let mut router = Router::new();
    router.on::<Hello, _, _>(|_, params| async move {
        Ok(HelloResult {
            protocol_version: params.protocol_version,
            core_version: "0".into(),
            dev: true,
            restored_from_ms: None,
        })
    });
    router.on::<DraftCreate, _, _>(move |ctx, params| {
        let made = made.clone();
        async move {
            drafts::create(&ctx.core, params).await?;
            let _ = made.send(());
            std::future::pending().await
        }
    });
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let config = CoreConfig::new(dir.path().to_path_buf(), true);
    let crashing = runtime.spawn(async move { start(config, router).await.unwrap() });
    let crashing = crashing.await.unwrap();

    let mut server = Server::start(dir.path(), &thread);
    let asking = tokio::spawn(async move {
        let draft = json!({"title": "[BUG] Tick", "body": "Late.", "labels": LABELS, "owner_brought_it_up": true});
        server.call_tool("draft_issue", draft).await
    });
    tokio::time::timeout(TIMEOUT, making.recv())
        .await
        .expect("the draft was never made")
        .unwrap();
    runtime.shutdown_background();
    drop(crashing);

    let running = start_in(dir.path(), |_| {}).await;
    let (text, is_error) = asking.await.unwrap();
    assert!(is_error);
    assert_eq!(text, MAYBE_DONE);
    assert_eq!(drafts_of(&running.core, &project).await.len(), 1);
    running.stop(Stop::Quit).await;
}

/// A chat's Claude reaches only its own drafts, never another chat's or another project's.
#[tokio::test]
async fn drafts_of_another_chat_are_refused() {
    let dir = feresa_testing::tempdir().unwrap();
    let folder = feresa_testing::tempdir().unwrap();
    let elsewhere = feresa_testing::tempdir().unwrap();
    let gh = FakeGh::new();
    let fake = gh.clone();
    let running = start_in(dir.path(), move |config| config.gh = fake).await;
    let (_, thread) = seed(&running.core, folder.path()).await;
    let (_, other_project) = seed(&running.core, elsewhere.path()).await;
    let mine = thread.clone();
    let same_session = running
        .core
        .store
        .call(move |db| {
            let session = threads::get(db, &mine)?.unwrap().session_id;
            Ok(threads::create(db, &session, AgentKind::Claude)?
                .unwrap()
                .thread
                .id)
        })
        .await
        .unwrap();
    let mut server = Server::start(dir.path(), &thread);
    server.initialize().await;

    for owner in [same_session, other_project] {
        let theirs = drafts::create(
            &running.core,
            DraftCreateParams {
                thread_id: owner,
                title: "Theirs".into(),
                body: "Not yours.".into(),
                labels: vec![],
                assignees: vec![],
            },
        )
        .await
        .unwrap();
        let (text, is_error) = server
            .call_tool(
                "update_draft_issue",
                json!({"draft": theirs.id, "title": "[BUG] Mine now"}),
            )
            .await;
        assert!(is_error, "{text}");
        assert_eq!(text, "That draft belongs to another chat.");
        let (text, is_error) = server
            .call_tool("post_issue", json!({"draft": theirs.id}))
            .await;
        assert!(is_error, "{text}");
        assert_eq!(text, "That draft belongs to another chat.");
        let unchanged = drafts::get(&running.core, theirs.id.clone()).await.unwrap();
        assert_eq!(unchanged.title, "Theirs");
        assert_eq!(unchanged.state, DraftState::Draft);
    }
    assert!(gh.calls().is_empty());
    running.stop(Stop::Quit).await;
}

/// Hands the test each spec it is started with; its agents never answer.
struct RecordingDriver {
    specs: mpsc::UnboundedSender<ThreadStart>,
    agents: Mutex<Vec<(mpsc::Receiver<Input>, mpsc::Sender<Output>)>>,
}

impl AgentDriver for RecordingDriver {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn start(&self, spec: ThreadStart, _: &str) -> BoxFuture<'static, io::Result<Running>> {
        let (input, inputs) = mpsc::channel(16);
        let (outputs, output) = mpsc::channel(16);
        self.agents.lock().unwrap().push((inputs, outputs));
        let _ = self.specs.send(spec);
        Box::pin(async move {
            Ok(Running {
                input,
                output,
                link: None,
            })
        })
    }
}

#[tokio::test]
async fn claude_chats_start_with_feresas_mcp_server() {
    let dir = feresa_testing::tempdir().unwrap();
    let folder = feresa_testing::tempdir().unwrap();
    let (specs, mut started) = mpsc::unbounded_channel();
    let driver = Arc::new(RecordingDriver {
        specs,
        agents: Mutex::new(Vec::new()),
    });
    let running = start_in(dir.path(), |config| config.drivers.register(driver)).await;
    let (_, thread) = seed(&running.core, folder.path()).await;

    let mut request = format!("ws://127.0.0.1:{}/", running.port)
        .into_client_request()
        .unwrap();
    let protocols = format!("feresa.v1, feresa.token.{}", running.token);
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_str(&protocols).unwrap(),
    );
    let (mut ws, _) = connect_async(request).await.unwrap();
    let frames = [
        json!({"id": 1, "method": Hello::NAME, "params": HelloParams {
            protocol_version: PROTOCOL_VERSION,
            client: "mcp tests".into(),
        }}),
        json!({"id": 2, "method": ThreadSend::NAME, "params": ThreadSendParams {
            thread_id: thread.clone(),
            text: "Write up the crash as an issue.".into(),
            images: vec![],
            mentions: vec![],
            attachments: vec![],
        }}),
    ];
    for frame in frames {
        ws.send(Message::text(frame.to_string())).await.unwrap();
    }
    let spec = tokio::time::timeout(TIMEOUT, started.recv())
        .await
        .expect("the agent was never started")
        .unwrap();

    let exe = std::env::current_exe().unwrap();
    let data_dir = std::path::absolute(dir.path()).unwrap();
    assert_eq!(
        spec.mcp,
        Some(McpLaunch {
            command: dunce::simplified(&exe).to_path_buf(),
            args: vec![
                "mcp".into(),
                "--data-dir".into(),
                data_dir.to_string_lossy().into_owned(),
                "--thread".into(),
                thread.0.clone(),
            ],
        })
    );
    drop(ws);
    running.stop(Stop::Quit).await;
}

type Window =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// A window that says hello, sends `frames` and has read its answers to them.
async fn window(running: &RunningCore, frames: &[Value]) -> Window {
    let mut request = format!("ws://127.0.0.1:{}/", running.port)
        .into_client_request()
        .unwrap();
    let protocols = format!("feresa.v1, feresa.token.{}", running.token);
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_str(&protocols).unwrap(),
    );
    let (mut ws, _) = connect_async(request).await.unwrap();
    let hello = json!({"id": 1, "method": Hello::NAME, "params": HelloParams {
        protocol_version: PROTOCOL_VERSION,
        client: "mcp tests".into(),
    }});
    for frame in [&hello].into_iter().chain(frames) {
        ws.send(Message::text(frame.to_string())).await.unwrap();
        let mut reply = next(&mut ws).await;
        while [OnMacCommands::NAME, OnAppPrograms::NAME]
            .contains(&reply["event"].as_str().unwrap_or_default())
        {
            reply = next(&mut ws).await;
        }
        assert!(reply["result"].is_object(), "{reply}");
    }
    ws
}

async fn next(ws: &mut Window) -> Value {
    let message = tokio::time::timeout(TIMEOUT, ws.next())
        .await
        .expect("timed out waiting for a frame")
        .unwrap()
        .unwrap();
    serde_json::from_str(message.to_text().unwrap()).unwrap()
}

#[tokio::test]
async fn an_app_tool_is_answered_by_the_window_with_the_tab() {
    let dir = feresa_testing::tempdir().unwrap();
    let folder = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path(), |_| {}).await;
    let (_, thread) = seed(&running.core, folder.path()).await;
    let mut server = Server::start(dir.path(), &thread);
    server.initialize().await;
    let serve = json!({"id": 2, "method": BrowserServe::NAME, "params": {}});
    let mut ws = window(&running, &[serve]).await;
    let calls = [
        (
            "app_open",
            json!({"app": "godot", "folder": "game", "args": ["res://town.tscn"]}),
            json!({"tool": "open", "app": "godot", "folder": "game", "editor": false, "args": ["res://town.tscn"]}),
        ),
        (
            "app_look",
            json!({"window": 2}),
            json!({"tool": "look", "window": 2}),
        ),
        (
            "app_act",
            json!({"action": "press", "text": "W", "ms": 500}),
            json!({"tool": "act", "action": "press", "text": "W", "ms": 500}),
        ),
    ];
    let asks = calls.clone();
    let asking = tokio::spawn(async move {
        let mut said = Vec::new();
        for (name, arguments, _) in asks {
            said.push(server.call_tool(name, arguments).await);
        }
        said
    });
    for (name, _, task) in &calls {
        let asked = next(&mut ws).await;
        assert_eq!(asked["event"], OnAppAsked::NAME);
        assert_eq!(asked["data"]["thread_id"], thread.0);
        assert_eq!(asked["data"]["task"], *task);
        let answer = json!({"id": 3, "method": BrowserAnswer::NAME, "params": {
            "id": asked["data"]["id"],
            "answer": {"text": name},
        }});
        ws.send(Message::text(answer.to_string())).await.unwrap();
        assert_eq!(next(&mut ws).await["id"], 3);
    }
    let said = asking.await.unwrap();
    let wanted = calls.map(|(name, ..)| (name.to_owned(), false));
    assert_eq!(said, wanted);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_browser_tool_is_answered_by_the_window_with_the_browser() {
    let dir = feresa_testing::tempdir().unwrap();
    let folder = feresa_testing::tempdir().unwrap();
    let running = start_in(dir.path(), |_| {}).await;
    let (_, thread) = seed(&running.core, folder.path()).await;
    let mut server = Server::start(dir.path(), &thread);
    server.initialize().await;

    let click = json!({"action": "click", "at": "e3"});
    let (text, is_error) = server.call_tool("browser_act", click.clone()).await;
    assert!(is_error && text.contains("window is closed"), "{text}");
    let (text, is_error) = server
        .call_tool("browser_act", json!({"action": "dance"}))
        .await;
    assert!(is_error && text.contains("Wrong arguments"), "{text}");
    let scroll = json!({"action": "scroll", "at": "5,5", "text": "down 3"});
    let (text, is_error) = server.call_tool("screen_act", scroll).await;
    assert!(is_error && text.contains("its screen tab"), "{text}");

    let (text, is_error) = server.call_tool("app_open", json!({"app": "godot"})).await;
    assert!(is_error && text.contains("its app tab"), "{text}");
    let (text, is_error) = server
        .call_tool("app_open", json!({"app": "blender"}))
        .await;
    assert!(is_error && text.contains("Wrong arguments"), "{text}");

    let serve = json!({"id": 2, "method": BrowserServe::NAME, "params": {}});
    let call = json!({"name": "browser_act", "arguments": click});
    let asking = tokio::spawn(async move {
        let reply = server.request("tools/call", call.clone()).await;
        let cut_off = server.request("tools/call", call).await;
        (reply, cut_off)
    });
    // An update keeps the window for a moment, which the call waits out.
    pause(
        Duration::from_millis(300),
        "the call may as well come after the window",
    )
    .await;
    let mut ws = window(&running, &[serve]).await;
    let asked = next(&mut ws).await;
    assert_eq!(asked["event"], OnBrowserAsked::NAME);
    assert_eq!(asked["data"]["thread_id"], thread.0);
    assert_eq!(
        asked["data"]["task"],
        json!({"tool": "act", "action": "click", "at": "e3"})
    );
    let answer = |text: &str| {
        json!({"id": 3, "method": BrowserAnswer::NAME, "params": {
            "id": asked["data"]["id"],
            "answer": {"text": text, "image": {"media_type": "image/jpeg", "data_base64": "/9j/"}},
        }})
    };
    // Another connection cannot answer for the window.
    window(&running, &[answer("forged")]).await;
    ws.send(Message::text(answer("seen").to_string()))
        .await
        .unwrap();
    assert_eq!(next(&mut ws).await["id"], 3);
    assert_eq!(next(&mut ws).await["event"], OnBrowserAsked::NAME);
    drop(ws);

    let (reply, cut_off) = asking.await.unwrap();
    assert_eq!(
        reply["result"]["content"],
        json!([
            {"type": "text", "text": "seen"},
            {"type": "image", "data": "/9j/", "mimeType": "image/jpeg"},
        ])
    );
    let text = cut_off["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("window closed"), "{text}");
    running.stop(Stop::Quit).await;
}
