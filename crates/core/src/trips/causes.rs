//! Reads from what a command printed whether it failed for a cause that can be fixed once.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use feresa_protocol::TripKind;

use crate::commands::{self, Shell, Word};

const MAX_NAME: usize = 40;
const MAX_PATH: usize = 160;
/// How far below the session's folder its own Python modules are looked for, and in how many places.
const MODULE_DEPTH: usize = 3;
const MODULE_FOLDERS: usize = 500;

/// They run the rest of the line on another machine, where nothing can be fixed from here.
const ELSEWHERE: [&str; 7] = [
    "ssh",
    "plink",
    "wsl",
    "docker",
    "podman",
    "adb",
    "feresa-core",
];
/// They print what is in a file, such as the log of a failure that was counted as it happened.
const READERS: &[&str] = &[
    "cat",
    "head",
    "tail",
    "grep",
    "rg",
    "sed",
    "awk",
    "less",
    "cut",
    "sort",
    "uniq",
    "wc",
    "tr",
    "jq",
    "echo",
    "printf",
    "sleep",
    "cd",
    "ls",
    "git",
    "gh",
    "type",
    "find",
    "diff",
    "tee",
    "true",
    "test",
    "[",
    "[[",
    "date",
    "pwd",
    "mkdir",
    "rm",
    "cp",
    "mv",
    "export",
    "set",
    "exit",
    "wait",
    "cygpath",
    "curl",
    "findstr",
    "gc",
    "sls",
    "get-content",
    "get-childitem",
    "select-string",
    "select-object",
    "foreach-object",
    "where-object",
    "sort-object",
    "measure-object",
    "out-string",
    "write-output",
    "write-host",
    "start-sleep",
    "set-location",
    "push-location",
];
/// Bash's words with a command after them.
const BEFORE_COMMAND: [&str; 8] = ["do", "then", "else", "elif", "if", "while", "until", "!"];
/// Bash's words with none.
const NO_COMMAND: [&str; 6] = ["for", "case", "done", "fi", "esac", "in"];
const TO_FOLDER: [&str; 5] = ["cd", "pushd", "set-location", "push-location", "sl"];
/// They run the program that follows their own options.
const WRAPPERS: [&str; 8] = [
    "timeout", "xargs", "time", "nohup", "env", "sudo", "command", "nice",
];
/// Unix programs that Git Bash does not have.
const NOT_ON_WINDOWS: [&str; 18] = [
    "pgrep",
    "pkill",
    "killall",
    "free",
    "top",
    "htop",
    "lsof",
    "sudo",
    "apt",
    "apt-get",
    "brew",
    "systemctl",
    "watch",
    "ifconfig",
    "man",
    "pbcopy",
    "xdg-open",
    "open",
];
/// What Bash and its usual company have and PowerShell does not.
const NOT_IN_POWERSHELL: [&str; 27] = [
    "head", "tail", "grep", "sed", "awk", "export", "unset", "touch", "wc", "which", "xargs",
    "chmod", "chown", "source", "true", "false", "test", "uniq", "cut", "tr", "less", "basename",
    "dirname", "seq", "printf", "nohup", "sudo",
];
const UNIX_OPTIONS: [&str; 8] = ["rf", "fr", "la", "al", "lah", "lh", "ltr", "sf"];
/// What each complaint of PowerShell's parser is about.
const NOT_POWERSHELL: [(&str, &str); 3] = [
    (
        "Missing file specification after redirection operator",
        "<<",
    ),
    ("The token '&&' is not a valid statement separator", "&&"),
    ("The '<' operator is reserved for future use", "<"),
];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Cause {
    pub kind: TripKind,
    pub name: String,
    /// It is missing in the project, not on the whole device.
    pub in_project: bool,
}

/// One command that has ended.
pub struct Ran<'a> {
    pub shell: Shell,
    pub command: &'a str,
    pub printed: &'a str,
    pub cwd: &'a Path,
    /// The folder of the session.
    pub workdir: &'a Path,
}

