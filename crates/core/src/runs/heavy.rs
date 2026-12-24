//! Tells from its text whether a command would keep a PC busy.

use crate::commands::{Command, Shell, Word, is_shell, program, split};

/// Takes a command from the ones that may go to another device, as a comment in it.
pub(super) const STAYS: &str = "# stays here";

/// They run another program, which follows them.
const WRAPPERS: [&str; 14] = [
    "time", "nice", "nohup", "env", "exec", "command", "timeout", "do", "then", "else", "if",
    "while", "until", "!",
];
/// They only pass on, look for or say something, or work on what this PC has.
const LIGHT: [&str; 57] = [
    "cd",
    "echo",
    "printf",
    "cat",
    "head",
    "tail",
    "grep",
    "rg",
    "sed",
    "awk",
    "sort",
    "uniq",
    "wc",
    "ls",
    "find",
    "test",
    "[",
    "true",
    "false",
    "sleep",
    "export",
    "set",
    "source",
    "pwd",
    "mkdir",
    "tee",
    "date",
    "tr",
    "cut",
    "for",
    "done",
    "fi",
    "{",
    "}",
    "rm",
    "cp",
    "mv",
    "git",
    "gh",
    "ssh",
    "scp",
    "curl",
    "docker",
    "adb",
    "start",
    "taskkill",
    "select-object",
    "select-string",
    "where-object",
    "foreach-object",
    "out-string",
    "write-host",
    "write-output",
    "set-location",
    "get-content",
    "tee-object",
    "feresa-core",
];
/// Options of the package managers and Cargo that have their value behind them.
const VALUED: [&str; 12] = [
    "--prefix",
    "-c",
    "--dir",
    "--cwd",
    "--filter",
    "-f",
    "-w",
    "--workspace",
    "--manifest-path",
    "--config",
    "--color",
    "-z",
];
const SCRIPTS: [&str; 11] = [
    "test",
    "tests",
    "build",
    "check",
    "lint",
    "typecheck",
    "tsc",
    "e2e",
    "bench",
    "compile",
    "ci",
];

/// Which command of the line, as `split` gives them, is a build, a test or a check, or one of those
/// `learned` to be heavy.
pub(super) fn heavy_part(line: &str, shell: Shell, learned: &[String]) -> Option<usize> {
    let is_heavy = |words: &Vec<Word>| {
        known(words) || !learned.is_empty() && key(words).is_some_and(|it| learned.contains(&it))
    };
    let mut commands = split(line, shell).into_iter();
    commands.position(|command| run_by(command).iter().any(is_heavy))
}

/// What to know a line by that turned out heavy. `None` for one that is known anyway, or in which
/// more than one part could be what was.
pub(super) fn to_learn(line: &str, shell: Shell) -> Option<String> {
    let parts = parts(line, shell);
    if parts.iter().any(|words| known(words)) {
        return None;
    }
    let mut own = parts.iter().filter(|words| !is_light(words));
    let only = own.next()?;
    own.next().is_none().then(|| key(only)).flatten()
}

/// The line's commands without what is in front of the program each one runs.
fn parts(line: &str, shell: Shell) -> Vec<Vec<Word>> {
    split(line, shell).into_iter().flat_map(run_by).collect()
}

fn run_by(command: Command) -> Vec<Vec<Word>> {
    let words = unwrapped(command.words);
    match inner(&words) {
        Some((line, shell)) => parts(&line, shell),
        None if words.is_empty() => Vec::new(),
        None => vec![words],
    }
}

fn unwrapped(mut words: Vec<Word>) -> Vec<Word> {
    let mut wrapped = false;
    loop {
        let Some(first) = words.first() else {
            return words;
        };
        let sets = first.text.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
        // `timeout 60 x`, `nice -n 5 x`
        let to_wrapper = first.text.starts_with('-')
            || first.text.starts_with(|c: char| c.is_ascii_digit())
                && first.text.chars().all(|c| c.is_ascii_alphanumeric());
        if WRAPPERS.contains(&program(first).as_str()) {
            wrapped = true;
        } else if !sets && !(wrapped && to_wrapper) {
            return words;
        }
        words.remove(0);
    }
}

