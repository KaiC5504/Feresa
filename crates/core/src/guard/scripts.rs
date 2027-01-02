//! What a script on this PC, or one written out in the command, prints that people wrote on
//! GitHub. The command itself does not tell, so the script's text is read for calls of GitHub CLI.

use std::cell::{Cell, RefCell};
use std::io::Read;
use std::path::{Path, PathBuf};

use super::Protected;
use super::reader::{Place, Reader};
use super::runners::{Tasks, tasks};
use super::strangers::changes_gh;
use crate::commands::{Shell, Word, is_shell, split};
use crate::outside::{self, Prints};
use crate::worktrees::path_key;

/// Far more than what somebody writes by hand.
const LONGEST: usize = 256 * 1024;
const MOST_LOOKED_AT: u64 = 4 * 1024 * 1024;
/// Each command of a script is held against those before it.
const MOST_COMMANDS: usize = 3000;
const MOST_CALLS: usize = 100;
/// How far after `gh` its words can stand in a program's code.
const MOST_PARTS: usize = 2000;
/// How many words of a command are tried for the script's name.
const MOST_PLAIN: usize = 6;
const MOST_WORDS: usize = 60;
/// How many scripts one command has looked into, with those they start.
const MOST_SCRIPTS: usize = 40;
const IN_COMMAND: &str = "a script in the command";
const CODE: [&str; 3] = ["py", "rb", "pl"];
const JAVASCRIPT: [&str; 6] = ["js", "mjs", "cjs", "ts", "mts", "cts"];
/// How a script names the folder it is in.
const OWN_FOLDER: [&str; 9] = [
    "$(dirname \"${BASH_SOURCE[0]}\")",
    "$(dirname -- \"${BASH_SOURCE[0]}\")",
    "$(dirname \"$BASH_SOURCE\")",
    "$(dirname \"$0\")",
    "$(dirname -- \"$0\")",
    "$(dirname $0)",
    "${0%/*}",
    "${BASH_SOURCE%/*}",
    "${BASH_SOURCE[0]%/*}",
];
/// What a text that starts another script has in it.
const MAY_START: [&str; 18] = [
    ".sh", ".bash", ".zsh", ".ps1", ".psm1", ".bat", ".cmd", ".py", ".rb", ".pl", "js\"", "js'",
    ".js", ".mjs", ".cjs", ".ts", ".mts", ".cts",
];
const RUNNERS: [&str; 7] = ["npm", "pnpm", "yarn", "bun", "make", "gmake", "just"];
/// What a call that starts programs has in its name.
const STARTS: [&str; 7] = ["system", "popen", "run", "exec", "spawn", "output", "shell"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Shell(Shell),
    /// A program's code, in which `#` starts a comment.
    Code,
    /// The same with `//`.
    JavaScript,
}

/// A file that gives a command its settings, often keys and passwords.
fn is_settings(file: &str) -> bool {
    let name = file.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = name.to_ascii_lowercase();
    name == ".env" || name.starts_with(".env.") || name.ends_with(".env")
}

/// The lines that only set something lose what they set it to. A shell runs all others.
fn without_values(text: &str) -> String {
    let line = |line: &str| match line.split_once('=') {
        Some((name, value)) if is_name(name) && is_plain_value(value.trim()) => {
            format!("{name}=[not shown]")
        }
        _ => line.to_owned(),
    };
    text.lines().map(line).collect::<Vec<_>>().join("\n")
}

