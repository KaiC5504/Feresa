//! The shell commands in what another tool server is asked to do, such as Terminator's
//! `run_command`, to be judged like Claude Code's own.

use std::path::PathBuf;

use feresa_agents::driver::HookAsk;
use serde_json::Value;

/// The fields that hold a command, in whatever tool.
const COMMAND: [&str; 4] = ["command", "cmd", "run", "commands"];
const FOLDER: [&str; 4] = ["working_directory", "workdir", "working_dir", "cwd"];

/// `ask` as Claude Code's own tools would have asked for each command in it. A command whose shell
/// is not told comes once for each.
pub(crate) fn commands_in(ask: &HookAsk) -> Vec<HookAsk> {
    let mut found = Vec::new();
    look_in(ask, &ask.input, &mut found);
    found
}

fn look_in(ask: &HookAsk, value: &Value, found: &mut Vec<HookAsk>) {
    match value {
        Value::Array(items) => items.iter().for_each(|it| look_in(ask, it, found)),
        Value::Object(fields) => {
            let said = |name: &str| fields.get(name).and_then(Value::as_str);
            // What an engine runs is a program's code and no command.
            let is_code = said("engine").is_some_and(|it| !it.is_empty());
            let folder = FOLDER.into_iter().find_map(said).map(PathBuf::from);
            let folder = folder.map_or_else(|| ask.cwd.clone(), |it| ask.cwd.join(it));
            for (name, value) in fields {
                if !COMMAND.contains(&name.as_str()) {
                    look_in(ask, value, found);
                    continue;
                }
                if is_code {
                    continue;
                }
                let commands: Vec<&str> = match value {
                    Value::String(command) => vec![command],
                    Value::Array(all) => all.iter().filter_map(Value::as_str).collect(),
                    _ => Vec::new(),
                };
                for command in commands {
                    for tool in shells(said("shell")) {
                        found.push(HookAsk {
                            tool: (*tool).into(),
                            input: serde_json::json!({ "command": command }),
                            cwd: folder.clone(),
                            ..ask.clone()
                        });
                    }
                }
                if value.is_object() || value.is_array() {
                    look_in(ask, value, found);
                }
            }
        }
        _ => {}
    }
}

fn shells(named: Option<&str>) -> &'static [&'static str] {
    let named = named.unwrap_or_default().to_lowercase();
    let named = named.rsplit(['/', '\\']).next().unwrap_or_default();
    match named.trim_end_matches(".exe") {
        "powershell" | "pwsh" => &["PowerShell"],
        "bash" | "sh" | "zsh" => &["Bash"],
        _ => &["PowerShell", "Bash"],
    }
}

#[cfg(test)]
mod tests {
    use feresa_agents::driver::HookPoint;
    use serde_json::json;

    use super::*;

    fn found(input: Value) -> Vec<(String, String, String)> {
        let ask = HookAsk {
            id: "h1".into(),
            point: HookPoint::BeforeOther,
            tool: "mcp__terminator__run_command".into(),
            call: None,
            input,
            output: Value::Null,
            cwd: r"Q:\app".into(),
            agent_id: None,
        };
        let told = |it: HookAsk| {
            let command = it.input["command"].as_str().unwrap().to_owned();
            (it.tool, command, it.cwd.to_string_lossy().into_owned())
        };
        commands_in(&ask).into_iter().map(told).collect()
    }

    #[test]
    fn a_command_is_found_wherever_it_stands() {
        let one = |tool: &str, command: &str, folder: &str| {
            (tool.to_owned(), command.to_owned(), folder.to_owned())
        };
        let bash = json!({"run": "ls", "shell": "bash", "env": {}});
        assert_eq!(found(bash), [one("Bash", "ls", r"Q:\app")]);
        let elsewhere =
            json!({"command": "dir", "shell": "pwsh.exe", "working_directory": r"Q:\b"});
        assert_eq!(found(elsewhere), [one("PowerShell", "dir", r"Q:\b")]);
        let steps = json!({"steps": [
            {"tool_name": "click", "arguments": {"selector": "x"}},
            {"steps": [{"tool_name": "run_command", "arguments": {"run": "ls", "shell": "sh"}}]},
        ]});
        assert_eq!(found(steps), [one("Bash", "ls", r"Q:\app")]);
        assert_eq!(found(json!({"commands": ["a", "b"]})).len(), 4);
        assert_eq!(found(json!({"run": "return 1", "engine": "js"})), []);
        assert_eq!(found(json!({"text": "rm -rf ."})), []);
    }
}
