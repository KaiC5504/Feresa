//! Tells a server or a watcher, which never ends by itself, from a command the chat waits for.

use std::collections::HashMap;

use feresa_protocol::{BackgroundTask, Item, ItemBody, TaskKind};
use serde_json::Value;

use super::waits::{KEYS, Line};
use crate::commands::{Command, Shell, Word, program};

/// Programs that do nothing else, unless asked for one of `ENDS`.
const SERVERS: [&str; 28] = [
    "vite",
    "webpack-dev-server",
    "http-server",
    "live-server",
    "json-server",
    "browser-sync",
    "http.server",
    "nodemon",
    "uvicorn",
    "gunicorn",
    "hypercorn",
    "daphne",
    "waitress-serve",
    "redis-server",
    "mongod",
    "mysqld",
    "postgres",
    "nginx",
    "caddy",
    "ngrok",
    "cloudflared",
    "watchexec",
    "watchman",
    "start-storybook",
    "tensorboard",
    "jupyter-lab",
    "jupyter-notebook",
    "serve",
];
const ENDS: [&str; 8] = [
    "build",
    "optimize",
    "--version",
    "-v",
    "--help",
    "-h",
    "-t",
    "validate",
];
/// What starts a server or a watcher in any program that has it.
const VERBS: [&str; 16] = [
    "dev",
    "develop",
    "serve",
    "watch",
    "runserver",
    "storybook",
    "port-forward",
    "logcat",
    "phx.server",
    "bootrun",
    "spring-boot:run",
    "emulators:start",
    "start-dev",
    "dev-server",
    "devserver",
    "server",
];
/// And in these alone.
const PAIRS: [(&str, &str); 22] = [
    ("next", "start"),
    ("nuxt", "start"),
    ("expo", "start"),
    ("react-native", "start"),
    ("remix", "start"),
    ("gatsby", "start"),
    ("vite", "preview"),
    ("nuxt", "preview"),
    ("astro", "preview"),
    ("electron-vite", "preview"),
    ("flask", "run"),
    ("fastapi", "run"),
    ("streamlit", "run"),
    ("flutter", "run"),
    ("rails", "s"),
    ("jupyter", "lab"),
    ("jupyter", "notebook"),
    ("kubectl", "proxy"),
    ("ollama", "run"),
    ("docker", "events"),
    ("celery", "worker"),
    ("make", "start"),
];
const SCRIPTS: [&str; 6] = ["dev", "start", "serve", "watch", "preview", "storybook"];
/// They run the program that follows them and their options.
const RUNNERS: [&str; 11] = [
    "npx", "bunx", "pnpx", "uvx", "tsx", "ts-node", "node", "python", "python3", "py", "ruby",
];
/// They take their verb for a file, a branch or the like.
const NO_VERBS: [&str; 20] = [
    "gh", "git", "ls", "cat", "echo", "printf", "cd", "mkdir", "rm", "cp", "mv", "touch", "grep",
    "rg", "find", "curl", "wget", "kill", "wait", "test",
];

/// Whether what runs is there for as long as the chat is, so that nothing waits for its end.
/// `of` is the call that started it, when the chat still has it.
pub(super) fn is_for_good(task: &BackgroundTask, of: Option<&Item>) -> bool {
    match task.kind {
        TaskKind::Monitor => input(of).is_some_and(|input| input["persistent"] == true),
        TaskKind::Command => command(task, of).is_some_and(runs_for_good),
        TaskKind::Agent | TaskKind::Workflow | TaskKind::Other => false,
    }
}

fn input(of: Option<&Item>) -> Option<&Value> {
    match &of?.body {
        ItemBody::ToolStep(step) => Some(&step.input),
        _ => None,
    }
}

/// A task keeps only the start of a long one.
fn command<'a>(task: &'a BackgroundTask, of: Option<&'a Item>) -> Option<&'a str> {
    let whole = input(of).and_then(|input| input["command"].as_str());
    whole.or(task.detail.as_deref())
}

/// Whether a command that keeps a port open may be a server.
pub(super) fn may_be_server(task: &BackgroundTask, of: Option<&Item>) -> bool {
    command(task, of).is_none_or(may_serve)
}

/// Tests and builds have servers of their own, for as long as they take.
fn may_serve(line: &str) -> bool {
    let line = line.to_lowercase();
    let ends = [
        "test",
        "e2e",
        "playwright",
        "cypress",
        "build",
        "gradle",
        "check",
        "bench",
        "install",
    ];
    !ends.iter().any(|it| line.contains(it))
}

fn runs_for_good(line: &str) -> bool {
    // Which shell it was for is not kept. Read as PowerShell, a line for Bash loses its `&` and
    // its `timeout`; the other way round nothing that counts here is lost.
    is_endless(&Line::new(line, Shell::Bash, HashMap::new())) || loops_on(line)
}