fn is_name(name: &str) -> bool {
    let name = name.trim();
    let name = name.strip_prefix("export ").unwrap_or(name).trim();
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether a shell would run nothing in it.
fn is_plain_value(value: &str) -> bool {
    let inside = |quote: char| {
        let inner = value.strip_prefix(quote)?.strip_suffix(quote)?;
        (!inner.contains(quote)).then_some(inner)
    };
    if inside('\'').is_some() {
        return true;
    }
    if let Some(inner) = inside('"') {
        return !inner.contains(['`', '\\']) && !inner.contains("$(");
    }
    !value.contains(|c: char| c.is_whitespace() || "`$;&|<>()'\"\\".contains(c))
}

impl Reader<'_> {
    pub(super) fn script_prints(&self, first: &Word, program: &str, rest: &[Word]) {
        if self.protected.scripts_within == 0 {
            return;
        }
        if self.runs_task(program, rest) {
            return;
        }
        let runs = kind_run_by(program);
        if program == "cmd" || (runs.is_some() && self.runs_words(program, rest)) {
            return;
        }
        let own = self.first_value(first);
        let found = match runs {
            None if kind_of(&own).is_some() || own.contains(['/', '\\']) => {
                self.script_at(&own).map(|(at, script)| (own, at, script))
            }
            None => return,
            // An option before the file can have a value.
            Some(_) => {
                let plain = rest.iter().filter(|word| !word.text.starts_with('-'));
                let plain = plain.take(MOST_PLAIN).map(|word| self.first_value(word));
                let found = plain.filter_map(|word| {
                    let (at, script) = self.script_at(&word)?;
                    Some((word, at, script))
                });
                let mut found: Vec<_> = found.collect();
                // Settings can be given beside the script, as in `uv run --env-file .env a.py`.
                let at = found.iter().position(|(word, ..)| !is_settings(word));
                (!found.is_empty()).then(|| found.swap_remove(at.unwrap_or(0)))
            }
        };
        let Some((file, at, script)) = found else {
            // A shell's is read with the command itself.
            if let Some(kind) = runs.filter(|kind| !matches!(kind, Kind::Shell(_))) {
                self.reads_in(self.input(), kind, IN_COMMAND, None);
            }
            return;
        };
        let name = file.rsplit(['/', '\\']).next().unwrap_or_default();
        let whose = format!("the script {name}");
        self.runs_script(&at.to_string_lossy(), &script);
        match script {
            Script::Text(text) => {
                let kind = kind_of(&file).or(runs).or_else(|| by_line(&text));
                if let Some(kind) = kind {
                    self.reads_in(&text, kind, &whose, at.parent());
                }
            }
            Script::TooLong { asks: true, .. } => self.may_print(&whose),
            Script::TooLong { .. } => {}
        }
    }

    /// Looks into the task that npm, make or the like is asked for.
    fn runs_task(&self, program: &str, rest: &[Word]) -> bool {
        if !RUNNERS.contains(&program) && program != "mingw32-make" {
            return false;
        }
        let Some(folder) = self.path_of(self.cwd()) else {
            return false;
        };
        let words: Vec<String> = rest.iter().map(|word| self.first_value(word)).collect();
        let Some(task) = tasks(program, &words, Path::new(&folder)) else {
            return false;
        };
        let Tasks {
            folder,
            whose,
            lines,
            is_long,
        } = task;
        if is_long {
            self.may_print(&whose);
        }
        let lines = Script::Text(lines);
        self.runs_script(&whose, &lines);
        let Script::Text(lines) = lines else {
            return true;
        };
        let mut there = Reader::new(Shell::Bash, &folder.to_string_lossy(), self.protected);
        there.line = self.line.clone();
        there.reads_in(&lines, Kind::Shell(Shell::Bash), &whose, None);
        true
    }

    fn runs_script(&self, name: &str, script: &Script) {
        let text = match script {
            Script::Text(text) => text,
            Script::TooLong { start, .. } => start,
        };
        let mut scripts = self.protected.scripts.borrow_mut();
        if !scripts.iter().any(|(known, _)| known == name) {
            let shown = match is_settings(name) {
                true => without_values(text),
                false => text.clone(),
            };
            scripts.push((name.to_owned(), shown));
        }
    }

    fn may_print(&self, whose: &str) {
        let what = outside::texts_in_repo("");
        self.prints(Prints::Unknown(format!("{what}, through {whose}")));
    }

    /// Looks into code that stands among the command's own words, if any does. A shell's is read
    /// with the command itself.
    fn runs_words(&self, program: &str, rest: &[Word]) -> bool {
        let kind = kind_run_by(program);
        // To others than Node `-p` is no code, as in `uv run -p 3.12`.
        let options: &[&str] = match kind {
            Some(Kind::JavaScript) => &["-e", "--eval", "-p", "-pe", "--print"],
            _ => &["-c", "-e"],
        };
        let at = rest
            .iter()
            .position(|word| options.contains(&&*word.text) && !is_shell(program));
        let code = at.and_then(|at| rest.get(at + 1));
        if let (Some(code), Some(kind)) = (code, kind) {
            self.reads_in(&code.text, kind, IN_COMMAND, None);
        }
        code.is_some()
    }

    fn script_at(&self, file: &str) -> Option<(PathBuf, Script)> {
        let path = match self.place(file) {
            Place::InTmp(at) => self.protected.tmp.join(at.join("/")),
            _ => self.path_of(file)?.into(),
        };
        let script = read(&path)?;
        Some((path, script))
    }

    /// `folder` is the one the script is in.
    fn reads_in(&self, text: &str, kind: Kind, whose: &str, folder: Option<&Path>) {
        let read = self.protected.scripts_read.get();
        if read >= MOST_SCRIPTS {
            return;
        }
        let asks = ["gh", "github.com"].iter().any(|it| text.contains(it));
        let starts = self.protected.scripts_within > 1
            && (MAY_START.iter().any(|it| text.contains(it)) || names_runner(text));
        let folder = folder.map(path_key);
        let shows = match kind {
            Kind::Shell(_) => self.may_show(text),
            Kind::Code | Kind::JavaScript => {
                self.shows_in(text, folder.as_deref());
                false
            }
        };
        if !asks && !starts && !shows {
            return;
        }
        let mut text = text.replace("\r\n", "\n");
        if let Some(folder) = &folder {
            text = with_folder(&text, folder);
        }
        let shell = match kind {
            Kind::Shell(shell) => shell,
            Kind::Code | Kind::JavaScript => Shell::Bash,
        };
        let its_line = self.line_within();
        let inner = Protected {
            temp: self.protected.temp.clone(),
            tmp: self.protected.tmp.clone(),
            changes_gh: self.protected.changes_gh || changes_gh(&text),
            scripts_within: self.protected.scripts_within - 1,
            scripts_read: Cell::new(read + 1),
            saved: self.protected.saved.clone(),
            files: RefCell::new(self.protected.files.take()),
            scripts: RefCell::new(self.protected.scripts.take()),
            ..Protected::default()
        };
        let lines = match kind {
            Kind::Shell(_) => vec![text],
            Kind::Code | Kind::JavaScript => {
                let (mut lines, asks_api) = calls(&text, kind);
                if starts {
                    let cwd = self.path_of(self.cwd());
                    let folders: Vec<&str> =
                        cwd.iter().chain(&folder).map(String::as_str).collect();
                    lines.extend(started(&text, kind, &folders));
                }
                if asks_api {
                    let what = outside::texts_in_repo("");
                    inner.prints.borrow_mut().push(Prints::Unknown(what));
                }
                lines
            }
        };
        let mut is_long = lines.len() > MOST_CALLS;
        for line in lines.iter().take_while(|_| !is_long) {
            let commands = split(line, shell);
            if commands.len() > MOST_COMMANDS {
                is_long = true;
                break;
            }
            let mut reader = Reader::new(shell, self.cwd(), &inner);
            reader.line = its_line.clone();
            if let Some(folder) = &folder {
                reader.sets("psscriptroot", folder);
            }
            reader.read(&commands);
        }
        self.protected.files.replace(inner.files.into_inner());
        self.protected.scripts.replace(inner.scripts.into_inner());
        self.protected.scripts_read.set(inner.scripts_read.get());
        if is_long && asks {
            return self.may_print(whose);
        }
        for it in inner.prints.into_inner() {
            self.prints(match it {
                Prints::Unknown(what) if !what.contains(", through ") => {
                    Prints::Unknown(format!("{what}, through {whose}"))
                }
                it => it,
            });
        }
    }
}

