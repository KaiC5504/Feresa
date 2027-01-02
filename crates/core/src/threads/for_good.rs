//! Tells a server or a watcher, which never ends by itself, from a command the chat waits for.

use std::collections::HashMap;

use feresa_protocol::{BackgroundTask, Item, ItemBody, TaskKind};
use serde_json::Value;

use super::waits::{KEYS, Line, after_ssh_options, parts_of, ssh_flags};
use crate::commands::{Command, Shell, Word, is_shell, program};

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
const ENDS: [&str; 7] = [
    "build",
    "optimize",
    "--version",
    "-v",
    "--help",
    "-h",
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
const PACKAGES: [&str; 6] = ["npm", "pnpm", "yarn", "bun", "uv", "poetry"];
/// What tests, builds and the like are called by.
const FINISH: [&str; 17] = [
    "test",
    "tests",
    "e2e",
    "playwright",
    "cypress",
    "vitest",
    "jest",
    "pytest",
    "nextest",
    "build",
    "gradle",
    "gradlew",
    "check",
    "checks",
    "bench",
    "measure",
    "install",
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
    !finishes(&Line::new(line, Shell::Bash, HashMap::new()))
}

/// Whether the line names one of `FINISH`, as a program, a script or an argument.
fn finishes(line: &Line) -> bool {
    line.commands.iter().any(|command| {
        let (words, _) = line.unwrapped(without_keys(&command.words));
        let handed = line.handed(words, &command.input);
        if !handed.is_empty() {
            return handed.iter().any(finishes);
        }
        let Some((first, rest)) = words.split_first() else {
            return false;
        };
        let name = program(first);
        // PowerShell sets a variable.
        if NO_VERBS.contains(&name.as_str()) || first.text.starts_with('$') {
            return false;
        }
        let mut rest = rest;
        if PACKAGES.contains(&name.as_str())
            && let Some(at) = rest.iter().position(|it| it.text == "run")
        {
            rest = &rest[at + 1..];
        }
        let runs_script = RUNNERS.contains(&name.as_str())
            || PACKAGES.contains(&name.as_str())
            || is_shell(&name);
        let script = rest.iter().find(|it| !it.text.starts_with('-'));
        let script = script.filter(|_| runs_script).map(program);
        let is_given = |word: &Word| {
            let text = word.text.to_lowercase();
            let option = text.split('=').next().unwrap_or_default();
            let mut parts = option.trim_start_matches('-').split(':');
            parts.any(|it| FINISH.contains(&it))
        };
        is_finish(&name) || script.is_some_and(|it| is_finish(&it)) || rest.iter().any(is_given)
    })
}

fn is_finish(name: &str) -> bool {
    let mut parts = name.split(|c: char| !c.is_alphanumeric());
    parts.any(|it| FINISH.contains(&it))
}

fn runs_for_good(line: &str) -> bool {
    // A way to sleep: it ends with the command that reads from it.
    let line = line.replace("<(tail -f /dev/null)", "/dev/null");
    // Which shell it was for is not kept. Read as PowerShell, a line for Bash loses its `&` and
    // its `timeout`; the other way round only the loops are lost.
    let read = |shell| Line::new(&line, shell, HashMap::new());
    // PowerShell has no `<<`.
    is_endless(&read(Shell::Bash)) || !line.contains("<<") && loops_on(&read(Shell::PowerShell))
}

fn is_endless(line: &Line) -> bool {
    let commands = &line.commands;
    let waits = commands.iter().any(|it| first(&it.words) == "wait");
    let serves_on = commands.iter().enumerate().any(|(at, command)| {
        // The shell ends without the ones a `&` sends off.
        let goes_on = command.apart.is_none() || waits;
        let mut after = commands[at + 1..]
            .iter()
            .filter(|it| it.pipeline == command.pipeline);
        goes_on && !after.any(ends_its_pipeline) && serves(line, command)
    });
    serves_on || loops_on(line)
}

/// A loop without an end that nothing leaves.
fn loops_on(line: &Line) -> bool {
    let commands = &line.commands;
    let waits = commands.iter().any(|it| first(&it.words) == "wait");
    let mut all = 0..commands.len();
    let loops = match line.shell {
        Shell::Bash => all.any(|at| {
            // The shell sends a loop off by what stands behind its end.
            let end = end_of_loop(commands, at);
            let goes_on = commands[end].apart.is_none() || waits;
            let mut after = commands[end + 1..]
                .iter()
                .filter(|it| it.pipeline == commands[end].pipeline);
            goes_on
                && !after.any(ends_its_pipeline)
                && loops_in_bash(&commands[at], commands.get(at + 1))
        }),
        Shell::PowerShell => all.any(|at| loops_in_powershell(commands, at)),
    };
    loops && !is_left(&line.text)
}

/// What leaves it may stand in a script block or in a text, where no command shows it.
fn is_left(text: &str) -> bool {
    const LEAVES: [&str; 6] = ["break", "exit", "_exit", "return", "raise", "throw"];
    let mut parts = text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'));
    parts.any(|it| LEAVES.contains(&it))
}

fn is_loop(word: &Word) -> bool {
    matches!(word.text.as_str(), "while" | "until" | "for")
}

/// Where the `done` is of the loop that starts at `at`, or else the last command.
fn end_of_loop(commands: &[Command], at: usize) -> usize {
    let mut open = 0;
    let end = commands[at..].iter().position(|command| {
        let keys = command.words.len() - without_keys(&command.words).len();
        let keys = &command.words[..keys];
        open += keys.iter().filter(|it| is_loop(it)).count();
        let ends = keys.iter().filter(|it| it.text == "done").count();
        open = open.saturating_sub(ends);
        ends > 0 && open == 0
    });
    end.map_or(commands.len() - 1, |it| at + it)
}

fn loops_in_bash(command: &Command, next: Option<&Command>) -> bool {
    let words = &command.words;
    let keys = words.len() - without_keys(words).len();
    let Some(at) = words[..keys].iter().rposition(is_loop) else {
        return false;
    };
    let sum = command.sums.iter().find(|(before, _)| *before == at + 1);
    let sum = sum.map(|(_, sum)| sum.trim());
    if words[at].text == "for" {
        return sum.is_some_and(|sum| sum.split(';').nth(1).is_some_and(|it| it.trim().is_empty()));
    }
    // Else there is more that it asks.
    let is_all = next.is_some_and(|it| it.words.first().is_some_and(|it| it.text == "do"));
    let asks: Vec<&str> = words[at + 1..].iter().map(|it| it.text.as_str()).collect();
    is_all
        && match asks[..] {
            [] => words[at].text == "while" && sum == Some("1"),
            ["false"] => words[at].text == "until",
            ["true" | ":"] | ["sleep", ..] => words[at].text == "while",
            ["[", it, "]"] | ["[[", it, "]]"] => {
                words[at].text == "while" && matches!(it, "1" | "true")
            }
            _ => false,
        }
}

fn loops_in_powershell(commands: &[Command], at: usize) -> bool {
    let word = &commands[at].words[0];
    let name = word.text.to_lowercase();
    if word.quoted || !matches!(name.as_str(), "while" | "do" | "for") {
        return false;
    }
    let Some((asks, _)) = parts_of(commands, at) else {
        return false;
    };
    if name == "for" {
        return asks.is_empty();
    }
    let asks = commands[asks].iter().flat_map(|it| &it.words);
    let asks: Vec<String> = asks.map(|it| it.text.to_lowercase()).collect();
    matches!(&asks[..], [it] if it == "$true" || it == "1")
}

/// The same in what Python, Node and the like are given to run.
fn loops_in_script(script: &str) -> bool {
    let joined = script.split_whitespace().collect::<String>().to_lowercase();
    let endless = [
        "whiletrue:",
        "while1:",
        "while(true)",
        "while(1)",
        "for(;;)",
    ];
    endless.iter().any(|it| joined.contains(it)) && !is_left(script)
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
    let name = words.first().map(program).unwrap_or_default();
    if name == "ssh" {
        // `-n` is another option.
        let texts: Vec<&str> = words[1..].iter().map(|it| it.text.as_str()).collect();
        let options = &texts[..texts.len() - after_ssh_options(&texts).len()];
        let has = |flag: char| options.iter().any(|it| ssh_flags(it).contains(flag));
        return has('N') && !has('f');
    }
    let mut scripts = words.iter().map(|it| it.text.as_str());
    if !NO_VERBS.contains(&name.as_str())
        && (loops_in_script(&command.input) || scripts.any(loops_in_script))
    {
        return true;
    }
    let texts: Vec<String> = words.iter().map(|it| it.text.to_lowercase()).collect();
    let rest: Vec<&str> = texts.iter().skip(1).map(String::as_str).collect();
    is_server(&name, &rest)
}

fn is_server(name: &str, rest: &[&str]) -> bool {
    // A script or a module stands where a program would.
    let (name, is_script) = match name.rsplit_once('.') {
        Some((stem, "cmd" | "js" | "mjs" | "cjs" | "ts" | "py" | "ps1" | "sh" | "bat" | "rb")) => {
            (stem, true)
        }
        _ => (name, false),
    };
    // A watcher is given folders, a wait the number or the id of a thing.
    let names_one = rest.iter().any(|it| {
        it.contains(|c: char| c.is_ascii_digit()) && !it.contains(['/', '\\', '*', '.', '='])
    });
    let mut plain = rest.iter().copied().filter(|it| !it.starts_with('-'));
    let verb = plain.next().unwrap_or_default();
    let has = |option: &str| rest.contains(&option);
    // `testflight.py watch 123` waits for that one, and `run-tests.mjs server` tests the server.
    let ends = is_script
        && match (name, verb) {
            ("watch", _) | (_, "watch") => names_one,
            (_, "server") => is_finish(name),
            _ => false,
        };
    match name {
        name if NO_VERBS.contains(&name) => false,
        "sleep" => verb == "infinity" || verb == "inf",
        // With a process to go by, it ends when that one does.
        "tail" => follows(rest) && !rest.iter().any(|it| it.starts_with("--pid")),
        "journalctl" => follows(rest),
        "get-content" | "gc" => has("-wait"),
        "docker" | "podman" | "docker-compose" | "kubectl" if has("logs") => {
            let at = rest.iter().position(|it| *it == "logs").unwrap_or(0);
            follows(&rest[at..])
        }
        "nginx" if has("-t") => false,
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
            !ends && !rest.iter().any(|it| ENDS.contains(it))
        }
        name => !ends && (VERBS.contains(&verb) || PAIRS.contains(&(name, verb))),
    }
}

