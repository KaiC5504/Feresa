//! A chat's Claude is held to the list of steps the owner follows.

#[path = "common/lab.rs"]
mod lab;

use feresa_agents::driver::HookAnswer;
use feresa_protocol::*;
use lab::{Agent, Lab};

async fn call(agent: &mut Agent, id: &str) -> HookAnswer {
    let step = ToolStep {
        kind: ToolKind::Command,
        title: "ls".into(),
        detail: None,
        status: StepStatus::Running,
        input: serde_json::json!({"command": "ls"}),
        result: None,
        duration_ms: None,
        elapsed_s: None,
    };
    shows(agent, id, ItemBody::ToolStep(step)).await;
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
        assert_eq!(
            call(&mut agent, &format!("a{n}")).await,
            HookAnswer::Nothing
        );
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
        assert_eq!(
            call(&mut agent, &format!("c{n}")).await,
            HookAnswer::Nothing
        );
    }
    assert!(held(&call(&mut agent, "c6").await));

    server(&agent, "failed").await;
    assert_eq!(call(&mut agent, "c7").await, HookAnswer::Nothing);
    lab.stop().await;
}