fn names_runner(text: &str) -> bool {
    let mut words = text.split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_');
    words.any(|word| RUNNERS.contains(&word))
}

/// What a program that runs scripts takes them for.
fn kind_run_by(program: &str) -> Option<Kind> {
    Some(match program {
        "powershell" | "pwsh" => Kind::Shell(Shell::PowerShell),
        "source" | "." => Kind::Shell(Shell::Bash),
        _ if is_shell(program) => Kind::Shell(Shell::Bash),
        "node" | "bun" | "deno" | "npx" | "tsx" | "ts-node" => Kind::JavaScript,
        "python" | "python3" | "py" | "uv" | "ruby" | "perl" => Kind::Code,
        _ => return None,
    })
}

pub(super) enum Script {
    Text(String),
    /// Whether it seems to ask GitHub for something people wrote.
    TooLong {
        asks: bool,
        start: String,
    },
}

/// `None` for what is no script, such as a program.
pub(super) fn read(path: &Path) -> Option<Script> {
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MOST_LOOKED_AT).read_to_end(&mut bytes).ok()?;
    // As Windows PowerShell writes a file.
    let wide = |unit: fn([u8; 2]) -> u16| {
        let units = bytes[2..].as_chunks::<2>().0.iter().map(|it| unit(*it));
        String::from_utf16_lossy(&units.collect::<Vec<_>>())
    };
    let text = match &bytes[..] {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        _ if bytes.contains(&0) => return None,
        _ => String::from_utf8_lossy(&bytes).into_owned(),
    };
    if bytes.len() <= LONGEST {
        return Some(Script::Text(text));
    }
    let signs = [
        "gh issue",
        "gh pr",
        "gh api",
        "gh search",
        "\"gh\"",
        "'gh'",
        "gh.exe",
    ];
    let asks = signs.iter().any(|sign| text.contains(sign));
    let start = text.chars().take(LONGEST).collect();
    Some(Script::TooLong { asks, start })
}

