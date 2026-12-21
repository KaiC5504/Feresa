//! The environment an agent's program starts with.

use std::ffi::{OsStr, OsString};

/// Dropped by exact name, on top of every name starting with `CLAUDE` or `ANTHROPIC_`.
const DROPPED: &[&str] = &[
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
    "AI_AGENT",
    "API_TIMEOUT_MS",
    "DISABLE_AUTOUPDATER",
    "DISABLE_MICROCOMPACT",
    "MCP_CONNECTION_NONBLOCKING",
    "MCP_SERVER_CONNECTION_BATCH_SIZE",
    "USE_LOCAL_OAUTH",
    "USE_STAGING_OAUTH",
    "BUN_ENABLE_CRASH_REPORTING",
    "COREPACK_ENABLE_AUTO_PIN",
    "GIT_EDITOR",
    "NODE_OPTIONS",
];

/// The parent's environment without the variables that would move the agent off the user's
/// subscription (API keys) or make it behave as part of a parent agent session.
pub fn scrubbed_env(
    parent: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    parent.into_iter().filter(|(name, _)| keeps(name)).collect()
}

/// For every `claude` Feresa starts: `scrubbed_env` with Claude Code's own model calls that
/// Feresa has no use for switched off, the terminal title and the next-prompt suggestion.
pub fn claude_env(
    parent: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    let mut env = scrubbed_env(parent);
    env.push(("CLAUDE_CODE_DISABLE_TERMINAL_TITLE".into(), "1".into()));
    env.push((
        "CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION".into(),
        "false".into(),
    ));
    env
}

fn keeps(name: &OsStr) -> bool {
    let name = name.to_string_lossy().to_ascii_uppercase();
    // A user who moved their Claude settings folder still needs it.
    if name == "CLAUDE_CONFIG_DIR" {
        return true;
    }
    !(name.starts_with("CLAUDE")
        || name.starts_with("ANTHROPIC_")
        || DROPPED.contains(&name.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(list: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        list.iter().map(|(k, v)| (k.into(), v.into())).collect()
    }

    #[test]
    fn scrubbed_env_removes_agent_variables() {
        let parent = pairs(&[
            ("ANTHROPIC_API_KEY", "key"),
            ("PATH", r"C:\Windows\System32"),
            ("anthropic_base_url", "https://example.invalid"),
            ("CLAUDE_CONFIG_DIR", r"D:\Settings\claude"),
            ("CLAUDE_CODE_ENTRYPOINT", "cli"),
            ("USERPROFILE", r"C:\Users\someone"),
            ("CLAUDECODE", "1"),
            ("NODE_OPTIONS", "--inspect"),
            ("MY_CLAUDE_NOTE", "kept"),
            ("OPENAI_API_KEY", "key"),
        ]);
        let expected = pairs(&[
            ("PATH", r"C:\Windows\System32"),
            ("CLAUDE_CONFIG_DIR", r"D:\Settings\claude"),
            ("USERPROFILE", r"C:\Users\someone"),
            ("MY_CLAUDE_NOTE", "kept"),
        ]);
        assert_eq!(scrubbed_env(parent), expected);
    }

    #[test]
    fn claude_env_turns_the_side_calls_off_even_when_the_parent_turned_them_on() {
        let parent = pairs(&[
            ("PATH", r"C:\Windows\System32"),
            ("CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION", "true"),
        ]);
        let expected = pairs(&[
            ("PATH", r"C:\Windows\System32"),
            ("CLAUDE_CODE_DISABLE_TERMINAL_TITLE", "1"),
            ("CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION", "false"),
        ]);
        assert_eq!(claude_env(parent), expected);
    }
}
