//! What every chat's Claude is told by Feresa, however the chat starts and whatever its project.

#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

#[path = "common/lab.rs"]
mod lab;
#[path = "common/tools.rs"]
mod tools;

use feresa_agents::driver::{HookAnswer, Output};
use feresa_protocol::*;
use serde_json::{Value, json};

use lab::{Agent, Lab, git};
use tools::Server;

const RULES: &str = include_str!("../src/guides/rules.md");
/// These go along in every chat, so they stay short.
const RULES_LONGEST: usize = 1200;
const AGENT_RULES: &str = include_str!("../src/guides/agents.md");
/// And these with every subagent.
const AGENT_RULES_LONGEST: usize = 800;

/// The rules and the server's instructions a chat was started with.
async fn told(lab: &Lab, thread: &ThreadId, agent: &Agent) -> (String, String) {
    let mcp = agent.spec.mcp.as_ref().expect("Feresa's server");
    assert!(mcp.args.contains(&thread.0), "{:?}", mcp.args);
    let mut server = Server::start(lab.dir.path(), thread);
    let reply = server.initialize().await;
    let listed = reply["result"]["instructions"].as_str().unwrap();
    let rules = agent.spec.rules.clone().expect("the rules");
    (rules, listed.to_owned())
}

#[tokio::test]
async fn every_chat_is_told_the_same_however_it_starts() {
    let mut lab = Lab::new().await;
    std::fs::write(lab.repo().join("CLAUDE.md"), "Answer in French.\n").unwrap();
    lab.git(&["add", "."]);
    lab.git(&["commit", "-q", "-m", "instructions of its own"]);
    let bare = lab.folders.path().join("bare");
    std::fs::create_dir(&bare).unwrap();
    git(&bare, &["init", "-q"]);
    let plain = lab.folders.path().join("plain");
    std::fs::create_dir(&plain).unwrap();

    let mut client = lab.client().await;
    let mut all = Vec::new();
    let repo = client.project(&lab.repo()).await;
    let session = client.session(&repo, false).await;
    let (first, agent) = lab.chat(&mut client, &session).await;
    all.push(("new session", told(&lab, &first, &agent).await));
    let conversation = Output::AgentSession("s-1".into());
    agent.output.send(conversation).await.unwrap();
    agent
        .emit(ThreadEvent::TurnEnded {
            turn_id: TurnId("t1".into()),
            outcome: TurnOutcome::Completed,
            usage: None,
        })
        .await;

    let (second, agent) = lab.chat(&mut client, &session).await;
    all.push(("second chat", told(&lab, &second, &agent).await));
    let worktree = client.session(&repo, true).await;
    let (thread, agent) = lab.chat(&mut client, &worktree).await;
    assert_ne!(agent.spec.cwd, lab.repo());
    all.push(("worktree", told(&lab, &thread, &agent).await));
    for (name, folder) in [("no commits, no CLAUDE.md", &bare), ("no git", &plain)] {
        let project = client.project(folder).await;
        let session = client.session(&project, false).await;
        let (thread, agent) = lab.chat(&mut client, &session).await;
        all.push((name, told(&lab, &thread, &agent).await));
    }

    drop(client);
    let mut lab = lab.restart().await;
    let mut client = lab.client().await;
    let agent = lab.wake(&mut client, &first).await;
    assert_eq!(agent.spec.resume.as_deref(), Some("s-1"));
    all.push(("after a restart", told(&lab, &first, &agent).await));

    for (name, (rules, listed)) in &all {
        assert_eq!(rules, RULES, "{name}");
        assert_eq!(listed, &all[0].1.1, "{name}");
    }
    let own = std::fs::read_to_string(lab.repo().join("CLAUDE.md")).unwrap();
    assert_eq!(own.trim_end(), "Answer in French.");
    assert_eq!(std::fs::read_dir(&plain).unwrap().count(), 0);
    lab.stop().await;
}

#[tokio::test]
async fn every_subagent_is_told_its_rules_as_it_starts() {
    let mut lab = Lab::new().await;
    let mut client = lab.client().await;
    let repo = client.project(&lab.repo()).await;
    let session = client.session(&repo, false).await;
    let (_, mut agent) = lab.chat(&mut client, &session).await;
    for name in ["agent-1", "agent-2"] {
        let told = agent.starts_agent(name).await;
        assert_eq!(told, HookAnswer::Tell(AGENT_RULES.into()));
    }
    lab.stop().await;
}

#[test]
fn the_rules_stay_short() {
    assert!(
        AGENT_RULES.len() <= AGENT_RULES_LONGEST,
        "agents.md has {} characters of {AGENT_RULES_LONGEST}. Only what most subagents need goes \
         there (docs/decisions.md §3)",
        AGENT_RULES.len()
    );
    assert!(
        RULES.len() <= RULES_LONGEST,
        "rules.md has {} characters of {RULES_LONGEST}. Only what every chat needs goes there: \
         which tool to use when goes in instructions.md, how to do one kind of work in a guide, \
         and what must never be forgotten in a check (docs/decisions.md §3)",
        RULES.len()
    );
}

#[tokio::test]
async fn every_tool_and_guide_is_named_where_claude_sees_it() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut server = Server::start(dir.path(), &ThreadId("t-1".into()));
    let reply = server.initialize().await;
    let listed = reply["result"]["instructions"].as_str().unwrap();
    let words: Vec<&str> = [RULES, listed]
        .iter()
        .flat_map(|text| text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')))
        .collect();
    let reply = server.request("tools/list", json!({})).await;
    let tools = reply["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().filter_map(|it| it["name"].as_str()).collect();
    for name in &names {
        let told = match *name {
            // Their own tools lead to these.
            "update_draft_issue" | "change_issue" => words.contains(&"draft_issue"),
            name if name.starts_with("browser_") => words.contains(&"browser_"),
            name => words.contains(&name),
        };
        assert!(
            told,
            "neither the rules nor the list say when to use {name}"
        );
    }
    let of_agents = AGENT_RULES.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'));
    for word in words.iter().copied().chain(of_agents) {
        if !word.contains('_') {
            continue;
        }
        assert!(
            word == "browser_" || names.contains(&word),
            "no tool {word}"
        );
    }
    let guide = tools.iter().find(|it| it["name"] == "guide").unwrap();
    let topics: &Value = &guide["inputSchema"]["properties"]["topic"]["enum"];
    let description = guide["description"].as_str().unwrap();
    let named = listed
        .lines()
        .find_map(|line| line.strip_prefix("Guides: "));
    let named: Vec<&str> = named
        .expect("a line that names the guides")
        .trim_end_matches('.')
        .split(", ")
        .collect();
    assert_eq!(json!(named), *topics);
    for topic in topics.as_array().unwrap() {
        let topic = topic.as_str().unwrap();
        assert!(description.contains(&format!("{topic}: ")), "{description}");
    }
}
