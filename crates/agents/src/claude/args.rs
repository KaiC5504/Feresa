//! The command line and environment `claude` is started with, as `docs/notes/claude-wire.md`
//! settles them: stream-json both ways, permission prompts sent to the host, and the user's own
//! sign-in and settings left to the program.

use std::ffi::OsString;
use std::io;

use feresa_protocol::{
    AFTER_MERGE_TOOL, APP_LOOK_TOOL, ASK_DELETE_TOOL, BATCH_TOOL, DRAFT_TOOL, FINISH_TOOL,
    FIXED_TOOL, GUIDE_TOOL, MCP_SERVER, OPEN_FILE_TOOL, PAGE_LOG_TOOL, PAGE_LOOK_TOOL,
    PAGE_OPEN_TOOL, PAGE_READ_TOOL, PHONE_LOG_TOOL, PROGRAMS_TOOL, PROGRESS_TOOL, PROJECT_TOOL,
    READ_ISSUE_TOOL, READ_LOCAL_ISSUES_TOOL, SCREEN_LOOK_TOOL, SIMULATOR_LOOK_TOOL,
    SIMULATOR_OPEN_TOOL, SKILL_TOOL, STOP_PROGRAM_TOOL, UPDATE_LOCAL_ISSUE_TOOL, UPDATE_TOOL,
};
use serde_json::json;

use super::is_conversation_id;
use crate::driver::{McpLaunch, ThreadStart};
use crate::env::claude_env;

