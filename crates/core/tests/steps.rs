//! A chat's Claude is held to the list of steps the owner follows, and to naming what runs on.

#[path = "common/lab.rs"]
mod lab;

use feresa_agents::driver::HookAnswer;
use feresa_protocol::*;
use lab::{Agent, Lab};

fn command_step() -> ToolStep {
    ToolStep {
        kind: ToolKind::Command,
        title: "ls".into(),
        detail: None,
        status: StepStatus::Running,
        input: serde_json::json!({"command": "ls"}),
        result: None,
        duration_ms: None,
        elapsed_s: None,
    }
}

async fn call(agent: &mut Agent, id: &str) -> HookAnswer {
    shows(agent, id, ItemBody::ToolStep(command_step())).await;
    agent.begin("ls").await.1
}

async fn shows(agent: &Agent, id: &str, body: ItemBody) {
    let item = Item {
        id: ItemId(id.into()),
        turn_id: Some(TurnId("t1".into())),
        parent_id: None,
        at_ms: 1,
        body,
    };
    agent.emit(ThreadEvent::Upsert { item }).await;
}

async fn server(agent: &Agent, status: &str) {
    let mcp_servers = vec![McpServer {
        name: MCP_SERVER.into(),
        status: status.into(),
    }];
    let meta = ThreadMeta {
        mcp_servers,
        ..ThreadMeta::default()
    };
    agent.emit(ThreadEvent::Meta { meta }).await;
}

#[tokio::test]
async fn claude_is_reminded_of_its_steps_before_a_call_is_held() {
    let mut lab = Lab::new().await;
    let mut client = lab.client().await;
    let project = client.project(&lab.repo()).await;
    let session = client.session(&project, false).await;
    let (chat, mut agent) = lab.chat(&mut client, &session).await;
    server(&agent, "connected").await;
    let mut reminded = Vec::new();
    for n in 1..=5 {
        let id = format!("a{n}");
        shows(&agent, &id, ItemBody::ToolStep(command_step())).await;
        assert_eq!(agent.edits(Some("agent-1")).await, HookAnswer::Nothing);
        if is_reminder(&agent.ran(&id, "ls").await) {
            reminded.push(n);
        }
    }
    assert_eq!(reminded, [4]);
    assert!(held(&call(&mut agent, "a6").await));

    // After tools that nobody is asked about, the reminder comes with the first call that would
    // else be held.
    let message = client.send(&chat).await;
    agent.takes(message).await;
    for n in 1..=8 {
        let step = ToolStep {
            kind: ToolKind::Read,
            ..command_step()
        };
        shows(&agent, &format!("b{n}"), ItemBody::ToolStep(step)).await;
    }
    assert!(is_reminder(&agent.edits(None).await));
    assert!(held(&agent.edits(None).await));
    lab.stop().await;
}

fn is_reminder(answer: &HookAnswer) -> bool {
    matches!(answer, HookAnswer::Tell(text) if text.contains("set_progress"))
}

fn held(answer: &HookAnswer) -> bool {
    matches!(answer, HookAnswer::Refuse(why) if why.contains("set_progress"))
}

#[tokio::test]
async fn a_message_that_makes_work_needs_its_own_list_of_steps() {
    let mut lab = Lab::new().await;
    let mut client = lab.client().await;
    let project = client.project(&lab.repo()).await;
    let session = client.session(&project, false).await;
    let (chat, mut agent) = lab.chat(&mut client, &session).await;
    assert!(agent.spec.sets_progress);
    server(&agent, "connected").await;
    for n in 1..=5 {
        let answer = call(&mut agent, &format!("a{n}")).await;
        assert_eq!(is_reminder(&answer), n == 4, "{answer:?}");
        assert!(!held(&answer));
    }
    assert!(held(&call(&mut agent, "a6").await));
    assert!(held(&agent.edits(None).await));
    assert_eq!(agent.edits(Some("agent-1")).await, HookAnswer::Nothing);

    let entries = ["Look", "Fix", "Test"].map(|text| TodoEntry {
        text: text.into(),
        status: TodoStatus::Pending,
    });
    let list = ItemBody::Todo {
        entries: entries.to_vec(),
    };
    shows(&agent, "todo", list).await;
    for n in 1..=6 {
        assert_eq!(
            call(&mut agent, &format!("b{n}")).await,
            HookAnswer::Nothing
        );
    }

    let message = client.send(&chat).await;
    agent.takes(message).await;
    for n in 1..=5 {
        let answer = call(&mut agent, &format!("c{n}")).await;
        assert_eq!(is_reminder(&answer), n == 4, "{answer:?}");
        assert!(!held(&answer));
    }
    assert!(held(&call(&mut agent, "c6").await));

    server(&agent, "failed").await;
    assert_eq!(call(&mut agent, "c7").await, HookAnswer::Nothing);
    lab.stop().await;
}

#[tokio::test]
async fn a_command_that_runs_on_needs_a_name() {
    let mut lab = Lab::new().await;
    let mut client = lab.client().await;
    let project = client.project(&lab.repo()).await;
    let session = client.session(&project, false).await;
    let (_chat, mut agent) = lab.chat(&mut client, &session).await;
    let command = |more: serde_json::Value| {
        let mut input = serde_json::json!({"command": "npm run dev"});
        input
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        input
    };
    let on = serde_json::json!({"run_in_background": true});
    let blank = serde_json::json!({"run_in_background": true, "description": " "});
    let named = serde_json::json!({"run_in_background": true, "description": "Show the page"});
    for input in [on, blank] {
        let (_, answer) = agent.begin_as(command(input)).await;
        assert!(matches!(answer, HookAnswer::Refuse(why) if why.contains("description")));
    }
    for input in [named, serde_json::json!({})] {
        assert_eq!(agent.begin_as(command(input)).await.1, HookAnswer::Nothing);
    }
    lab.stop().await;
}

#[tokio::test]
async fn a_long_wait_goes_to_the_background() {
    let mut lab = Lab::new().await;
    let mut client = lab.client().await;
    let project = client.project(&lab.repo()).await;
    let session = client.session(&project, false).await;
    let (_chat, mut agent) = lab.chat(&mut client, &session).await;
    let loops = "until grep -q done log; do sleep 5; done";
    for (tool, command) in [
        ("Bash", loops),
        ("Bash", "sleep 60"),
        ("PowerShell", "Start-Sleep -Seconds 90"),
        ("Bash", "gh pr checks 5 --watch"),
    ] {
        let input = serde_json::json!({"command": command, "timeout": 600_000});
        let (_, answer) = agent.begin_in(tool, None, input).await;
        assert!(
            matches!(&answer, HookAnswer::Refuse(why) if why.contains("run_in_background")),
            "{command}: {answer:?}"
        );
    }
    let on = serde_json::json!({
        "command": loops, "run_in_background": true, "description": "Wait for the log"
    });
    let limited = serde_json::json!({"command": loops, "timeout": 50_000});
    let whole = serde_json::json!({"command": loops});
    let short = serde_json::json!({"command": "sleep 5; ls"});
    for (tool, subagent, input) in [
        ("Bash", None, on),
        ("Bash", None, limited),
        ("Bash", None, short),
        ("Monitor", None, whole.clone()),
        ("Bash", Some("agent-1"), whole),
    ] {
        let (_, answer) = agent.begin_in(tool, subagent, input.clone()).await;
        assert_eq!(answer, HookAnswer::Nothing, "{input}");
    }
    lab.stop().await;
}