fn follows(rest: &[&str]) -> bool {
    rest.iter().any(|it| {
        let short = it.starts_with('-') && !it.starts_with("--");
        short && it.contains('f') || it.starts_with("--follow")
    })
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
            "while sleep 30; do git fetch; done",
            "while true; do for i in 1 2; do git fetch; done; sleep 5; done",
            "while [ 1 ]; do git fetch; sleep 60; done",
            "while :\ndo\n  git fetch\n  sleep 60\ndone",
            "for ((;;)); do git fetch; sleep 60; done",
            "ssh mac 'while true; do uptime; sleep 5; done'",
            "python - <<'EOF'\nwhile True:\n    poll()\nEOF",
            "ssh -NL 8080:localhost:8080 mac",
            "gunicorn -t 30 app:app",
            "node build.mjs watch",
            "node app.js server",
            "python watch.py",
            "python watch.py ./src",
            "node build.mjs watch src",
            "node build.mjs watch --port=3000",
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
            "timeout 1800 bash -c 'while true; do gh pr checks 5 && break; sleep 30; done'",
            "timeout 1800 bash -c 'while true; do gh pr checks 5; sleep 30; done'",
            "ssh mac 'while true; do test -f done && break; sleep 5; done'",
            "python - <<'EOF'\nwhile True:\n    if done():\n        break\n    time.sleep(5)\nEOF",
            "python - <<'EOF'\nwhile True:\n    if done():\n        sys.exit(0)\nEOF",
            "timeout 600 python - <<'EOF'\nwhile True:\n    poll()\nEOF",
            "while ($true) { if (Test-Path x) {break}; Start-Sleep 5 }",
            "while sleep 30; do gh pr checks 5 && break; done",
            "while true; do git fetch; sleep 5; done & npm test",
            "git commit -m 'while true; do it'",
            "while true; do for i in 1 2; do curl -s x; done; sleep 5; done | grep -m1 ready",
            "ssh -n mac make",
            "tail --pid=123 -f build.log",
            "docker compose -f dev.yml logs",
            "python scripts/testflight.py watch 0199-build",
            "node tools/ci/rust-tests.mjs server",
            "node tools/ci/rust-tests.mjs server --repeat",
            "python watch.py 100 > open.txt; cat open.txt",
            "for i in 1 2 3; do gh pr checks 5; read -t 1 < <(tail -f /dev/null); done",
            "cat > note.txt <<'EOF'\nwhile ($true) { Start-Sleep 5 }\nEOF",
        ];
        let wrong = lines.iter().filter(|it| runs_for_good(it));
        assert_eq!(wrong.collect::<Vec<_>>(), Vec::<&&str>::new());
    }

    #[test]
    fn what_tests_and_builds_listen_on_makes_them_no_server() {
        let servers = [
            "python app.py",
            "npm --prefix latest-site start",
            "cd D:/feresa-test && python app.py",
            "cd test && node app.js",
            "node build/app.js",
            "python app.py --checkpoint last",
            "NODE_ENV=test node app.js",
            "$env:NODE_ENV='test'; node app.js",
            "bash -c 'cd feresa-test && node app.js'",
            "test -f app.js && node app.js",
        ];
        let missed = servers.iter().filter(|it| !may_serve(it));
        assert_eq!(missed.collect::<Vec<_>>(), Vec::<&&str>::new());
        let end = [
            "cargo test -p feresa-core",
            "./gradlew assembleDebug",
            "npm run test:e2e",
            "npm run build-web",
            "npx playwright test",
            "npm --prefix apps/desktop run measure",
            "uv run pytest",
            "node --test",
            "node tools/ci/rust-tests.mjs core",
            "ssh mac 'cd app && npm test'",
        ];
        let wrong = end.iter().filter(|it| may_serve(it));
        assert_eq!(wrong.collect::<Vec<_>>(), Vec::<&&str>::new());
    }
}