/// The line a shell is given to run, as in `bash -c '…'`.
fn inner(words: &[Word]) -> Option<(String, Shell)> {
    let name = program(words.first()?);
    if !is_shell(&name) {
        return None;
    }
    let powershell = matches!(name.as_str(), "pwsh" | "powershell");
    let gives = |word: &Word| {
        let option = word.text.to_lowercase();
        matches!(
            option.as_str(),
            "-c" | "-lc" | "/c" | "//c" | "-command" | "/d/c"
        )
    };
    let at = words.iter().position(gives)?;
    let rest: Vec<&str> = words[at + 1..].iter().map(|it| it.text.as_str()).collect();
    let shell = if powershell {
        Shell::PowerShell
    } else {
        Shell::Bash
    };
    Some((rest.join(" "), shell))
}

fn is_light(words: &[Word]) -> bool {
    let sets = |word: &Word| word.text.starts_with('$');
    let first = words.first();
    first.is_none_or(|it| sets(it) || LIGHT.contains(&program(it).as_str()))
}

/// The arguments that are neither an option nor one's value.
fn plain(words: &[Word]) -> Vec<String> {
    let mut plain = Vec::new();
    let mut words = words.iter();
    while let Some(word) = words.next() {
        let text = word.text.to_lowercase();
        if VALUED.contains(&text.as_str()) {
            words.next();
        } else if !text.starts_with(['-', '+']) {
            plain.push(text);
        }
    }
    plain
}

fn known(words: &[Word]) -> bool {
    let Some((first, rest)) = words.split_first() else {
        return false;
    };
    let name = program(first);
    let asks = |it: &Word| matches!(it.text.as_str(), "--help" | "--version" | "-h" | "-V");
    if rest.iter().any(asks) {
        return false;
    }
    let args = plain(rest);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let first_is = |names: &[&str]| args.first().is_some_and(|it| names.contains(it));
    match name.as_str() {
        "cargo" => first_is(&[
            "build", "b", "test", "t", "check", "c", "clippy", "bench", "doc", "nextest", "miri",
        ]),
        "npm" | "pnpm" | "yarn" | "bun" => match *args.as_slice() {
            ["run" | "run-script", script, ..] => is_script(script),
            ["exec" | "dlx" | "x", ref tool @ ..] => is_tool(tool),
            ["t" | "tst", ..] => true,
            // Fills this PC's own `node_modules`.
            ["ci", ..] => false,
            [script, ..] => is_script(script) || is_tool(&args),
            [] => false,
        },
        "npx" | "bunx" => is_tool(&args),
        "python" | "python3" | "py" => {
            let module = rest.iter().position(|it| it.text == "-m");
            let module = module.and_then(|at| rest.get(at + 1));
            module.is_some_and(|it| {
                matches!(
                    it.text.as_str(),
                    "pytest" | "tox" | "nox" | "unittest" | "build"
                )
            })
        }
        "uv" | "poetry" | "pdm" | "hatch" => {
            let run = rest.iter().position(|it| it.text == "run");
            run.is_some_and(|at| known(&rest[at + 1..]))
        }
        "go" => first_is(&["build", "test", "vet"]),
        "dotnet" => first_is(&["build", "test", "publish", "pack"]),
        "swift" | "zig" | "cabal" | "stack" | "mix" => first_is(&["build", "test", "compile"]),
        "flutter" | "dart" => first_is(&["build", "test", "analyze", "compile"]),
        "cmake" => rest.iter().any(|it| it.text == "--build"),
        "pytest" | "tox" | "nox" | "make" | "gmake" | "mingw32-make" | "nmake" | "ninja"
        | "ctest" | "bazel" | "msbuild" | "mvn" | "mvnw" | "mvnw.cmd" | "gradle" | "gradlew"
        | "gradlew.bat" | "ant" | "sbt" | "scons" | "rspec" | "phpunit" => true,
        tool => is_tool(&[&[tool], args.as_slice()].concat()),
    }
}

fn is_script(name: &str) -> bool {
    name.split([':', '-', '_', '.'])
        .any(|part| SCRIPTS.contains(&part))
}

fn is_tool(words: &[&str]) -> bool {
    match words {
        [_, "install", ..] => false,
        [
            "vitest" | "jest" | "mocha" | "ava" | "playwright" | "cypress" | "tsc" | "vue-tsc"
            | "tsup" | "rollup" | "webpack" | "eslint" | "turbo" | "nx",
            ..,
        ] => true,
        ["vite" | "next" | "nuxt" | "astro", rest @ ..] => rest.contains(&"build"),
        _ => false,
    }
}