fn kind_of(file: &str) -> Option<Kind> {
    let name = file.rsplit(['/', '\\']).next()?.to_lowercase();
    let (stem, ending) = name.rsplit_once('.')?;
    match ending {
        _ if stem.is_empty() => None,
        "sh" | "bash" | "zsh" => Some(Kind::Shell(Shell::Bash)),
        "ps1" | "psm1" | "bat" | "cmd" => Some(Kind::Shell(Shell::PowerShell)),
        _ if JAVASCRIPT.contains(&ending) => Some(Kind::JavaScript),
        _ => CODE.contains(&ending).then_some(Kind::Code),
    }
}

/// By the program its first line names.
fn by_line(text: &str) -> Option<Kind> {
    let line = text.lines().next()?.strip_prefix("#!")?;
    Some(match line {
        _ if line.contains("pwsh") => Kind::Shell(Shell::PowerShell),
        _ if ["node", "bun", "deno"].iter().any(|it| line.contains(it)) => Kind::JavaScript,
        _ if ["python", "ruby", "perl"]
            .iter()
            .any(|it| line.contains(it)) =>
        {
            Kind::Code
        }
        _ => Kind::Shell(Shell::Bash),
    })
}

#[derive(Debug, PartialEq)]
enum Part {
    Text(String),
    Other(char),
}

/// The texts of a program's code, and what stands between them, without comments.
fn parts(code: &str, kind: Kind) -> Vec<Part> {
    let hash = kind == Kind::Code;
    let mut parts = Vec::new();
    let mut left = code;
    while let Some(c) = left.chars().next() {
        let rest = &left[c.len_utf8()..];
        let line_end = || left.find('\n').map_or("", |end| &left[end..]);
        left = match c {
            '#' if hash => line_end(),
            '/' if !hash && rest.starts_with('/') => line_end(),
            '/' if !hash && rest.starts_with('*') => {
                left.split_once("*/").map_or("", |(_, rest)| rest)
            }
            '"' | '\'' | '`' => {
                let three = c.to_string().repeat(3);
                let mark = match left.starts_with(&three) {
                    true => three.as_str(),
                    false => &left[..1],
                };
                let (text, rest) = text_until(&left[mark.len()..], mark);
                parts.push(Part::Text(text));
                rest
            }
            _ => {
                parts.push(Part::Other(c));
                rest
            }
        };
    }
    parts
}

fn text_until<'t>(from: &'t str, mark: &str) -> (String, &'t str) {
    let mut text = String::new();
    let mut left = from;
    while let Some(c) = left.chars().next() {
        if let Some(rest) = left.strip_prefix(mark) {
            return (text, rest);
        }
        left = &left[c.len_utf8()..];
        match c {
            '\\' => {
                let escaped = left.chars().next().unwrap_or_default();
                left = &left[escaped.len_utf8().min(left.len())..];
                text.push(if escaped == 'n' { '\n' } else { escaped });
            }
            // An apostrophe in a pattern or a comment starts no text.
            '\n' if mark.len() == 1 && mark != "`" => return (text, left),
            _ => text.push(c),
        }
    }
    (text, "")
}

/// The command lines in which a program's code calls GitHub CLI, and whether it asks GitHub's API
/// itself for what people wrote.
fn calls(code: &str, kind: Kind) -> (Vec<String>, bool) {
    let parts = parts(code, kind);
    let mut lines = Vec::new();
    let mut asks_api = false;
    for (at, part) in parts.iter().enumerate() {
        let Part::Text(text) = part else { continue };
        let lower = text.to_lowercase();
        if lower.contains("api.github.com") {
            let texts = [
                "/issues",
                "/pulls",
                "/comments",
                "/events",
                "/discussions",
                "/graphql",
            ];
            asks_api |= texts.iter().any(|it| lower.contains(it));
        }
        let is_gh = matches!(&*lower, "gh" | "gh.exe") || lower.ends_with("/gh");
        if is_gh {
            lines.push(with_words("gh", &parts[at + 1..]));
        } else if lower.contains("gh ") && is_started(&parts[..at]) {
            lines.push(filled(text));
        }
    }
    (lines, asks_api)
}