pub const DEFAULT_MODE: &str = "auto";
/// What programs, and Claude Code itself, take the folder for temporary files from. Not `TMP`: Git
/// Bash makes that `/tmp` for all its programs at once, those of other sessions too.
const TEMP: [&str; 2] = ["TEMP", "CLAUDE_CODE_TMPDIR"];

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
    let mut args = Vec::from([
        "--output-format",
        "stream-json",
        "--verbose",
        "--input-format",
        "stream-json",
        "--include-partial-messages",
        "--permission-prompt-tool",
        "stdio",
        "--setting-sources",
        match spec.without_folders_own {
            true => "user",
            false => "user,project,local",
        },
        // Always passed: the user's settings may choose another default mode.
        "--permission-mode",
        spec.mode.as_deref().unwrap_or(DEFAULT_MODE),
    ]);
    for (name, value) in [
        ("--model", &spec.model),
        ("--effort", &spec.effort),
        ("--resume", &spec.resume),
        ("--append-system-prompt", &spec.rules),
    ] {
        if let Some(value) = value {
            args.extend([name, value]);
        }
    }
    // Without it thinking streams as token counts with no text.
    args.extend(["--thinking-display", "summarized"]);
    let config = spec.mcp.as_ref().map(mcp_config);
    if let Some(config) = &config {
        args.extend(["--mcp-config", config]);
        // The owner wants what Claude found itself posted without a prompt, which drafting does; any other draft,
        // a proposed batch or a change to an issue Feresa keeps itself reaches nobody, finishing takes no paths and removes only
        // what the session made, asking to delete or proposing a skill only shows the owner a card, opening
        // a file only shows it,
        // a program is stopped only when this session started it, and setting the steps, reading a
        // guide or a phone's log or looking at a web page, a simulator, an app or another device's screen
        // changes nothing, so these never wait for a permission; posting a draft, moving, opening another
        // device's screen, which turns its own off, opening an app, which runs a program, and clicking, typing or running a script in one go
        // through the chat's permission mode like any other tool. Last, because the flag takes
        // every value up to the next flag.
        args.extend([
            "--allowedTools",
            DRAFT_TOOL,
            UPDATE_TOOL,
            BATCH_TOOL,
            READ_LOCAL_ISSUES_TOOL,
            READ_ISSUE_TOOL,
            UPDATE_LOCAL_ISSUE_TOOL,
            FINISH_TOOL,
            FIXED_TOOL,
            ASK_DELETE_TOOL,
            SKILL_TOOL,
            PROJECT_TOOL,
            AFTER_MERGE_TOOL,
            GUIDE_TOOL,
            OPEN_FILE_TOOL,
            PROGRESS_TOOL,
            PROGRAMS_TOOL,
            STOP_PROGRAM_TOOL,
            PHONE_LOG_TOOL,
            PAGE_OPEN_TOOL,
            PAGE_READ_TOOL,
            PAGE_LOOK_TOOL,
            PAGE_LOG_TOOL,
            SIMULATOR_OPEN_TOOL,
            SIMULATOR_LOOK_TOOL,
            SCREEN_LOOK_TOOL,
            APP_LOOK_TOOL,
        ]);
    }
    Ok(args.into_iter().map(OsString::from).collect())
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
    // Claude is told that an option of its questions can have a preview only with this set.
    env.push((
        "CLAUDE_CODE_QUESTION_PREVIEW_FORMAT".into(),
        "markdown".into(),
    ));
    env.push(("BUN_ENABLE_CRASH_REPORTING".into(), "0".into()));
    if spec.continue_interrupted {
        env.push(("CLAUDE_CODE_RESUME_INTERRUPTED_TURN".into(), "1".into()));
    }
    if let Some(temp) = &spec.temp {
        // Without `TMP`, Git Bash takes `TEMP`.
        let is = |name: &OsString, other: &str| name.eq_ignore_ascii_case(other);
        if !env.iter().any(|(name, _)| is(name, "TMP"))
            && let Some((_, usual)) = env.iter().find(|(name, _)| is(name, "TEMP")).cloned()
        {
            env.push(("TMP".into(), usual));
        }
        env.retain(|(name, _)| !TEMP.iter().any(|temp| name.eq_ignore_ascii_case(temp)));
        env.extend(TEMP.map(|name| (name.into(), temp.into())));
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
                "mcp__feresa__propose_issue_batch",
                "mcp__feresa__read_local_issues",
                "mcp__feresa__read_issue",
                "mcp__feresa__update_local_issue",
                "mcp__feresa__finish_session",
                "mcp__feresa__failure_fixed",
                "mcp__feresa__ask_to_delete",
                "mcp__feresa__propose_skill",
                "mcp__feresa__propose_project",
                "mcp__feresa__propose_after_merge",
                "mcp__feresa__guide",
                "mcp__feresa__open_file",
                "mcp__feresa__set_progress",
                "mcp__feresa__list_programs",
                "mcp__feresa__stop_program",
                "mcp__feresa__phone_log",
                "mcp__feresa__browser_open",
                "mcp__feresa__browser_read",
                "mcp__feresa__browser_screenshot",
                "mcp__feresa__browser_log",
                "mcp__feresa__simulator_open",
                "mcp__feresa__simulator_look",
                "mcp__feresa__screen_look",
                "mcp__feresa__app_look"
            ]
        );
        assert!(!args.iter().any(|a| a.contains("post_issue")));

        let plain = strings(&ThreadStart::default());
        assert_eq!(args[..plain.len()], plain[..]);
        assert_eq!(args.len(), plain.len() + 28);
    }

    #[test]
    fn rules_are_added_to_claude_codes_own_prompt() {
        let rules = "The owner's rules:\n- Say \"why\", in plain words.";
        let args = strings(&ThreadStart {
            rules: Some(rules.into()),
            ..ThreadStart::default()
        });
        let at = args.iter().position(|a| a == "--append-system-prompt");
        assert_eq!(args[at.unwrap() + 1], rules);
        let others = strings(&ThreadStart::default());
        assert!(!others.iter().any(|a| a.contains("system-prompt")));
    }

    #[test]
    fn a_temp_folder_takes_the_place_of_the_parents_but_not_as_tmp() {
        let with = |parent: &[(&str, &str)], spec: &ThreadStart| {
            let parent: Vec<(OsString, OsString)> = parent
                .iter()
                .map(|&(name, value)| (name.into(), value.into()))
                .collect();
            let mut temps: Vec<(String, String)> = env(parent, spec)
                .into_iter()
                .map(|(name, value)| (name.into_string().unwrap(), value.into_string().unwrap()))
                .filter(|(name, _)| {
                    let name = name.to_uppercase();
                    name == "TMP" || TEMP.contains(&name.as_str())
                })
                .collect();
            temps.sort();
            temps
        };
        let usual = [("Temp", "C:\\t"), ("TMP", "C:\\t"), ("PATH", "p")];
        let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> {
            list.iter()
                .map(|&(name, value)| (name.into(), value.into()))
                .collect()
        };
        assert_eq!(
            with(&usual, &ThreadStart::default()),
            pairs(&[("TMP", "C:\\t"), ("Temp", "C:\\t")])
        );
        let own = ThreadStart {
            temp: Some(PathBuf::from("C:\\own")),
            ..ThreadStart::default()
        };
        for parent in [&usual[..], &usual[..1]] {
            assert_eq!(
                with(parent, &own),
                pairs(&[
                    ("CLAUDE_CODE_TMPDIR", "C:\\own"),
                    ("TEMP", "C:\\own"),
                    ("TMP", "C:\\t")
                ])
            );
        }
    }

    #[test]
    fn a_strangers_folder_gives_claude_code_nothing_to_run_as_it_starts() {
        let sources = |without_folders_own| {
            let args = strings(&ThreadStart {
                without_folders_own,
                ..ThreadStart::default()
            });
            let at = args.iter().position(|it| it == "--setting-sources");
            args[at.unwrap() + 1].clone()
        };
        assert_eq!(sources(false), "user,project,local");
        assert_eq!(sources(true), "user");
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