/// The program and what it runs, the same from every folder: `node rust-tests.mjs`.
fn key(words: &[Word]) -> Option<String> {
    let (first, rest) = words.split_first()?;
    if is_light(words) || first.open {
        return None;
    }
    // Code in the line itself, which is another one each time.
    let is_code = |it: &Word| matches!(it.text.as_str(), "-" | "-e" | "-c" | "--eval" | "-p");
    let runs_code = matches!(
        program(first).as_str(),
        "node" | "python" | "python3" | "py" | "ruby" | "perl" | "deno" | "bun"
    );
    if runs_code && rest.iter().any(is_code) {
        return None;
    }
    let mut key = program(first);
    if matches!(key.as_str(), "pwsh" | "powershell") {
        let file = |it: &Word| it.text.eq_ignore_ascii_case("-file");
        let script = rest.get(rest.iter().position(file)? + 1)?;
        return (!script.open).then(|| program(script));
    }
    let is_run = |it: &Word| matches!(it.text.as_str(), "run" | "exec");
    let mut args = rest.iter().filter(|it| !it.text.starts_with('-'));
    for arg in args.by_ref() {
        if arg.open {
            return None;
        }
        key = format!("{key} {}", program(arg));
        if !is_run(arg) {
            break;
        }
    }
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heavy(line: &str) -> bool {
        heavy_part(line, Shell::Bash, &[]).is_some()
    }

    #[test]
    fn builds_tests_and_checks_are_heavy() {
        for line in [
            "cargo test -p feresa-core --test runs 2>&1 | tail -20",
            "cd D:/a/b && cargo +nightly --color never clippy --all-targets",
            "RUST_LOG=debug timeout 600 cargo build",
            "nice -n 10 make -j4",
            "for i in 1 2 3; do cargo nextest run; done",
            "npm test",
            "npm --prefix apps/desktop run test:unit -- --run",
            "pnpm --filter app build",
            "npx vitest run src/a.test.ts",
            "npx --yes tsc --noEmit",
            "python -m pytest tests",
            "uv run pytest -q",
            "./gradlew assembleDebug",
            "cmake --build out",
            "bash -c 'cd a && go test ./...'",
            "echo $(cargo check 2>&1 | wc -l)",
        ] {
            assert!(heavy(line), "{line}");
        }
        let line = r"$env:CI = 1; & 'C:\x\cargo.exe' test | Select-Object -Last 5";
        assert_eq!(heavy_part(line, Shell::PowerShell, &[]), Some(1));
    }

    #[test]
    fn others_are_not() {
        for line in [
            "git commit -m 'cargo test passes'",
            "grep -rn 'npm test' .",
            "cargo fmt --all",
            "cargo --version",
            "cargo test --help",
            "cargo run",
            "npm ci",
            "npm run dev",
            "npx playwright install chromium",
            "npx vite --port 3000",
            "ssh mac 'cargo build'",
            "D:/x/feresa-core.exe on Laptop -- 'cargo test'",
            "python tool.py",
            "",
        ] {
            assert!(!heavy(line), "{line}");
        }
    }

    #[test]
    fn a_command_that_was_heavy_is_known_again_however_it_is_written() {
        let learn = |line: &str| to_learn(line, Shell::Bash);
        let learned = learn("cd a && node tools/ci/rust-tests.mjs crates 2>&1 | tail -5").unwrap();
        assert_eq!(learned, "node rust-tests.mjs");
        let again =
            |line: &str| heavy_part(line, Shell::Bash, std::slice::from_ref(&learned)).is_some();
        assert!(again("node D:/w/tools/ci/rust-tests.mjs core; echo $?"));
        assert!(!again("node tools/ci/waits.mjs"));
        assert!(!again("cat tools/ci/rust-tests.mjs"));

        assert_eq!(learn("./render.sh all").as_deref(), Some("render.sh all"));
        assert_eq!(learn("npm run measure").as_deref(), Some("npm run measure"));
        let script = "pwsh -NoProfile -ExecutionPolicy Bypass -File tools/update.ps1 -AfterCI";
        assert_eq!(learn(script).as_deref(), Some("update.ps1"));
        for line in [
            "pwsh -ExecutionPolicy Bypass",
            "cargo test",
            "node a.mjs && node b.mjs",
            "node -e 'while (true) {}'",
            "python - <<'EOF'\nwork()\nEOF",
            "node $SCRIPT",
            "find / -name x",
            "git gc",
        ] {
            assert_eq!(learn(line), None, "{line}");
        }
    }
}