/// The script with the folder it is in, where it asks for that.
fn with_folder(text: &str, folder: &str) -> String {
    let mut text = text.to_owned();
    for own in OWN_FOLDER {
        text = text.replace(own, folder);
    }
    for quote in ["\"", ""] {
        for ends in [
            " && pwd",
            "; pwd",
            " && pwd -P",
            " >/dev/null 2>&1 && pwd",
            " > /dev/null 2>&1 && pwd",
        ] {
            for goes in ["cd ", "cd -- "] {
                let own = format!("$({goes}{quote}{folder}{quote}{ends})");
                text = text.replace(&own, folder);
            }
        }
    }
    text.replace("%~dp0", &format!("{folder}/"))
}

/// The command lines in which a program's code starts other scripts, each looked for in these
/// folders, and the scripts it takes in as modules.
fn started(code: &str, kind: Kind, folders: &[&str]) -> Vec<String> {
    let parts = parts(code, kind);
    let mut lines = Vec::new();
    for (at, part) in parts.iter().enumerate() {
        let Part::Text(text) = part else { continue };
        let before = &parts[..at];
        let program = crate::commands::program(&Word {
            text: text.clone(),
            ..Word::default()
        });
        if kind_of(text).is_some() && !text.contains(['\n', '\'']) {
            if is_in_start(before) || is_taken_in(before) {
                let file = folders.iter().map(|folder| Path::new(folder).join(text));
                let file = file.into_iter().find(|file| file.is_file());
                lines.extend(file.map(|file| format!("'{}'", file.to_string_lossy())));
            }
        } else if RUNNERS.contains(&&*program) && is_in_start(before) {
            lines.push(with_words(&program, &parts[at + 1..]));
        } else if text.contains(' ') && is_started(before) {
            lines.push(filled(text));
        }
        if lines.len() >= MOST_CALLS {
            break;
        }
    }
    lines
}

/// `program` with the words that follow it in a list or as arguments. One that is no plain text
/// could be anything.
fn with_words(program: &str, after: &[Part]) -> String {
    let after = &after[..after.len().min(MOST_PARTS)];
    let mut words = vec![program.to_owned()];
    let mut now: Option<String> = None;
    // How deep it is in the brackets of one word, such as `str(n)`.
    let mut depth = 0_usize;
    for part in after {
        match part {
            Part::Other('(' | '[') if now.is_some() => depth += 1,
            Part::Other(')' | ']') if depth > 0 => depth -= 1,
            _ if depth > 0 => {}
            Part::Text(text) => {
                now = Some(match now {
                    None if !text.contains(['{', '\'']) => format!("'{text}'"),
                    None if !text.contains(['"', '`', '\\']) => format!("\"{}\"", filled(text)),
                    _ => ANYTHING.to_owned(),
                });
            }
            Part::Other(c) if c.is_whitespace() || *c == '[' || *c == '(' => {}
            Part::Other(',') => words.extend(now.take()),
            Part::Other(']' | ')' | ';' | '}') => break,
            Part::Other(_) => now = Some(ANYTHING.to_owned()),
        }
        if words.len() > MOST_WORDS {
            break;
        }
    }
    words.extend(now);
    words.join(" ")
}

/// A variable that no command sets.
const ANYTHING: &str = "\"$_feresa_unknown\"";

/// The line with what is filled in as something the text does not tell.
fn filled(line: &str) -> String {
    let mut filled = String::new();
    let mut left = line;
    while let Some((before, rest)) = left.split_once('{') {
        filled.push_str(before.strip_suffix('$').unwrap_or(before));
        let Some((_, rest)) = rest.split_once('}') else {
            break;
        };
        filled.push_str("$_feresa_unknown");
        left = rest;
    }
    filled + left
}

/// Whether the text after these parts is the first thing a call that starts programs is given.
fn is_started(before: &[Part]) -> bool {
    let mut others = before.iter().rev().map_while(|part| match part {
        Part::Other(c) => Some(*c),
        Part::Text(_) => None,
    });
    let mut others = others.by_ref().skip_while(|c| c.is_whitespace()).peekable();
    // What marks a text with something filled in.
    while others.next_if(|c| matches!(c, 'f' | 'r' | 'b')).is_some() {}
    match others.next() {
        Some('$') => true,
        Some('(') => {
            let name: String = others
                .take_while(|c| c.is_alphanumeric() || "_.".contains(*c))
                .collect();
            let name: String = name.chars().rev().collect::<String>().to_lowercase();
            STARTS.iter().any(|it| name.contains(it))
        }
        _ => false,
    }
}