fn is_endless(line: &Line) -> bool {
    let commands = &line.commands;
    let waits = commands.iter().any(|it| first(&it.words) == "wait");
    commands.iter().enumerate().any(|(at, command)| {
        // The shell ends without the ones a `&` sends off.
        let goes_on = command.apart.is_none() || waits;
        let mut after = commands[at + 1..]
            .iter()
            .filter(|it| it.pipeline == command.pipeline);
        goes_on && !after.any(ends_its_pipeline) && serves(line, command)
    })
}

/// A loop without an end that nothing leaves.
fn loops_on(line: &str) -> bool {
    let joined = line.split_whitespace().collect::<String>().to_lowercase();
    let endless = [
        "whiletrue",
        "while:",
        "untilfalse",
        "for((;;))",
        "while($true)",
        "while(1)",
        "for(;;)",
    ];
    let commands = crate::commands::split(line, Shell::Bash);
    let leaves = |it: &Command| {
        let first = without_keys(&it.words).first();
        first.is_some_and(|it| ["break", "exit", "return"].contains(&it.text.as_str()))
    };
    endless.iter().any(|it| joined.contains(it)) && !commands.iter().any(leaves)
}

fn without_keys(mut words: &[Word]) -> &[Word] {
    while let Some(word) = words.first()
        && !word.quoted
        && KEYS.contains(&word.text.as_str())
    {
        words = &words[1..];
    }
    words
}

fn first(words: &[Word]) -> String {
    without_keys(words).first().map(program).unwrap_or_default()
}

/// One that stops reading ends the one that writes to it.
fn ends_its_pipeline(command: &Command) -> bool {
    let mut options = command.words.iter().map(|it| it.text.to_lowercase());
    match first(&command.words).as_str() {
        "head" => true,
        "grep" | "rg" => options.any(|it| {
            let short = it.starts_with('-') && !it.starts_with("--");
            short && it.contains(['m', 'q']) || it.starts_with("--max-count") || it == "--quiet"
        }),
        "select-object" | "select" => options.any(|it| it == "-first"),
        _ => false,
    }
}

fn serves(line: &Line, command: &Command) -> bool {
    let (words, most) = line.unwrapped(without_keys(&command.words));
    if most.is_finite() {
        return false;
    }
    if line.handed(words, &command.input).iter().any(is_endless) {
        return true;
    }
    let texts: Vec<String> = words.iter().map(|it| it.text.to_lowercase()).collect();
    let name = words.first().map(program).unwrap_or_default();
    let rest: Vec<&str> = texts.iter().skip(1).map(String::as_str).collect();
    is_server(&name, &rest)
}

fn is_server(name: &str, rest: &[&str]) -> bool {
    // A script or a module stands where a program would.
    let name = name.rsplit_once('.').map_or(name, |(stem, end)| match end {
        "cmd" | "js" | "mjs" | "cjs" | "ts" | "py" | "ps1" | "sh" | "bat" | "rb" => stem,
        _ => name,
    });
    let mut plain = rest.iter().copied().filter(|it| !it.starts_with('-'));
    let verb = plain.next().unwrap_or_default();
    let has = |option: &str| rest.contains(&option);
    let follows = || {
        let short = |it: &&str| it.starts_with('-') && !it.starts_with("--") && it.contains('f');
        rest.iter().any(short) || rest.iter().any(|it| it.starts_with("--follow"))
    };
    match name {
        name if NO_VERBS.contains(&name) => false,
        "sleep" => verb == "infinity" || verb == "inf",
        "tail" | "journalctl" => follows(),
        "get-content" | "gc" => has("-wait"),
        "ssh" => has("-n") && !has("-f"),
        "docker" | "podman" | "docker-compose" | "kubectl" if rest.contains(&"logs") => follows(),
        "docker" | "podman" if verb == "compose" => plain.next() == Some("up") && !has("-d"),
        "docker-compose" => verb == "up" && !has("-d"),
        "php" => has("-s") || rest.contains(&"serve"),
        "tsc" | "rollup" | "sass" | "tailwindcss" if has("-w") => true,
        "npm" | "pnpm" | "yarn" | "bun" | "deno" => script(rest),
        "cargo" if verb == "tauri" => runs(rest),
        "uv" | "poetry" | "pipx" | "pipenv" if verb == "run" => {
            let at = rest.iter().position(|it| *it == "run").unwrap_or(0);
            runs(&rest[at + 1..])
        }
        name if watches(rest) => name != "gh",
        name if RUNNERS.contains(&name) => runs(rest),
        name if SERVERS.contains(&name) || VERBS.contains(&name) => {
            !rest.iter().any(|it| ENDS.contains(it))
        }
        name => VERBS.contains(&verb) || PAIRS.contains(&(name, verb)),
    }
}