/// Every cause its output names, each once.
pub fn of(ran: &Ran) -> BTreeSet<Cause> {
    let mut programs = Vec::new();
    collect(ran.command, ran.shell, &mut programs, 0);
    let names: Vec<String> = programs.iter().map(commands::program).collect();
    if names.iter().any(|name| ELSEWHERE.contains(&name.as_str())) {
        return BTreeSet::new();
    }
    let only_reads = names.iter().all(|name| READERS.contains(&name.as_str()));
    let look = Look {
        folder: folder_of(ran),
        ran,
        only_reads,
        own_python: has_own_python(ran.command, &programs),
        names,
    };
    let printed = without_colours(ran.printed);
    printed.lines().filter_map(|line| look.at(line)).collect()
}

/// The programs a line runs, those in the lines it gives to other shells included.
fn collect(line: &str, shell: Shell, found: &mut Vec<Word>, depth: usize) {
    for command in commands::split(line, shell) {
        let words = started(&command.words);
        let Some(first) = words.first() else {
            continue;
        };
        found.push(first.clone());
        if depth < 3
            && let Some((inner, shell)) = commands::given_to_shell(words)
        {
            collect(&inner, shell, found, depth + 1);
        }
    }
}

/// The words from the program on that does the work.
fn started(mut words: &[Word]) -> &[Word] {
    loop {
        let Some(first) = words.first() else {
            return words;
        };
        let sets = first.text.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
        if NO_COMMAND.contains(&first.text.as_str()) {
            return &[];
        }
        if sets || BEFORE_COMMAND.contains(&first.text.as_str()) {
            words = &words[1..];
            continue;
        }
        if words.len() == 1 || !WRAPPERS.contains(&commands::program(first).as_str()) {
            return words;
        }
        let skipped = words[1..]
            .iter()
            .take_while(|word| {
                word.text
                    .starts_with(['-', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9'])
            })
            .count();
        words = &words[1 + skipped..];
    }
}

/// Whether the Python it runs is not the one the device's `python` starts.
fn has_own_python(command: &str, programs: &[Word]) -> bool {
    let manages = ["uv", "uvx", "poetry", "pipenv", "conda", "pipx"];
    command.contains("venv")
        || programs.iter().any(|word| {
            let name = commands::program(word);
            manages.contains(&name.as_str())
                || (name.starts_with("py") && word.text.contains(['/', '\\']))
        })
}

/// Where the line works, when it says so: `None` once it goes to more than one folder, or to one
/// only the shell knows.
fn folder_of(ran: &Ran) -> Option<String> {
    let cwd = forward(&ran.cwd.to_string_lossy());
    let commands = commands::split(ran.command, ran.shell);
    let mut goes = commands.iter().filter(|command| {
        let program = started(&command.words).first().map(commands::program);
        program.is_some_and(|name| TO_FOLDER.contains(&name.as_str()))
    });
    let Some(first) = goes.next() else {
        return Some(cwd);
    };
    let [_, to] = started(&first.words) else {
        return None;
    };
    if goes.next().is_some() || to.open || to.text.starts_with(['~', '-']) {
        return None;
    }
    let to = forward(&to.text);
    if is_absolute(&to) {
        return Some(to);
    }
    // Claude Code can tell the folder that the command has left the shell in.
    let went = plain(&to).is_some_and(|to| cwd.ends_with(&format!("/{to}")));
    Some(if went { cwd } else { format!("{cwd}/{to}") })
}

struct Look<'a> {
    ran: &'a Ran<'a>,
    /// Where a path without a folder of its own is.
    folder: Option<String>,
    names: Vec<String>,
    only_reads: bool,
    own_python: bool,
}

impl Look<'_> {
    fn at(&self, line: &str) -> Option<Cause> {
        let line = line.trim();
        if !self.only_reads
            && let Some(cause) = self.python(line).or_else(|| node(line))
        {
            return Some(cause);
        }
        match self.ran.shell {
            Shell::Bash => self.not_in_bash(line),
            Shell::PowerShell => self.not_in_powershell(line),
        }
        .or_else(|| self.not_in_cmd(line))
        .or_else(|| self.path(line))
    }

    fn runs(&self, name: &str) -> bool {
        self.names.contains(&name.to_lowercase())
    }

    fn python(&self, line: &str) -> Option<Cause> {
        // pytest puts an `E` before it.
        let said = line.strip_prefix("E ").unwrap_or(line).trim_start();
        let (name, its_own) = match said.strip_prefix("ModuleNotFoundError: No module named ") {
            Some(name) => (name, false),
            None => {
                let (exe, name) = said.split_once(": No module named ")?;
                let program = exe.rsplit(['/', '\\']).next()?.to_lowercase();
                if !program.starts_with("python") {
                    return None;
                }
                (name, exe.contains("venv"))
            }
        };
        let name = name.trim_matches('\'');
        // With a dot the library is there and a part of it is not, as in a test written first.
        if !is_name(name) || name.contains(['.', '-']) || self.is_own_module(name) {
            return None;
        }
        cause(TripKind::PythonLibrary, name, self.own_python || its_own)
    }

    fn is_own_module(&self, name: &str) -> bool {
        let file = format!("{name}.py");
        let mut folders = vec![(self.ran.cwd.to_path_buf(), MODULE_DEPTH - 1)];
        folders.push((self.ran.workdir.to_path_buf(), 0));
        let mut looked = 0;
        while let Some((folder, depth)) = folders.pop() {
            looked += 1;
            if folder.join(name).is_dir() || folder.join(&file).is_file() {
                return true;
            }
            if depth < MODULE_DEPTH && looked < MODULE_FOLDERS {
                folders.extend(below(&folder).map(|inner| (inner, depth + 1)));
            }
        }
        false
    }

    fn not_in_bash(&self, line: &str) -> Option<Cause> {
        let (before, name) = line
            .strip_suffix(": command not found")?
            .rsplit_once(": ")?;
        let by = before.split(": ").next()?.rsplit(['/', '\\']).next()?;
        let in_script = !by.is_empty() && !commands::is_shell(by) && self.ran.command.contains(by);
        if !is_name(name) || name.contains('.') || !(self.runs(name) || in_script) {
            return None;
        }
        let other_shells = NOT_ON_WINDOWS.contains(&name) || is_cmdlet(name);
        let kind = if other_shells {
            TripKind::NotBash
        } else {
            TripKind::Program
        };
        cause(kind, name, false)
    }

    fn not_in_powershell(&self, line: &str) -> Option<Cause> {
        if let Some((_, rest)) = line.split_once("The term '") {
            let (name, rest) = rest.split_once('\'')?;
            let is_it = rest.trim_start().starts_with("is not recognized as");
            if !is_it || !is_name(name) || name.contains('.') || !self.runs(name) {
                return None;
            }
            let kind = if NOT_IN_POWERSHELL.contains(&name) {
                TripKind::NotPowershell
            } else {
                TripKind::Program
            };
            return cause(kind, name, false);
        }
        if let Some((_, rest)) = line.split_once("cannot be found that matches parameter name '") {
            let (option, _) = rest.split_once('\'')?;
            let written = format!("-{option}");
            let is_it = UNIX_OPTIONS.contains(&option) && self.ran.command.contains(&written);
            return is_it.then(|| cause(TripKind::NotPowershell, &written, false))?;
        }
        let (_, written) = NOT_POWERSHELL
            .iter()
            .find(|(says, written)| line.contains(says) && self.ran.command.contains(written))?;
        cause(TripKind::NotPowershell, written, false)
    }

    /// What `cmd` says, which npm runs a project's scripts with.
    fn not_in_cmd(&self, line: &str) -> Option<Cause> {
        let (name, rest) = line.strip_prefix('\'')?.split_once('\'')?;
        let is_it = rest.starts_with(" is not recognized as an internal or external command");
        if self.only_reads || !is_it || !is_name(name) || name.contains('.') {
            return None;
        }
        cause(TripKind::Program, name, !self.runs(name))
    }

    fn path(&self, line: &str) -> Option<Cause> {
        let path = match line.strip_suffix(": No such file or directory") {
            Some(said) => {
                let (by, rest) = said.split_once(": ")?;
                let by = by.rsplit(['/', '\\']).next()?;
                let rest = if commands::is_shell(by) {
                    let rest = rest.strip_prefix("line ").map_or(Some(rest), |rest| {
                        rest.split_once(": ").map(|(_, rest)| rest)
                    })?;
                    if let Some(to) = rest.strip_prefix("cd: ") {
                        return self.missing(to, Some(&forward(&self.ran.cwd.to_string_lossy())));
                    }
                    rest
                } else if self.runs(by) && !by.starts_with("py") && by != "node" {
                    rest
                } else {
                    return None;
                };
                match rest.split_once('\'') {
                    Some((_, quoted)) => quoted.split_once('\'')?.0,
                    None => rest,
                }
            }
            None => {
                let (_, rest) = line.split_once("Cannot find path '")?;
                rest.split_once("' because it does not exist")?.0
            }
        };
        self.missing(path, self.folder.as_deref())
    }

    /// Named as every session of the project has it, when it is in the project.
    fn missing(&self, path: &str, folder: Option<&str>) -> Option<Cause> {
        let path = forward(path);
        let odd = |c: char| c.is_control() || "*?[]{}$`\"<>|".contains(c);
        let last = path.trim_end_matches('/').rsplit('/').next()?;
        // What the command does not name is a line in a file it printed.
        let is_asked = !last.is_empty() && self.ran.command.contains(last);
        if !is_asked || path.len() > MAX_PATH || path.contains(odd) {
            return None;
        }
        let workdir = forward(&self.ran.workdir.to_string_lossy());
        let whole = if is_absolute(&path) {
            path
        } else {
            format!("{}/{path}", folder?)
        };
        let whole = plain(&whole)?;
        let (inside, name) = match within(&whole, &workdir) {
            Some("") => return None,
            Some(rest) => (true, rest.to_owned()),
            None => (false, whole),
        };
        // They come and go with the work.
        let passing = |part: &str| {
            let part = part.to_lowercase();
            let made = ["target", "node_modules", "dist", "build", ".git"];
            made.contains(&part.as_str())
                || [
                    "tmp",
                    "temp",
                    ".feresa-worktrees",
                    "worktrees",
                    "dev",
                    "proc",
                ]
                .contains(&part.as_str())
        };
        if name.split('/').any(passing) {
            return None;
        }
        cause(TripKind::Path, &name, inside)
    }
}