/// Whether the text after these parts is anywhere in what a call that starts programs is given.
fn is_in_start(before: &[Part]) -> bool {
    let (mut depth, mut name) = (0_usize, String::new());
    let mut is_name = false;
    for part in before.iter().rev().take(MOST_PARTS) {
        match part {
            Part::Other(c) if is_name => match c.is_alphanumeric() || "_.".contains(*c) {
                true => name.insert(0, *c),
                false => break,
            },
            _ if is_name => break,
            Part::Other(')') => depth += 1,
            Part::Other('(') if depth > 0 => depth -= 1,
            Part::Other('(') => is_name = true,
            Part::Other(';') => return false,
            _ => {}
        }
    }
    let name = name.to_lowercase();
    STARTS.iter().any(|it| name.contains(it))
}

/// Whether the text after these parts is a module the code takes in.
fn is_taken_in(before: &[Part]) -> bool {
    let others = before.iter().rev().map_while(|part| match part {
        Part::Other(c) => Some(*c),
        Part::Text(_) => None,
    });
    let word: String = others
        .skip_while(|c| c.is_whitespace() || *c == '(')
        .take_while(|c| c.is_alphabetic())
        .collect();
    matches!(&*word, "morf" | "tropmi" | "eriuqer")
}

#[cfg(test)]
mod tests {
    use super::super::{Instead, judge};
    use super::*;

    /// What a command prints, with `script` in the file `name` beside it.
    fn prints(name: &str, script: &str, command: &str, shell: Shell) -> Vec<Prints> {
        let folder = feresa_testing::tempdir().unwrap();
        std::fs::write(folder.path().join(name), script).unwrap();
        let protected = Protected {
            instead: Instead {
                browser: false,
                repo: Some("Owner/App".into()),
            },
            scripts_within: super::super::SCRIPTS_WITHIN,
            ..Protected::default()
        };
        let cwd = folder.path().to_string_lossy();
        assert_eq!(judge(command, shell, &cwd, &protected), None, "{command}");
        protected.prints.into_inner()
    }

    #[test]
    fn a_command_that_waits_shows_its_scripts_but_no_keys() {
        let folder = feresa_testing::tempdir().unwrap();
        let env = "# app\nKEY=s3cret\nexport URL='a b&c'\nX=$(curl a.example.invalid)\ncurl b.example.invalid\n";
        std::fs::write(folder.path().join(".env"), env).unwrap();
        std::fs::write(folder.path().join("a.py"), "print(1)\n").unwrap();
        let shown = |command: &str| {
            let protected = Protected {
                scripts_within: super::super::SCRIPTS_WITHIN,
                ..Protected::default()
            };
            let cwd = folder.path().to_string_lossy();
            judge(command, Shell::Bash, &cwd, &protected);
            let scripts = protected.scripts.into_inner();
            scripts
                .into_iter()
                .map(|(_, text)| text)
                .collect::<Vec<_>>()
        };
        let plain = "# app\nKEY=[not shown]\nexport URL=[not shown]\nX=$(curl a.example.invalid)\ncurl b.example.invalid";
        assert_eq!(shown("source .env && echo hi"), [plain]);
        assert_eq!(shown("uv run --env-file .env a.py"), ["print(1)\n"]);
    }

