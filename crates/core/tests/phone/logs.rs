//! A phone's log, kept by the core and read by a chat's Claude.

use feresa_phone_protocol::{LOG_LINES, LogLevel, LogLine, Reply, Request};
use feresa_protocol::*;
use serde_json::json;

use super::lab::Lab;
use super::tools::Server;

fn line(seq: u64, level: LogLevel, text: &str) -> LogLine {
    LogLine {
        run: "run".into(),
        seq,
        at_ms: 1_800_000_000_000 + seq as i64,
        level,
        part: "chat".into(),
        version: "1.0 (7)".into(),
        text: text.into(),
    }
}

fn everything() -> PhoneLogParams {
    PhoneLogParams {
        limit: 100,
        ..PhoneLogParams::default()
    }
}

#[tokio::test]
async fn a_chat_reads_what_the_phone_logged() {
    let mut lab = Lab::new().await;
    let (thread, _agent) = lab.chat("Queue").await;
    let mut before = Server::start(lab.dir.path(), &thread.id);
    let begun = before.initialize().await;
    let instructions = begun["result"]["instructions"].as_str().unwrap();
    assert!(!instructions.contains("phone_log"), "no phone is paired");
    let listed = before.request("tools/list", json!({})).await.to_string();
    assert!(!listed.contains("phone_log"));

    let (phone, mut link) = lab.phone().await;
    let batch = vec![
        line(1, LogLevel::Info, "open abc"),
        line(2, LogLevel::Warn, "page abc, rows: 0"),
    ];
    for _ in 0..2 {
        let lines = batch.clone();
        assert_eq!(link.ask(Request::Log { lines }).await, Reply::Done {});
    }
    let too_many = vec![line(3, LogLevel::Info, "x"); LOG_LINES + 1];
    let refused = link.ask(Request::Log { lines: too_many }).await;
    assert!(matches!(refused, Reply::Failed { .. }), "{refused:?}");

    let mut server = Server::start(lab.dir.path(), &thread.id);
    let begun = server.initialize().await;
    let instructions = begun["result"]["instructions"].as_str().unwrap();
    assert!(instructions.contains("phone_log"));
    assert!(instructions.len() <= 2048, "{}", instructions.len());
    let listed = server.request("tools/list", json!({})).await.to_string();
    assert!(listed.contains("phone_log"));
    let (text, is_error) = server.call_tool("phone_log", json!({})).await;
    assert!(!is_error, "{text}");
    assert_eq!(text.matches("open abc").count(), 1, "{text}");
    assert!(text.contains("Test phone: connected on this network"));
    assert!(text.contains("-- app 1.0 (7)"));
    let asked = json!({"level": "warn", "since": "2027-01-01 00:00"});
    let (text, _) = server.call_tool("phone_log", asked).await;
    assert!(text.contains("WARN chat: page abc, rows: 0"), "{text}");
    assert!(!text.contains("open abc"), "{text}");
    let (text, is_error) = server.call_tool("phone_log", json!({"phone": "x"})).await;
    assert!(
        is_error && text.contains("No iPhone of that name"),
        "{text}"
    );

    let phone_id = phone.id();
    assert!(lab.dir.path().join("phone-logs").join(&phone_id).exists());
    let removed = PhoneRemoveParams { phone_id };
    lab.window.call::<PhoneRemove>(removed).await.unwrap();
    let kept = std::fs::read_dir(lab.dir.path().join("phone-logs")).unwrap();
    assert_eq!(kept.count(), 0, "a removed phone's log is still there");
    let gone = lab.window.call::<PhoneLogRead>(everything()).await;
    assert_eq!(gone.unwrap_err().code, ErrorCode::NotFound);
    lab.stop().await;
}

#[tokio::test]
async fn a_log_sent_again_after_a_restart_is_kept_once() {
    let mut lab = Lab::new().await;
    let (mut phone, mut link) = lab.phone().await;
    let one = vec![line(1, LogLevel::Info, "one")];
    let request = Request::Log { lines: one.clone() };
    assert_eq!(link.ask(request).await, Reply::Done {});

    let mut lab = lab.restart().await;
    phone.moved_to(&lab.code().await);
    let mut link = phone.link().await;
    let lines = [one, vec![line(2, LogLevel::Error, "two")]].concat();
    assert_eq!(link.ask(Request::Log { lines }).await, Reply::Done {});
    let page = lab.window.call::<PhoneLogRead>(everything()).await.unwrap();
    let texts: Vec<&str> = page
        .entries
        .iter()
        .map(|entry| entry.text.as_str())
        .collect();
    assert_eq!(texts, ["one", "two"]);
    lab.stop().await;
}
