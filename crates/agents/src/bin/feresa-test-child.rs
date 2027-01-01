//! The child program the process tests run in place of a real agent; its first argument picks
//! what it does.

#![expect(
    clippy::disallowed_methods,
    reason = "a program of its own, with no engine in it"
)]
#![expect(
    clippy::zombie_processes,
    reason = "a copy outlives this program on purpose; the test ends the tree"
)]

use std::io::{self, BufRead, Write};
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use windows_sys::Win32::System::Console::{
    CONSOLE_SCREEN_BUFFER_INFO, GetConsoleScreenBufferInfo, GetStdHandle, STD_OUTPUT_HANDLE,
};

const AN_HOUR: Duration = Duration::from_secs(3600);
/// The draft the `mcp` mode says it made.
const DRAFT_ID: &str = "d-fake01";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let number = || {
        args.get(1)
            .and_then(|n| n.parse::<usize>().ok())
            .expect("this mode takes a number")
    };
    match args.first().map(String::as_str).unwrap_or_default() {
        "echo" => echo(),
        "console" => console(),
        "env" => {
            for (name, value) in std::env::vars_os() {
                println!("{}={}", name.to_string_lossy(), value.to_string_lossy());
            }
        }
        "cwd" => println!(
            "{}",
            std::env::current_dir().expect("working folder").display()
        ),
        "tree" => {
            tree(number());
            echo();
        }
        "sleep" => std::thread::sleep(AN_HOUR),
        // Started by the driver tests in place of claude: a CLI that never reads its input.
        "--output-format" => std::thread::sleep(AN_HOUR),
        "orphan" => {
            leave_a_copy("sleep", Stdio::inherit());
            println!("left a copy holding stdout");
            print!("and a line it did not end");
            io::stdout().flush().expect("flush stdout");
            eprintln!("and stderr");
        }
        "orphan-noise" => {
            let copy = leave_a_copy("noise", Stdio::piped());
            let mut said = io::BufReader::new(copy.stdout.expect("piped"));
            said.read_line(&mut String::new()).expect("the copy writes");
        }
        "noise" => {
            let noise = [b'n'; 4096];
            io::stderr().write_all(&noise).expect("write stderr");
            println!("noisy");
            while io::stderr().write_all(&noise).is_ok() {}
        }
        "long" => {
            let mut out = io::stdout().lock();
            out.write_all(&vec![b'x'; number()]).expect("write stdout");
            out.write_all(b"\n").expect("write stdout");
            out.flush().expect("flush stdout");
        }
        "stderr" => {
            io::stderr()
                .write_all(&vec![b'e'; number()])
                .expect("write stderr");
            return ExitCode::from(3);
        }
        "ignore-eof" => {
            io::copy(&mut io::stdin(), &mut io::sink()).expect("read stdin");
            std::thread::sleep(AN_HOUR);
        }
        // Started by the one-shot tests in place of `claude -p`: says what it was given, as the
        // result of a run on the subscription.
        "-p" => {
            let mut prompt = String::new();
            io::Read::read_to_string(&mut io::stdin(), &mut prompt).expect("read stdin");
            let init = |source: &str| {
                println!(
                    "{}",
                    json!({"type": "system", "subtype": "init", "apiKeySource": source})
                );
            };
            match prompt.trim() {
                "never answer" => std::thread::sleep(AN_HOUR),
                "fail" => {
                    eprintln!("not logged in");
                    return ExitCode::from(1);
                }
                "answer with no init" => {
                    println!(r#"{{"type":"result","subtype":"success","structured_output":{{}}}}"#);
                    return ExitCode::SUCCESS;
                }
                "bill an api key" => {
                    init("ANTHROPIC_API_KEY");
                    std::thread::sleep(AN_HOUR);
                }
                "use a tool" => {
                    init("none");
                    let call = json!({"type": "tool_use", "name": "Bash", "input": {}});
                    println!(
                        "{}",
                        json!({"type": "assistant", "message": {"content": [call]}})
                    );
                    std::thread::sleep(AN_HOUR);
                }
                "start a program" => {
                    init("none");
                    let own = std::env::current_exe().expect("own path");
                    let started = Command::new(own).arg("version").output();
                    let said = format!("started: {}", started.is_ok_and(|it| it.status.success()));
                    println!(
                        "{}",
                        json!({"type": "result", "subtype": "success", "result": said})
                    );
                    return ExitCode::SUCCESS;
                }
                _ => {}
            }
            init("none");
            let mut said: String = args[1..].iter().map(|arg| format!("arg {arg}\n")).collect();
            for name in [
                "CLAUDE_CODE_DISABLE_TERMINAL_TITLE",
                "CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION",
            ] {
                if let Ok(value) = std::env::var(name) {
                    said.push_str(&format!("env {name}={value}\n"));
                }
            }
            said.push_str(&format!("stdin {prompt}"));
            println!(
                "{}",
                json!({"type": "result", "subtype": "success", "is_error": false, "result": said})
            );
        }
        // find_claude asks any program for `--version`, this one included.
        "version" | "--version" => println!("9.9.9 (Claude Code)"),
        // Started by the fake claude in place of Feresa's MCP server.
        "mcp" => mcp(),
        other => {
            eprintln!("unknown mode {other:?}");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}

fn leave_a_copy(mode: &str, stdout: Stdio) -> Child {
    Command::new(std::env::current_exe().expect("own path"))
        .arg(mode)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start a copy of itself")
}

fn echo() {
    let mut input = io::stdin().lock();
    let mut out = io::stdout().lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line).expect("read stdin") == 0 {
            return;
        }
        if !line.ends_with(b"\n") {
            line.push(b'\n');
        }
        out.write_all(&line).expect("write stdout");
        out.flush().expect("flush stdout");
    }
}