    #[test]
    fn what_a_script_prints_of_others_is_known() {
        let bash = "set -e\nn=$1\ngh issue view \"$n\" --comments\n";
        let powershell = "param($n)\n$it = gh pr view $n --json title,body | ConvertFrom-Json";
        let python = "import subprocess\n# the owner's\nsubprocess.run(['gh', 'issue', 'view', n, '--comments'], text=True)\n";
        let python_line = "import os\nos.system(f'gh issue view {n} --comments')\n";
        let api = "import requests\nfor it in requests.get(f'https://api.github.com/repos/{repo}/issues').json(): print(it['body'])\n";
        let node = "import { execFileSync } from \"node:child_process\";\n// the list\nconst list = execFileSync(\"gh\", [\"api\", `repos/${repo}/issues/${n}/comments`], { encoding: \"utf8\" });";
        for (name, script, command, shell) in [
            ("a.sh", bash, "bash a.sh 5", Shell::Bash),
            ("a.sh", bash, "./a.sh 5 | head", Shell::Bash),
            ("a.ps1", powershell, "./a.ps1 5", Shell::PowerShell),
            (
                "a.ps1",
                powershell,
                "pwsh -NoProfile -File a.ps1 5",
                Shell::Bash,
            ),
            (
                "a.ps1",
                powershell,
                "powershell -ExecutionPolicy Bypass -File a.ps1 5",
                Shell::PowerShell,
            ),
            ("a.py", python, "python a.py 5", Shell::Bash),
            ("a.py", python, "uv run a.py 5", Shell::Bash),
            ("a.py", python_line, "python3 a.py 5", Shell::Bash),
            ("a.py", api, "python a.py", Shell::Bash),
            ("a.mjs", node, "node a.mjs", Shell::Bash),
            (
                "a.txt",
                "",
                "python - <<'E'\nimport subprocess\nsubprocess.run(['gh','issue','view','5','--comments'])\nE",
                Shell::Bash,
            ),
            (
                "a.txt",
                "",
                "node -e \"require('child_process').execSync('gh issue view 5 --comments')\"",
                Shell::Bash,
            ),
            ("tool", bash, "bash ./tool notes.py", Shell::Bash),
            ("a.py", python, "uv run -p 3.12 a.py 5", Shell::Bash),
            (
                "a.cmd",
                "@echo off\ngh issue view %1 --comments\n",
                "./a.cmd 5",
                Shell::PowerShell,
            ),
            (
                "a.txt",
                "",
                "node -p \"require('child_process').execSync('gh issue view 5 --comments')\"",
                Shell::Bash,
            ),
            (
                "tool",
                "#!/bin/sh\ngh issue view 5 -c",
                "./tool",
                Shell::Bash,
            ),
        ] {
            let prints = prints(name, script, command, shell);
            let is_known = match &prints[..] {
                [Prints::Unknown(what)] => what.contains(", through "),
                [Prints::Listed(it)] => it.comments,
                _ => false,
            };
            assert!(is_known, "{command}: {prints:?}");
        }
    }

    #[test]
    fn what_a_script_starts_in_turn_is_known_too() {
        let folder = feresa_testing::tempdir().unwrap();
        let sub = folder.path().join("sub dir");
        std::fs::create_dir(&sub).unwrap();
        let reads = "gh issue view \"$1\" --comments\n";
        let lib = "export const list = execFileSync('gh', ['issue', 'view', n, '--comments']);";
        let package = r#"{"scripts": {"issues": "node top.mjs", "lint": "eslint ."}}"#;
        for (name, text) in [
            ("sub dir/reads.sh", reads),
            (
                "sub dir/beside.sh",
                "bash \"$(dirname \"$0\")/reads.sh\" 5\n",
            ),
            (
                "sub dir/moved.sh",
                "here=\"$(cd \"$(dirname \"${BASH_SOURCE[0]}\")\" && pwd)\"\n\"$here/reads.sh\" 5\n",
            ),
            ("sub dir/reads.ps1", "gh issue view 5 --comments"),
            ("sub dir/beside.ps1", "& \"$PSScriptRoot\\reads.ps1\""),
            ("top.sh", "set -e\ncd \"sub dir\"\n./reads.sh 5\n"),
            ("third.sh", "bash top.sh\n"),
            (
                "top.py",
                "import subprocess, sys\nsubprocess.run([sys.executable, 'third.py'], check=True)\nsubprocess.run(['bash', 'top.sh'])\n",
            ),
            ("sub dir/lib.mjs", lib),
            (
                "top.mjs",
                "import { list } from \"./sub dir/lib.mjs\";\nlist();",
            ),
            ("package.json", package),
            (
                "runs.mjs",
                "spawnSync('npm', ['run', 'issues'], { stdio: 'inherit' });",
            ),
            (
                "Makefile",
                "issues:\n\t@bash top.sh\nclean:\n\trm -rf out\n",
            ),
            ("names.py", "FILES = ['top.sh', 'third.sh']\nprint(FILES)\n"),
            ("loop.sh", "bash loop.sh\n"),
        ] {
            std::fs::write(folder.path().join(name), text).unwrap();
        }
        let cwd = folder.path().to_string_lossy();
        for (command, shell, is_known) in [
            ("bash top.sh", Shell::Bash, true),
            ("bash third.sh", Shell::Bash, true),
            ("bash 'sub dir/beside.sh'", Shell::Bash, true),
            ("bash 'sub dir/moved.sh'", Shell::Bash, true),
            ("& './sub dir/beside.ps1'", Shell::PowerShell, true),
            ("python top.py", Shell::Bash, true),
            ("node top.mjs", Shell::Bash, true),
            ("npm run issues", Shell::Bash, true),
            ("node runs.mjs", Shell::Bash, true),
            ("make issues", Shell::Bash, true),
            ("npm run lint", Shell::Bash, false),
            ("make clean", Shell::Bash, false),
            ("python names.py", Shell::Bash, false),
            ("bash loop.sh", Shell::Bash, false),
        ] {
            let protected = Protected {
                scripts_within: super::super::SCRIPTS_WITHIN,
                ..Protected::default()
            };
            assert_eq!(judge(command, shell, &cwd, &protected), None, "{command}");
            let prints = protected.prints.into_inner();
            assert_eq!(!prints.is_empty(), is_known, "{command}: {prints:?}");
        }
    }

