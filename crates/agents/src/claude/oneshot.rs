//! One short question to Claude Code outside any chat, with no settings files, MCP servers or slash
//! commands, and nothing saved to its history, answered only by a run on the subscription. `ask`
//! gets plain text back; `ask_json` gets JSON of a given shape back.

use std::ffi::OsString;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

use crate::env::claude_env;
use crate::locate::Install;
use crate::process::{AgentProcess, Exit, Output, Spawn};

/// Every hook off, since a hook runs a command of its own.
const NO_HOOKS: &str = r#"{"disableAllHooks":true}"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OneShot {
    /// The CLI's own default when `None`.
    pub model: Option<String>,
    pub effort: Option<String>,
    pub system: System,
    /// Built-in tools Claude may use; none when empty. Anything that would ask for a permission
    /// is refused, since nobody is there to answer.
    pub tools: Vec<String>,
    pub cwd: PathBuf,
    /// Folders the tools may reach besides `cwd`.
    pub folders: Vec<PathBuf>,
    pub timeout: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum System {
    /// In place of Claude Code's own system prompt.
    Replace(String),
    /// After Claude Code's own system prompt, which tells Claude its folder and how its tools work.
    Append(String),
}

enum End {
    Done(io::Result<(String, Exit)>),
    TimedOut,
    Stopped,
}

/// Runs `claude -p` with `prompt` on stdin and answers its result text. A run that would not be
/// on the subscription is ended before it asks the model anything and answers
/// `PermissionDenied`. A run that outlasts `opts.timeout` has its whole process tree ended and
/// answers `TimedOut`; a failed run answers with what Claude Code said, or else its stderr.
pub async fn ask(install: &Install, prompt: &str, opts: &OneShot) -> io::Result<String> {
    let (stdout, exit) = run_checked(install, prompt, opts, None, std::future::pending()).await?;
    let result = finished(&stdout, &exit)?;
    Ok(result["result"].as_str().unwrap_or_default().to_owned())
}

/// As `ask`, for an answer that fits the JSON `schema`, which comes back as that JSON. Once
/// `stop` is ready the whole process tree is ended and the answer is `Interrupted`.
pub async fn ask_json(
    install: &Install,
    prompt: &str,
    opts: &OneShot,
    schema: &str,
    stop: impl Future<Output = ()>,
) -> io::Result<Value> {
    let (stdout, exit) = run_checked(install, prompt, opts, Some(schema), stop).await?;
    answer_of(&stdout, &exit)
}

/// `run`, ended as soon as stdout shows the run is not on the subscription.
async fn run_checked(
    install: &Install,
    prompt: &str,
    opts: &OneShot,
    schema: Option<&str>,
    stop: impl Future<Output = ()>,
) -> io::Result<(String, Exit)> {
    let args = args(opts, schema);
    let mut said_account = false;
    let check = |line: &str| {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            return Ok(());
        };
        if message["type"] == "system" && message["subtype"] == "init" {
            said_account = true;
            return on_the_subscription(&message);
        }
        // A failed run is left to say why itself, which tells the owner more.
        let answered = message["subtype"] == "success" && message["is_error"] != true;
        if message["type"] == "result" && answered && !said_account {
            return Err(not_on_the_subscription(
                "Claude Code did not say which account it runs on",
            ));
        }
        Ok(())
    };
    run(install, prompt, opts, args, check, stop).await
}

/// `claude -p` on the owner's own sign-in starts with an `init` message whose `apiKeySource` is
/// `none`; anything else means an API key would be billed.
fn on_the_subscription(init: &Value) -> io::Result<()> {
    match init["apiKeySource"].as_str() {
        Some("none") => Ok(()),
        Some(source) => Err(not_on_the_subscription(&format!(
            "Claude Code would use an API key ({source}), not the subscription"
        ))),
        None => Err(not_on_the_subscription(
            "Claude Code did not say which account it runs on",
        )),
    }
}

fn not_on_the_subscription(said: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, said)
}

