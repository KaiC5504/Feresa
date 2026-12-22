//! The command line and environment `claude` is started with, as `docs/notes/claude-wire.md`
//! settles them: stream-json both ways, permission prompts sent to the host, and the user's own
//! sign-in and settings left to the program.

use std::ffi::OsString;
use std::io;

use feresa_protocol::{BATCH_TOOL, DRAFT_TOOL, MCP_SERVER, UPDATE_TOOL};
use serde_json::json;

use super::is_conversation_id;
use crate::driver::{McpLaunch, ThreadStart};
use crate::env::claude_env;

pub const DEFAULT_MODE: &str = "auto";

pub fn args(spec: &ThreadStart) -> io::Result<Vec<OsString>> {
    // A session can come from another device, and with it the id that lands here.
    if let Some(id) = &spec.resume
        && !is_conversation_id(id)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the chat's conversation has an id Claude Code never makes",
        ));
    }
    let mut args: Vec<OsString> = [
        "--output-format",
        "stream-json",
        "--verbose",
        "--input-format",
        "stream-json",
        "--include-partial-messages",
        "--permission-prompt-tool",
        "stdio",
        "--setting-sources",
        "user,project,local",
        // Always passed: the user's settings may choose another default mode.
        "--permission-mode",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    args.push(spec.mode.as_deref().unwrap_or(DEFAULT_MODE).into());
    let mut flag = |name: &str, value: &Option<String>| {
        if let Some(value) = value {
            args.push(name.into());
            args.push(value.into());
        }
    };
    flag("--model", &spec.model);
    flag("--effort", &spec.effort);
    flag("--resume", &spec.resume);
    // Without it thinking streams as token counts with no text.
    args.push("--thinking-display".into());
    args.push("summarized".into());
    if let Some(mcp) = &spec.mcp {
        args.push("--mcp-config".into());
        args.push(mcp_config(mcp).into());
        // A draft or a proposed batch reaches nobody, so making one never waits for a
        // permission; posting and moving go through the chat's permission mode like any other
        // tool. Last, because the flag takes every value up to the next flag.
        args.push("--allowedTools".into());
        args.push(DRAFT_TOOL.into());
        args.push(UPDATE_TOOL.into());
        args.push(BATCH_TOOL.into());
    }
    Ok(args)
}

fn mcp_config(mcp: &McpLaunch) -> String {
    let server = json!({
        "type": "stdio",
        "command": mcp.command.to_string_lossy(),
        "args": mcp.args,
    });
    json!({ "mcpServers": { MCP_SERVER: server } }).to_string()
}

/// `parent` is the core's own environment.
pub fn env(
    parent: impl IntoIterator<Item = (OsString, OsString)>,
    spec: &ThreadStart,
) -> Vec<(OsString, OsString)> {
    let mut env = claude_env(parent);
    // These models get the to-do tools only when asked for them.
    env.push(("CLAUDE_CODE_ENABLE_TODO_TOOLS".into(), "1".into()));
    env.push(("BUN_ENABLE_CRASH_REPORTING".into(), "0".into()));
    if spec.continue_interrupted {
        env.push(("CLAUDE_CODE_RESUME_INTERRUPTED_TURN".into(), "1".into()));
    }
    env
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::{Value, json};

    use super::*;
    use crate::driver::McpLaunch;

    fn strings(spec: &ThreadStart) -> Vec<String> {
        args(spec)
            .unwrap()
            .into_iter()
            .map(|arg| arg.into_string().unwrap())
            .collect()
    }

    #[test]
    fn the_tool_is_not_pre_allowed() {
        let spec = ThreadStart {
            mcp: Some(McpLaunch {
                command: PathBuf::from("feresa-core.exe"),
                args: vec!["mcp".into()],
            }),
            ..ThreadStart::default()
        };
        let args = strings(&spec);
        assert!(args.iter().any(|a| a == "--allowedTools"));
        assert!(!args.iter().any(|a| a.contains("move_session")));
    }

    #[test]
    fn mcp_config_and_allowed_tools_when_set() {
        let launch = McpLaunch {
            command: PathBuf::from(r"C:\Feresa\feresa-core.exe"),
            args: ["mcp", "--data-dir", r"C:\Feresa data", "--thread", "t-1"]
                .map(String::from)
                .to_vec(),
        };
        let spec = ThreadStart {
            mcp: Some(launch),
            ..ThreadStart::default()
        };
        let args = strings(&spec);

        let at = args.iter().position(|a| a == "--mcp-config").unwrap();
        let config: Value = serde_json::from_str(&args[at + 1]).unwrap();
        assert_eq!(
            config,
            json!({"mcpServers": {"feresa": {
                "type": "stdio",
                "command": r"C:\Feresa\feresa-core.exe",
                "args": ["mcp", "--data-dir", r"C:\Feresa data", "--thread", "t-1"],
            }}})
        );
        let at = args.iter().position(|a| a == "--allowedTools").unwrap();
        assert_eq!(
            args[at + 1..],
            [
                "mcp__feresa__draft_issue",
                "mcp__feresa__update_draft_issue",
                "mcp__feresa__propose_issue_batch"
            ]
        );
        assert!(!args.iter().any(|a| a.contains("post_issue")));

        let plain = strings(&ThreadStart::default());
        assert_eq!(args[..plain.len()], plain[..]);
        assert_eq!(args.len(), plain.len() + 6);
    }

    #[test]
    fn only_an_id_claude_code_makes_is_resumed() {
        let resuming = |id: &str| {
            args(&ThreadStart {
                resume: Some(id.into()),
                ..ThreadStart::default()
            })
        };
        let id = "3f1c2b7e-0000-4000-8000-00000000000a";
        let made = resuming(id).unwrap();
        let at = made.iter().position(|arg| arg == "--resume").unwrap();
        assert_eq!(made[at + 1], id);
        for other in [
            "",
            "memory",
            "--dangerously-skip-permissions",
            "-p",
            "3F1C2B7E-0000-4000-8000-00000000000A",
            "3f1c2b7e000040008000000000000001",
            "{3f1c2b7e-0000-4000-8000-00000000000a}",
            "3f1c2b7e-0000-4000-8000-00000000000a ",
        ] {
            assert!(resuming(other).is_err(), "{other:?}");
        }
    }

    #[test]
    fn no_mcp_without_launch() {
        let args = strings(&ThreadStart::default());
        assert!(
            !args
                .iter()
                .any(|a| a == "--mcp-config" || a == "--allowedTools" || a.contains("mcp__"))
        );
    }
}