/// On a console: says `ready`, answers `size` with the window's size and echoes other lines.
fn console() {
    println!("ready");
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { return };
        if line == "size" {
            let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
            // SAFETY: `info` is the struct the call fills; the std handle is the console's.
            unsafe { GetConsoleScreenBufferInfo(GetStdHandle(STD_OUTPUT_HANDLE), &mut info) };
            let window = info.srWindow;
            println!(
                "size={}x{}",
                window.Right - window.Left + 1,
                window.Bottom - window.Top + 1
            );
        } else {
            println!("echo={line}");
        }
    }
}

/// Answers `initialize`, a `draft_issue` call with a title, a `propose_issue_batch` call with
/// issues and a `finish_session` call with a summary as Feresa would; any other request gets a tool error.
fn mcp() {
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { return };
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = message.get("id") else {
            continue;
        };
        let params = &message["params"];
        let result = match message["method"].as_str() {
            Some("initialize") => json!({
                "protocolVersion": params["protocolVersion"],
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "feresa", "version": "0"},
            }),
            Some("tools/call")
                if params["name"] == "draft_issue" && params["arguments"]["title"].is_string() =>
            {
                let text = feresa_protocol::draft_result_text(DRAFT_ID);
                json!({"content": [{"type": "text", "text": text}], "isError": false})
            }
            Some("tools/call")
                if params["name"] == "propose_issue_batch"
                    && params["arguments"]["issues"].is_array() =>
            {
                json!({"content": [{"type": "text", "text": "Shown."}], "isError": false})
            }
            Some("tools/call")
                if params["name"] == "finish_session"
                    && ["completed", "how_to_test"]
                        .iter()
                        .all(|given| params["arguments"][given].is_array()) =>
            {
                let report = feresa_protocol::FinishReport {
                    safe: true,
                    later: false,
                    left: Vec::new(),
                    facts: vec!["Nothing is still running".into()],
                    still_here: Vec::new(),
                };
                json!({"content": [{"type": "text", "text": report.text()}], "isError": false})
            }
            _ => json!({"content": [{"type": "text", "text": "unexpected"}], "isError": true}),
        };
        let reply = json!({"jsonrpc": "2.0", "id": id, "result": result});
        writeln!(out, "{reply}").expect("write stdout");
        out.flush().expect("flush stdout");
    }
}

fn tree(copies: usize) {
    let me = std::env::current_exe().expect("own path");
    for _ in 0..copies {
        // No creation flags: the copies share this program's hidden console. A console of
        // their own would put a conhost.exe for each into the tree as well.
        #[expect(
            clippy::zombie_processes,
            reason = "the copies run until the test ends the tree; Windows has no zombies"
        )]
        let copy = Command::new(&me)
            .arg("sleep")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start a copy of itself");
        println!("{}", copy.id());
    }
}