/// `check` sees each line of stdout as it comes; an error from it ends the run at once.
async fn run(
    install: &Install,
    prompt: &str,
    opts: &OneShot,
    args: Vec<OsString>,
    mut check: impl FnMut(&str) -> io::Result<()>,
    stop: impl Future<Output = ()>,
) -> io::Result<(String, Exit)> {
    let mut process = AgentProcess::spawn(Spawn {
        exe: install.exe.clone(),
        args,
        cwd: opts.cwd.clone(),
        env: claude_env(std::env::vars_os()),
    })?;
    let end = {
        let run = async {
            // `-p` reads all of stdin before it answers, so writing first cannot fill stdout.
            process.write_line(prompt).await?;
            process.close_stdin();
            let mut stdout = String::new();
            while let Output::Line(line) = process.next_line_or_exit().await {
                check(&line)?;
                stdout.push_str(&line);
                stdout.push('\n');
            }
            io::Result::Ok((stdout, process.wait().await))
        };
        tokio::select! {
            done = tokio::time::timeout(opts.timeout, run) => match done {
                Ok(done) => End::Done(done),
                Err(_) => End::TimedOut,
            },
            () = stop => End::Stopped,
        }
    };
    match end {
        End::Done(Err(err)) => {
            process.kill_tree();
            Err(err)
        }
        End::Done(done) => done,
        End::TimedOut => {
            process.kill_tree();
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("claude -p gave no answer within {:?}", opts.timeout),
            ))
        }
        End::Stopped => {
            process.kill_tree();
            Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "claude -p was stopped",
            ))
        }
    }
}

fn exited(exit: &Exit, stdout: &str) -> io::Error {
    let said = match exit.stderr_tail.trim() {
        "" => stdout.trim(),
        stderr => stderr,
    };
    io::Error::other(format!(
        "claude -p exited with code {:?}: {said}",
        exit.code
    ))
}

/// What `claude -p --output-format stream-json` answered: its structured output, or else its
/// result text read as JSON.
fn answer_of(stdout: &str, exit: &Exit) -> io::Result<Value> {
    let result = finished(stdout, exit)?;
    if result["structured_output"].is_object() {
        return Ok(result["structured_output"].clone());
    }
    let text = result["result"].as_str().unwrap_or_default().trim();
    json_in(text).ok_or_else(|| io::Error::other("Claude's answer was not the JSON asked for"))
}

/// The `result` message of a run that succeeded. A run Claude Code reports as failed answers
/// with what it said.
fn finished(stdout: &str, exit: &Exit) -> io::Result<Value> {
    let Some(result) = result_of(stdout) else {
        if exit.code != Some(0) {
            return Err(exited(exit, stdout));
        }
        return Err(io::Error::other("Claude Code gave no result"));
    };
    let text = result["result"].as_str().unwrap_or_default().trim();
    if result["is_error"] == true || result["subtype"].as_str().is_some_and(|s| s != "success") {
        let said = match text {
            "" => result["subtype"].as_str().unwrap_or("it failed"),
            text => text,
        };
        return Err(io::Error::other(format!("Claude Code said: {said}")));
    }
    Ok(result)
}

/// The last `result` message in stdout, one message to a line.
fn result_of(stdout: &str) -> Option<Value> {
    stdout
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|message| message["type"] == "result")
}

/// The JSON object in a model's text, with any code fence or words around it left out.
fn json_in(text: &str) -> Option<Value> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    let value: Value = serde_json::from_str(text.get(start..=end)?).ok()?;
    value.is_object().then_some(value)
}