fn watches(rest: &[&str]) -> bool {
    let watch = |it: &&str| matches!(*it, "--watch" | "--watchall" | "--watch=true");
    rest.iter().any(watch)
}

/// What `npx`, `python` and the like run.
fn runs(rest: &[&str]) -> bool {
    let at = rest.iter().position(|it| !it.starts_with('-'));
    at.is_some_and(|at| {
        let name = rest[at].rsplit(['/', '\\']).next().unwrap_or_default();
        is_server(name, &rest[at + 1..])
    }) || watches(rest)
}

/// Whether `npm run dev` and the like start one.
fn script(rest: &[&str]) -> bool {
    const VALUED: [&str; 7] = [
        "-c",
        "--prefix",
        "--cwd",
        "--dir",
        "--filter",
        "--workspace",
        "-w",
    ];
    let mut at = 0;
    while let Some(option) = rest.get(at).filter(|it| it.starts_with('-')) {
        at += 1 + usize::from(VALUED.contains(option));
    }
    let given = rest.get(at + 1..).unwrap_or_default();
    match rest.get(at).copied().unwrap_or_default() {
        "run" | "run-script" | "task" => script(given),
        "exec" | "x" | "dlx" => runs(given),
        "install" | "i" | "ci" | "add" | "remove" => false,
        name => {
            let mut parts = name.split(':');
            let first = parts.next().unwrap_or_default();
            SCRIPTS.contains(&first) || parts.next_back() == Some("watch") || watches(given)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_or_a_watcher_never_ends() {
        let lines = [
            "npm run dev",
            "cd apps/desktop && npm run dev -- --port 5180",
            "npm --prefix apps/desktop run dev",
            "npm start 2>&1 | tee dev.log",
            "pnpm --filter web dev",
            "yarn dev:web",
            "npx vite --host",
            "npx --yes serve dist -l 4000",
            "PORT=3000 nohup node server.js",
            "python -m http.server 8000",
            "python manage.py runserver",
            "uv run uvicorn app:app --reload",
            "cargo watch -x check",
            "cargo tauri dev",
            "npx tsc --noEmit --watch",
            "npm run test:watch",
            "docker compose up",
            "docker compose logs -f web",
            "tail -n 5 -f server.log | grep --line-buffered ERROR",
            "ssh mac 'tail -F build.log'",
            "ssh -N -L 8080:localhost:8080 mac",
            "bash -c 'npm run dev'",
            "npm run dev & npm run api & wait",
            "while true; do git fetch; sleep 60; done",
            "while ($true) { Get-Process node; Start-Sleep 5 }",
            "Get-Content app.log -Wait",
            "Set-Location web; npm run dev",
            "sleep infinity",
        ];
        let missed = lines.iter().filter(|it| !runs_for_good(it));
        assert_eq!(missed.collect::<Vec<_>>(), Vec::<&&str>::new());
    }

    #[test]
    fn a_command_that_ends_is_waited_for() {
        let lines = [
            "cargo test -p feresa-core --test threads",
            "cargo build -p server",
            "cargo install serve",
            "cargo tauri build",
            "npm run build",
            "npm test",
            "npm install serve",
            "npx vite build",
            "npx playwright test",
            "gh pr checks 12 --watch",
            "gh run watch 123 --exit-status",
            "sleep 300; gh run list",
            "until gh pr view 5 --json state | grep -q MERGED; do sleep 30; done",
            "while true; do curl -s x && break; sleep 5; done",
            "while true; do if grep -q x f; then exit 0; fi; sleep 5; done",
            "tail -f build.log | grep -m1 Finished",
            "timeout 60 npm run dev",
            "npm run dev & sleep 5; curl localhost:5173",
            "docker compose up -d",
            "docker compose build",
            "python scripts/mac.py sim new chat",
            "node tools/ci/rust-tests.mjs core",
            "git switch dev",
            "git log --follow file",
            "ssh mac 'xcodebuild build'",
            "powershell -File tools/ci/wait.ps1",
            "python train.py",
        ];
        let wrong = lines.iter().filter(|it| runs_for_good(it));
        assert_eq!(wrong.collect::<Vec<_>>(), Vec::<&&str>::new());
    }

    #[test]
    fn what_tests_and_builds_listen_on_makes_them_no_server() {
        assert!(may_serve("python app.py"));
        assert!(!may_serve("cargo test -p feresa-core"));
        assert!(!may_serve("./gradlew assembleDebug"));
    }
}