/// The folders in `folder` that can hold a project's own code.
fn below(folder: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            !name.starts_with('.')
                && !["node_modules", "target", "venv", "site-packages"].contains(&name.as_ref())
        })
        .map(|entry| entry.path())
}

fn node(line: &str) -> Option<Cause> {
    let said = line.strip_prefix("Error")?;
    let (_, rest) = said
        .split_once(": Cannot find module '")
        .or_else(|| said.split_once(": Cannot find package '"))?;
    let (name, _) = rest.split_once('\'')?;
    if name.starts_with(['.', '/', '#']) || name.contains(['\\', ':']) {
        return None;
    }
    let parts = if name.starts_with('@') { 2 } else { 1 };
    let package: Vec<&str> = name.split('/').take(parts).collect();
    if package.len() < parts || !package.iter().all(|it| is_name(it.trim_start_matches('@'))) {
        return None;
    }
    cause(TripKind::NodePackage, &package.join("/"), true)
}

fn cause(kind: TripKind, name: &str, in_project: bool) -> Option<Cause> {
    Some(Cause {
        kind,
        name: name.to_owned(),
        in_project,
    })
}

/// Whether it can be what a library or a program is called, and no piece of the output.
fn is_name(name: &str) -> bool {
    (1..=MAX_NAME).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-+.".contains(c))
}