/// `schema` asks for JSON of that shape.
fn args(opts: &OneShot, schema: Option<&str>) -> Vec<OsString> {
    let mut args: Vec<&str> = vec!["-p"];
    if let Some(model) = &opts.model {
        args.extend(["--model", model]);
    }
    if let Some(effort) = &opts.effort {
        args.extend(["--effort", effort]);
    }
    // `--verbose` puts every message on stdout, the `init` one with its account among them.
    args.extend(["--output-format", "stream-json", "--verbose"]);
    if let Some(schema) = schema {
        args.extend(["--json-schema", schema]);
    }
    args.push("--no-session-persistence");
    let tools = opts.tools.join(",");
    args.extend(["--tools", &tools, "--setting-sources", ""]);
    if !opts.tools.is_empty() {
        // Explicit rather than left to defaults, so the tools reach no further than reading.
        args.extend([
            "--settings",
            NO_HOOKS,
            "--permission-mode",
            "default",
            "--permission-prompts",
            "none",
        ]);
    }
    args.extend(["--strict-mcp-config", "--disable-slash-commands"]);
    match &opts.system {
        System::Replace(system) => args.extend(["--system-prompt", system]),
        System::Append(system) => args.extend(["--append-system-prompt", system]),
    }
    let mut args: Vec<OsString> = args.into_iter().map(OsString::from).collect();
    for folder in &opts.folders {
        args.extend(["--add-dir".into(), folder.into()]);
    }
    args
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn strings(opts: &OneShot, schema: Option<&str>) -> Vec<String> {
        args(opts, schema)
            .into_iter()
            .map(|arg| arg.into_string().unwrap())
            .collect()
    }

    fn opts(system: System) -> OneShot {
        OneShot {
            model: None,
            effort: None,
            system,
            tools: Vec::new(),
            cwd: PathBuf::from(r"C:\scratch"),
            folders: Vec::new(),
            timeout: Duration::from_secs(30),
        }
    }

    fn exit(code: i32, stderr: &str) -> Exit {
        Exit {
            code: Some(code),
            stderr_tail: stderr.into(),
        }
    }

    #[test]
    fn a_reading_call_loads_no_settings_turns_hooks_off_and_asks_for_json() {
        let reading = OneShot {
            model: Some("opus".into()),
            effort: Some("high".into()),
            tools: ["Read", "Grep", "Glob"].map(String::from).to_vec(),
            folders: vec![PathBuf::from(r"C:\files")],
            ..opts(System::Append("Write an issue.".into()))
        };
        assert_eq!(
            strings(&reading, Some("{}")),
            [
                "-p",
                "--model",
                "opus",
                "--effort",
                "high",
                "--output-format",
                "stream-json",
                "--verbose",
                "--json-schema",
                "{}",
                "--no-session-persistence",
                "--tools",
                "Read,Grep,Glob",
                "--setting-sources",
                "",
                "--settings",
                r#"{"disableAllHooks":true}"#,
                "--permission-mode",
                "default",
                "--permission-prompts",
                "none",
                "--strict-mcp-config",
                "--disable-slash-commands",
                "--append-system-prompt",
                "Write an issue.",
                "--add-dir",
                r"C:\files",
            ]
        );
    }

    #[test]
    fn structured_output_is_the_answer() {
        let stdout = json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "result": "Done.",
            "structured_output": {"title": "Crash", "body": "It crashes.", "labels": []},
        })
        .to_string();
        assert_eq!(
            answer_of(&stdout, &exit(0, "")).unwrap(),
            json!({"title": "Crash", "body": "It crashes.", "labels": []})
        );
    }

    #[test]
    fn without_structured_output_the_result_text_is_read() {
        let stdout = json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "result": "Here it is:\n```json\n{\"title\": \"Crash\", \"body\": \"It {crashes}.\"}\n```",
        })
        .to_string();
        assert_eq!(
            answer_of(&stdout, &exit(0, "")).unwrap(),
            json!({"title": "Crash", "body": "It {crashes}."})
        );
    }

    #[test]
    fn the_last_result_line_counts() {
        let stdout = [
            json!({"type": "system", "subtype": "init", "apiKeySource": "none"}).to_string(),
            json!({"type": "result", "subtype": "success", "is_error": false, "result": "{\"title\": \"A\"}"}).to_string(),
            "a warning that is not JSON".into(),
        ]
        .join("\n");
        assert_eq!(
            answer_of(&stdout, &exit(0, "")).unwrap(),
            json!({"title": "A"})
        );
    }

    #[test]
    fn only_a_run_on_the_subscription_goes_on() {
        let init =
            |source: Value| json!({"type": "system", "subtype": "init", "apiKeySource": source});
        assert!(on_the_subscription(&init(json!("none"))).is_ok());
        let err = on_the_subscription(&init(json!("ANTHROPIC_API_KEY"))).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(
            err.to_string(),
            "Claude Code would use an API key (ANTHROPIC_API_KEY), not the subscription"
        );
        let err = on_the_subscription(&init(Value::Null)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn a_failed_run_answers_with_what_claude_code_said() {
        let stdout = json!({
            "type": "result",
            "subtype": "success",
            "is_error": true,
            "result": "Not logged in · Please run /login",
        })
        .to_string();
        let err = answer_of(&stdout, &exit(1, "")).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Claude Code said: Not logged in · Please run /login"
        );

        let stdout = json!({"type": "result", "subtype": "error_max_structured_output_retries", "is_error": false});
        let err = answer_of(&stdout.to_string(), &exit(0, "")).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Claude Code said: error_max_structured_output_retries"
        );
    }

    #[test]
    fn no_result_at_all_answers_with_stderr() {
        let err = answer_of("", &exit(2, "error: unknown option '--json-schema'")).unwrap_err();
        assert_eq!(
            err.to_string(),
            "claude -p exited with code Some(2): error: unknown option '--json-schema'"
        );
        let err = answer_of("{\"title\": \"A\"}", &exit(0, "")).unwrap_err();
        assert_eq!(err.to_string(), "Claude Code gave no result");
    }
}