    #[test]
    fn a_script_written_in_utf_16_or_too_long_to_read_is_known_too() {
        let folder = feresa_testing::tempdir().unwrap();
        let file = folder.path().join("a.ps1");
        let line = "gh issue view 5 --comments\n";
        let wide = std::iter::once(0xfeff).chain(line.encode_utf16());
        let wide: Vec<u8> = wide.flat_map(u16::to_le_bytes).collect();
        std::fs::write(&file, wide).unwrap();
        assert!(matches!(read(&file), Some(Script::Text(text)) if text == line));

        let long = "# x\n".repeat(LONGEST / 4 + 1);
        for (end, asked) in [(line, true), ("echo done", false)] {
            std::fs::write(&file, format!("{long}{end}")).unwrap();
            assert!(matches!(read(&file), Some(Script::TooLong { asks, .. }) if asks == asked));
        }
    }

    #[test]
    fn a_script_with_more_calls_than_are_read_counts_as_a_strangers() {
        let python = "'gh'\n".repeat(50_000);
        let bash = "gh issue view 5 | cat\n".repeat(11_000);
        for (name, script, command) in
            [("a.py", python, "python a.py"), ("a.sh", bash, "bash a.sh")]
        {
            let prints = prints(name, &script, command, Shell::Bash);
            assert!(matches!(&prints[..], [Prints::Unknown(_)]), "{command}");
        }
    }

    #[test]
    fn a_list_in_a_script_is_looked_up() {
        let python = "import subprocess\nsubprocess.run([\"gh\", \"issue\", \"list\", \"--json\", \"number,title\", \"-L\", \"50\"])\n";
        let prints = prints("a.py", python, "python a.py", Shell::Bash);
        let [Prints::Listed(it)] = &prints[..] else {
            panic!("{prints:?}");
        };
        assert_eq!(it.args.join(" "), "issue list --json id -L 50 --");
    }

    #[test]
    fn a_script_without_texts_of_others_prints_none() {
        let wait = "$answer = gh api \"repos/{owner}/{repo}/actions/runs\"\ngh run list --json databaseId\nThrow 'gh issue view 5 says why'";
        let bench = "function gh(...args) {\n  return execFileSync(\"gh\", args, { encoding: \"utf8\" });\n}\nconst run = gh(\"api\", `repos/${REPO}/actions/runs/${id}`);";
        let says = "print('gh issue view 5 --comments shows more')\nx = 'https://github.com/o/r/issues/5'\n";
        for (name, script, command, shell) in [
            ("wait.ps1", wait, "./wait.ps1", Shell::PowerShell),
            ("bench.mjs", bench, "node bench.mjs", Shell::Bash),
            ("a.py", says, "python a.py", Shell::Bash),
            ("a.sh", "gh pr view 5 --json state", "sh a.sh", Shell::Bash),
            (
                "a.py",
                "run([\"gh\", \"pr\", \"view\", str(n), \"--json\", \"state\"])",
                "python a.py",
                Shell::Bash,
            ),
            (
                "a.mjs",
                "execFileSync('gh', ['pr', 'view', String(at[0]), '--json', 'state'], { cwd })",
                "node a.mjs",
                Shell::Bash,
            ),
            (
                "a.sh",
                "gh issue view 5",
                "cat a.sh; bash b.sh",
                Shell::Bash,
            ),
        ] {
            assert_eq!(prints(name, script, command, shell), [], "{command}");
        }
    }
}