/// PowerShell's `Verb-Noun`.
fn is_cmdlet(name: &str) -> bool {
    let is_word = |word: &str| {
        word.starts_with(|c: char| c.is_ascii_uppercase())
            && word.chars().all(|c| c.is_ascii_alphanumeric())
    };
    name.split_once('-')
        .is_some_and(|(verb, noun)| is_word(verb) && is_word(noun))
}

/// With `/` only, and a drive as Windows writes it: Git Bash has `/d/x` for `D:/x`.
fn forward(path: &str) -> String {
    let path = path.replace('\\', "/");
    let mut chars = path.chars();
    match (chars.next(), chars.next(), chars.next()) {
        (Some('/'), Some(drive), None | Some('/')) if drive.is_ascii_alphabetic() => {
            format!("{}:{}", drive.to_ascii_uppercase(), &path[2..])
        }
        _ => path,
    }
}

fn is_absolute(path: &str) -> bool {
    path.starts_with('/') || path.as_bytes().get(1) == Some(&b':')
}

/// Without `.` and `..`; `None` for one that leads out of its drive.
fn plain(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "." => {}
            "" if !parts.is_empty() => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

fn within<'a>(path: &'a str, folder: &str) -> Option<&'a str> {
    let folder = folder.trim_end_matches('/');
    let start = path.get(..folder.len())?;
    let rest = &path[folder.len()..];
    let is_in = start.eq_ignore_ascii_case(folder) && (rest.is_empty() || rest.starts_with('/'));
    is_in.then(|| rest.trim_start_matches('/'))
}

fn without_colours(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            plain.push(c);
        } else if chars.next() == Some('[') {
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        }
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::sql_name;

    fn found_in(folder: &Path, shell: Shell, command: &str, printed: &str) -> Vec<String> {
        let causes = of(&Ran {
            shell,
            command,
            printed,
            cwd: folder,
            workdir: folder,
        });
        let told = |it: Cause| {
            let place = if it.in_project { " in the project" } else { "" };
            format!("{} {}{place}", sql_name(&it.kind).unwrap(), it.name)
        };
        causes.into_iter().map(told).collect()
    }

    fn bash(command: &str, printed: &str) -> Vec<String> {
        found_in(Path::new(r"D:\work\shop"), Shell::Bash, command, printed)
    }

    fn powershell(command: &str, printed: &str) -> Vec<String> {
        found_in(
            Path::new(r"D:\work\shop"),
            Shell::PowerShell,
            command,
            printed,
        )
    }

    const NOTHING: [&str; 0] = [];

    #[test]
    fn a_missing_library_is_known_in_both_shells() {
        let traceback = "Exit code 1\nTraceback (most recent call last):\n  File \"<stdin>\", line 1, in <module>\nModuleNotFoundError: No module named 'PIL'";
        let script = "python - <<'E'\nfrom PIL import Image\nE";
        assert_eq!(bash(script, traceback), ["python_library PIL"]);
        assert_eq!(
            powershell("python shot.py", traceback),
            ["python_library PIL"]
        );
        let by_module = r"C:\Python313\python.exe: No module named pytest";
        assert_eq!(
            bash("python -m pytest", by_module),
            ["python_library pytest"]
        );
        let package = "node:internal/modules/cjs/loader:1421\n  const err = new Error(message);\n\nError: Cannot find module 'playwright-core'\nRequire stack:";
        assert_eq!(
            bash("node look.mjs", package),
            ["node_package playwright-core in the project"]
        );
        let scoped = "Error [ERR_MODULE_NOT_FOUND]: Cannot find package '@xterm/xterm' imported from D:\\work\\shop\\a.mjs";
        assert_eq!(
            powershell("node a.mjs", scoped),
            ["node_package @xterm/xterm in the project"]
        );
    }

    #[test]
    fn a_library_missing_in_a_projects_own_python_belongs_to_the_project() {
        let printed = "E   ModuleNotFoundError: No module named 'jwt'";
        for command in [
            ".venv/Scripts/python -m pytest -q",
            "source .venv/Scripts/activate && pytest",
            "uv run pytest",
            "D:/Blender/python.exe look.py",
        ] {
            assert_eq!(
                bash(command, printed),
                ["python_library jwt in the project"]
            );
        }
    }

    #[test]
    fn a_missing_program_is_known_in_both_shells() {
        let printed = "/usr/bin/bash: line 1: jq: command not found";
        assert_eq!(bash("cat a.json | jq .", printed), ["program jq"]);
        assert_eq!(bash("timeout 5 jq . a.json", printed), ["program jq"]);
        assert_eq!(bash("bash -c 'jq . a.json'", printed), ["program jq"]);
        let in_loop = "for f in *.json; do jq . \"$f\"; done";
        assert_eq!(bash(in_loop, printed), ["program jq"]);
        assert_eq!(
            bash("if jq -e . a.json; then echo ok; fi", printed),
            ["program jq"]
        );
        let in_script = "tools/pack.sh: line 3: jq: command not found";
        assert_eq!(bash("tools/pack.sh", in_script), ["program jq"]);
        let concise = "\u{1b}[31;1mjq: \u{1b}[31;1mThe term 'jq' is not recognized as a name of a cmdlet, function, script file, or executable program.\u{1b}[0m";
        assert_eq!(powershell("jq . a.json", concise), ["program jq"]);
        let older = "jq : The term 'jq' is not recognized as the name of a cmdlet, function, script file, or operable program.";
        assert_eq!(powershell("jq . a.json", older), ["program jq"]);
        let npm = "'tsc' is not recognized as an internal or external command,\noperable program or batch file.";
        assert_eq!(
            bash("npm run typecheck", npm),
            ["program tsc in the project"]
        );
    }

    #[test]
    fn the_wrong_shells_way_is_known_in_both() {
        let printed = "bash: line 1: pgrep: command not found";
        assert_eq!(bash("pgrep node | head -2", printed), ["not_bash pgrep"]);
        let cmdlet = "/usr/bin/bash: line 1: Get-ChildItem: command not found";
        assert_eq!(
            bash("Get-ChildItem -Force", cmdlet),
            ["not_bash Get-ChildItem"]
        );
        let head = "     | The term 'head' is not recognized as a name of a cmdlet, function, script file, or executable program.";
        assert_eq!(
            powershell("git log | head -5", head),
            ["not_powershell head"]
        );
        let option = "Remove-Item: A parameter cannot be found that matches parameter name 'rf'.";
        assert_eq!(powershell("rm -rf out", option), ["not_powershell -rf"]);
        let heredoc = "ParserError: \nLine |\n   1 |  python - <<'E'\n     | Missing file specification after redirection operator.";
        assert_eq!(
            powershell("python - <<'E'\nprint(1)\nE", heredoc),
            ["not_powershell <<"]
        );
    }

    #[test]
    fn a_missing_path_is_told_as_the_project_has_it() {
        let at = |path: &str| [format!("path {path} in the project")];
        let cases = [
            (
                "ls docs/ui",
                "ls: cannot access 'docs/ui': No such file or directory",
            ),
            ("cat docs/ui", "cat: docs/ui: No such file or directory"),
            (
                "tail docs/ui",
                "tail: cannot open 'docs/ui' for reading: No such file or directory",
            ),
            (
                "cd docs/ui && ls",
                "/usr/bin/bash: line 1: cd: docs/ui: No such file or directory",
            ),
            (
                "cat ./src/../docs/ui",
                "cat: ./src/../docs/ui: No such file or directory",
            ),
            (
                "cat /d/work/shop/docs/ui",
                "cat: /d/work/shop/docs/ui: No such file or directory",
            ),
        ];
        for (command, printed) in cases {
            assert_eq!(bash(command, printed), at("docs/ui"), "{command}");
        }
        let printed =
            r"Get-ChildItem: Cannot find path 'D:\work\shop\docs\ui' because it does not exist.";
        assert_eq!(powershell("ls docs/ui", printed), at("docs/ui"));
        let outside = "ls: cannot access '/e/games': No such file or directory";
        assert_eq!(bash("ls /e/games", outside), ["path E:/games"]);
    }

    #[test]
    fn a_path_is_looked_for_where_the_command_went() {
        let printed = "cat: plan.md: No such file or directory";
        let cases: [(&str, &[&str]); 5] = [
            (
                "cd docs && cat plan.md",
                &["path docs/plan.md in the project"],
            ),
            (
                "cd D:/work/other && cat plan.md",
                &["path D:/work/other/plan.md"],
            ),
            ("cd a && ls; cd ../b && cat plan.md", &[]),
            ("cd \"$DIR\" && cat plan.md", &[]),
            (
                "(cd docs; cat plan.md)",
                &["path docs/plan.md in the project"],
            ),
        ];
        for (command, found) in cases {
            assert_eq!(bash(command, printed), found, "{command}");
        }
        let left_there = of(&Ran {
            shell: Shell::Bash,
            command: "cd docs && cat plan.md",
            printed,
            cwd: Path::new(r"D:\work\shop\docs"),
            workdir: Path::new(r"D:\work\shop"),
        });
        assert_eq!(left_there.first().unwrap().name, "docs/plan.md");
    }

    #[test]
    fn what_comes_and_goes_with_the_work_is_no_missing_path() {
        for path in [
            "/tmp/a.lock",
            "target/debug/a.exe",
            "src/*.gd",
            "node_modules/a",
            "C:/Users/me/AppData/Local/Temp/shot.png",
            "../../../../../../a",
        ] {
            let printed = format!("ls: cannot access '{path}': No such file or directory");
            assert_eq!(bash(&format!("ls {path}"), &printed), NOTHING, "{path}");
        }
    }

    #[test]
    fn a_failure_of_the_work_itself_is_no_cause() {
        let dir = feresa_testing::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src/shop")).unwrap();
        std::fs::create_dir_all(dir.path().join("server/api/app")).unwrap();
        for name in ["shop", "app"] {
            let own = format!("E   ModuleNotFoundError: No module named '{name}'");
            assert_eq!(found_in(dir.path(), Shell::Bash, "pytest", &own), NOTHING);
        }
        for (command, printed) in [
            (
                "cargo test",
                "test cart::adds ... FAILED\n\nerror: test failed, to rerun pass `--lib`",
            ),
            (
                "pytest",
                "E   ModuleNotFoundError: No module named 'shop.cart'",
            ),
            (
                "pytest",
                "E   FileNotFoundError: [Errno 2] No such file or directory: 'a.json'",
            ),
            ("node a.mjs", "Error: Cannot find module './cart.js'"),
            ("grep -rn total src", "Exit code 1"),
            ("rg total", ""),
            (
                "ls",
                "PreToolUse:Bash hook error: Feresa stopped this: it opens the page outside Feresa.",
            ),
        ] {
            assert_eq!(bash(command, printed), NOTHING, "{command}");
        }
    }

    #[test]
    fn what_a_log_or_another_machine_says_is_no_cause() {
        let python = "ModuleNotFoundError: No module named 'uvicorn'";
        assert_eq!(bash("cat server.log | tail -5", python), NOTHING);
        let shell = "bash: line 1: jq: command not found";
        assert_eq!(bash("cat server.log", shell), NOTHING);
        assert_eq!(bash("ssh mac 'jq . a.json'", shell), NOTHING);
        assert_eq!(bash("ssh mac jq . a.json", shell), NOTHING);
        for command in [
            "Get-Content server.log | Select-Object -Last 40",
            "gc server.log | sls Error",
        ] {
            assert_eq!(powershell(command, python), NOTHING, "{command}");
        }
        for command in [
            "cat server.log || true",
            "for f in *.log; do tail -5 \"$f\"; done",
        ] {
            assert_eq!(bash(command, python), NOTHING, "{command}");
        }
        let in_a_file = "cat: docs/ui: No such file or directory";
        assert_eq!(bash("cat notes.md", in_a_file), NOTHING);
        let quoted = "missing module | 2\ncommand not found | 1";
        assert_eq!(bash("node count.mjs", quoted), NOTHING);
    }
}
