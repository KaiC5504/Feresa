//! Follows a command line through its folders, variables and pipelines to what it would delete.

use std::collections::HashMap;

use super::{Folder, Protected, Whose, parts, refusal};
use crate::commands::{Command, Shell, Word, is_shell, program, split};
use crate::worktrees::path_key;

/// Stands for text the command does not say, such as a variable set elsewhere.
const UNKNOWN: char = '\0';
/// A command in a command in a command is read this deep.
const NESTED: usize = 4;
/// The values read from one word with several variables in it.
const VALUES: usize = 64;

fn slashes(path: &str) -> String {
    path.replace('\\', "/")
}

#[derive(Clone)]
pub(super) struct Reader<'a> {
    protected: &'a Protected,
    shell: Shell,
    /// The folder each subshell around the command is in, the innermost last.
    cwds: Vec<String>,
    /// Where `cd -` goes.
    before: String,
    vars: HashMap<String, Vec<String>>,
    nested: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// The folder or file goes.
    Itself,
    /// The folder stays, without some of its files.
    Inside,
}

/// Where a path leads, each part a pattern in which `*` and `?` stand for others.
enum Place {
    At(Vec<String>),
    /// In a folder the command does not tell.
    Somewhere(Vec<String>),
    /// All of Git Bash's `/tmp`, which it shares between the programs that run.
    SharedTemp,
}

const REMOVE: [&str; 11] = [
    "rm",
    "rmdir",
    "rd",
    "del",
    "erase",
    "unlink",
    "shred",
    "trash",
    "ri",
    "remove-item",
    "trash-put",
];
const MOVE: [&str; 7] = ["mv", "move", "mi", "move-item", "ren", "rni", "rename-item"];
const LIST: [&str; 11] = [
    "ls",
    "dir",
    "gci",
    "get-childitem",
    "find",
    "fd",
    "echo",
    "printf",
    "gi",
    "get-item",
    "resolve-path",
];
/// PowerShell's options whose value is no path to delete.
const VALUED: [&str; 11] = [
    "-filter",
    "-include",
    "-exclude",
    "-erroraction",
    "-ea",
    "-destination",
    "-newname",
    "-stream",
    "-depth",
    "-credential",
    "-property",
];
/// Words and programs that come before the program that does the work.
const BEFORE: [&str; 14] = [
    "then", "do", "else", "elif", "if", "while", "until", "!", "{", "command", "exec", "nohup",
    "time", "builtin",
];

impl<'a> Reader<'a> {
    pub fn new(shell: Shell, cwd: &str, protected: &'a Protected) -> Reader<'a> {
        Reader {
            protected,
            shell,
            cwds: vec![slashes(cwd)],
            before: slashes(cwd),
            vars: HashMap::new(),
            nested: 0,
        }
    }

    pub fn read(&mut self, commands: &[Command]) -> Option<String> {
        for (at, command) in commands.iter().enumerate() {
            let depth = command.depth + 1;
            self.cwds.truncate(depth);
            while self.cwds.len() < depth {
                self.cwds.push(self.cwd().to_owned());
            }
            let fed: Vec<String> = commands[..at]
                .iter()
                .filter(|before| before.pipeline == command.pipeline)
                .flat_map(|before| self.listed(&before.words))
                .collect();
            if let Some(refusal) = self.command(&command.words, &fed) {
                return Some(refusal);
            }
        }
        None
    }

    fn cwd(&self) -> &str {
        self.cwds.last().map_or("", String::as_str)
    }

    /// `fed` holds the paths that come from the commands before it in the pipeline.
    fn command(&mut self, words: &[Word], fed: &[String]) -> Option<String> {
        if self.sets_variable(words) {
            return None;
        }
        let words = self.without_prefix(words);
        let (first, rest) = words.split_first()?;
        let program = program(first);
        let program = program.as_str();
        match program {
            _ if REMOVE.contains(&program) => {
                let mut targets = self.paths(program, rest, fed);
                if targets.is_empty() {
                    targets = fed.to_vec();
                }
                self.any(&targets, Reach::Itself)
            }
            _ if MOVE.contains(&program) => {
                let mut targets = self.paths(program, rest, fed);
                let names_target = rest
                    .iter()
                    .any(|w| matches!(&*w.text.to_lowercase(), "-destination" | "-newname"));
                if targets.len() > 1 && !names_target {
                    targets.pop();
                }
                if targets.is_empty() {
                    targets = fed.to_vec();
                }
                self.any(&targets, Reach::Itself)
            }
            "robocopy" => {
                let has = |names: &[&str]| {
                    rest.iter().any(|w| {
                        names.contains(&w.text.trim_start_matches('/').to_lowercase().as_str())
                    })
                };
                let paths = self.paths(program, rest, fed);
                let emptied = paths.get(1).filter(|_| has(&["mir", "purge"]));
                let moved = paths.first().filter(|_| has(&["move", "mov"]));
                emptied
                    .and_then(|path| self.check(path, Reach::Inside))
                    .or_else(|| moved.and_then(|path| self.check(path, Reach::Itself)))
            }
            "find" => {
                let runs = rest
                    .iter()
                    .position(|w| matches!(&*w.text, "-exec" | "-execdir" | "-ok" | "-okdir"));
                let found = self.listed(&words);
                if rest.iter().any(|w| w.text == "-delete") {
                    return self.any(&found, Reach::Itself);
                }
                runs.and_then(|at| self.command(&rest[at + 1..], &found))
            }
            "cd" | "chdir" | "pushd" | "set-location" | "sl" | "push-location" => {
                let to = self.paths(program, rest, fed);
                let to = match to.as_slice() {
                    [] if rest.iter().any(|w| w.text == "-") => self.before.clone(),
                    [] => "~".into(),
                    [one] => one.clone(),
                    _ => UNKNOWN.into(),
                };
                self.go(&to);
                None
            }
            "popd" | "pop-location" => {
                let back = self.before.clone();
                self.go(&back);
                None
            }
            "git" => self.git(rest, fed),
            "cmd" => {
                let at = rest
                    .iter()
                    .position(|w| matches!(&*w.text.to_lowercase(), "/c" | "/k" | "//c" | "//k"))?;
                match &rest[at + 1..] {
                    [line] => self.nested(&line.text, Shell::PowerShell),
                    words => Reader {
                        shell: Shell::PowerShell,
                        ..self.clone()
                    }
                    .command(words, fed),
                }
            }
            "pwsh" | "powershell" => {
                let at = rest
                    .iter()
                    .position(|w| w.text.to_lowercase().starts_with("-c"))?;
                self.nested(&joined(&rest[at + 1..]), Shell::PowerShell)
            }
            _ if is_shell(program) => {
                let at = rest.iter().position(|w| {
                    w.text.starts_with('-') && !w.text.starts_with("--") && w.text.ends_with('c')
                })?;
                self.nested(&rest.get(at + 1)?.text, Shell::Bash)
            }
            "eval" | "iex" | "invoke-expression" => self.nested(&joined(rest), self.shell),
            _ => None,
        }
    }

    fn nested(&self, line: &str, shell: Shell) -> Option<String> {
        if self.nested == NESTED {
            return None;
        }
        let cwd = self.cwd().to_owned();
        let mut inner = Reader {
            shell,
            before: cwd.clone(),
            cwds: vec![cwd],
            nested: self.nested + 1,
            ..self.clone()
        };
        inner.read(&split(line, shell))
    }

    fn go(&mut self, to: &str) {
        let from = self.cwd().to_owned();
        let to = self.rooted(to);
        if let Some(cwd) = self.cwds.last_mut() {
            *cwd = to;
        }
        self.before = from;
    }

    /// Whether the command only sets a variable, or names the ones a loop goes through.
    fn sets_variable(&mut self, words: &[Word]) -> bool {
        let words = match words {
            [first, rest @ ..]
                if matches!(&*first.text, "for" | "export" | "local" | "declare") =>
            {
                rest
            }
            _ => words,
        };
        let Some(first) = words.first() else {
            return false;
        };
        let name = first.text.trim_start_matches('$');
        let is_name = |name: &str| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        if words.get(1).is_some_and(|word| word.text == "in") && is_name(name) {
            let values = match self.listed(&words[2..]) {
                values if values.is_empty() => self.values(&words[2..], &[]),
                values => values,
            };
            self.vars.insert(name.to_lowercase(), values);
            return true;
        }
        if self.shell == Shell::PowerShell && words.get(1).is_some_and(|word| word.text == "=") {
            let values = self.values(&words[2..], &[]);
            self.vars.insert(name.to_lowercase(), values);
            return true;
        }
        let mut all = true;
        for word in words {
            let set = word.text.trim_start_matches('$').split_once('=');
            let dollar = word.text.starts_with('$');
            let Some((name, value)) = set
                .filter(|(name, _)| is_name(name) && dollar == (self.shell == Shell::PowerShell))
            else {
                all = false;
                break;
            };
            let value = Word {
                text: value.to_owned(),
                open: word.open,
            };
            let values = self.values(&[value], &[]);
            self.vars.insert(name.to_lowercase(), values);
        }
        all
    }

    fn without_prefix<'w>(&self, words: &'w [Word]) -> Vec<Word> {
        let mut words: &'w [Word] = words;
        while let Some((first, rest)) = words.split_first() {
            let name = program(first);
            let valued = match name.as_str() {
                _ if BEFORE.contains(&name.as_str()) => {
                    words = rest;
                    continue;
                }
                "sudo" => "ugpC",
                "env" => "uC",
                "nice" => "n",
                "timeout" => "sk",
                "xargs" => "nIPLdsEa",
                _ if self.shell == Shell::Bash
                    && first.text.split_once('=').is_some_and(|(name, _)| {
                        name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    }) =>
                {
                    words = rest;
                    continue;
                }
                _ => break,
            };
            words = rest;
            while let Some((option, rest)) = words.split_first() {
                let Some(letters) = option.text.strip_prefix('-') else {
                    break;
                };
                let takes = letters.len() == 1 && valued.contains(letters);
                words = if takes {
                    rest.get(1..).unwrap_or(&[])
                } else {
                    rest
                };
            }
            if name == "timeout" {
                words = words.get(1..).unwrap_or(&[]);
            }
        }
        words.to_vec()
    }

    /// The paths among a program's arguments.
    fn paths(&self, program: &str, words: &[Word], fed: &[String]) -> Vec<String> {
        // Git Bash writes cmd's switches with two slashes.
        let switches = self.shell == Shell::PowerShell || program == "robocopy";
        let is_switch = |text: &str| {
            let name = text.trim_start_matches('/');
            let long = program == "robocopy"
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == ':');
            text.starts_with('/') && (name.len() <= 1 || name.chars().nth(1) == Some(':') || long)
        };
        let mut paths = Vec::new();
        let mut words = words.iter();
        while let Some(word) = words.next() {
            let text = word.text.as_str();
            if text == "--" {
                paths.extend(words.cloned());
                break;
            } else if text.starts_with('-') && text.len() > 1 {
                if VALUED.contains(&&*text.to_lowercase()) {
                    words.next();
                }
            } else if text != "-" && text != "}" && !(switches && is_switch(text)) {
                paths.push(word.clone());
            }
        }
        self.values(&paths, fed)
    }

    /// What the words can be once their variables are filled in.
    fn values(&self, words: &[Word], fed: &[String]) -> Vec<String> {
        let mut values = Vec::new();
        for word in words {
            if word.text == "{}" && !fed.is_empty() {
                values.extend(fed.iter().cloned());
                continue;
            }
            for value in self.filled(word, fed) {
                if self.shell == Shell::PowerShell {
                    let parts = value.split(',').map(str::trim);
                    values.extend(parts.filter(|part| !part.is_empty()).map(str::to_owned));
                } else {
                    values.push(value);
                }
            }
        }
        values
    }

    fn filled(&self, word: &Word, fed: &[String]) -> Vec<String> {
        let mut filled = vec![String::new()];
        let mut left = word.text.as_str();
        while let Some(c) = left.chars().next() {
            let after = &left[c.len_utf8()..];
            let (values, rest) = match c {
                '$' if word.open => self.variable(after, fed),
                '%' if self.shell == Shell::PowerShell => match after.split_once('%') {
                    Some((name, rest)) if !name.is_empty() && !name.contains(['/', '\\', ' ']) => {
                        (self.named(name, fed), rest)
                    }
                    _ => (vec!["%".into()], after),
                },
                _ => (vec![c.to_string()], after),
            };
            left = rest;
            filled = filled
                .iter()
                .flat_map(|start| values.iter().map(move |value| format!("{start}{value}")))
                .take(VALUES)
                .collect();
        }
        filled
    }

    /// The values of the variable `text` starts with, after its `$`, and what follows it.
    fn variable<'t>(&self, text: &'t str, fed: &[String]) -> (Vec<String>, &'t str) {
        let unknown = || vec![UNKNOWN.to_string()];
        if let Some(inner) = text.strip_prefix('(') {
            let end = closing(inner, '(', ')');
            let rest = inner.get(end + 1..).unwrap_or_default();
            let inner = inner[..end].trim();
            let values = match inner.strip_prefix('$') {
                Some(variable) => self.variable(variable, fed).0,
                None if matches!(inner, "pwd" | "Get-Location") => vec![self.cwd().to_owned()],
                None => unknown(),
            };
            return (values, rest);
        }
        let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let name_of = |text: &str| {
            let env = text
                .get(..4)
                .filter(|start| start.eq_ignore_ascii_case("env:"));
            let start = env.map_or(0, str::len);
            let end = text[start..].find(|c| !is_name(c));
            (start, end.map_or(text.len(), |end| start + end))
        };
        if let Some(inner) = text.strip_prefix('{') {
            let close = closing(inner, '{', '}');
            let (start, end) = name_of(inner);
            let rest = inner.get(close + 1..).unwrap_or_default();
            return (self.named(&inner[start..end], fed), rest);
        }
        let (start, end) = name_of(text);
        if start == end {
            // `$@`, `$?` and the like.
            let rest = text.char_indices().nth(1).map_or("", |(at, _)| &text[at..]);
            return (unknown(), rest);
        }
        let mut values = self.named(&text[start..end], fed);
        let mut rest = &text[end..];
        if self.shell == Shell::PowerShell {
            for property in [".FullName", ".Path", ".PSPath"] {
                if let Some(start) = rest.get(..property.len())
                    && start.eq_ignore_ascii_case(property)
                {
                    rest = &rest[property.len()..];
                }
            }
            if let Some(after) = rest.strip_prefix(".Name") {
                (values, rest) = (unknown(), after);
            }
        }
        (values, rest)
    }

    fn named(&self, name: &str, fed: &[String]) -> Vec<String> {
        let name = name.to_lowercase();
        if name == "_" && !fed.is_empty() {
            return fed.to_vec();
        }
        if let Some(values) = self.vars.get(&name) {
            return values.clone();
        }
        let value = match name.as_str() {
            "temp" | "tmp" | "claude_code_tmpdir" if self.protected.temp.is_some() => self
                .protected
                .temp
                .as_ref()
                .map(|temp| temp.to_string_lossy().into_owned()),
            "pwd" => Some(self.cwd().to_owned()),
            "home" => home(),
            _ => std::env::var(&name).ok(),
        };
        vec![value.unwrap_or_else(|| UNKNOWN.into())]
    }

    /// The paths a command prints, for the ones after it in its pipeline.
    fn listed(&self, words: &[Word]) -> Vec<String> {
        let words = self.without_prefix(words);
        let Some((first, rest)) = words.split_first() else {
            return Vec::new();
        };
        let program = program(first);
        let program = program.as_str();
        if program == "git" {
            let lists = rest
                .windows(2)
                .any(|pair| pair[0].text == "worktree" && pair[1].text == "list");
            let folders = self.protected.folders.iter().filter(|_| lists);
            return folders
                .map(|folder| slashes(&folder.path.to_string_lossy()))
                .collect();
        }
        if !LIST.contains(&program) {
            return Vec::new();
        }
        let rest = if program == "find" {
            let paths = rest
                .iter()
                .position(|w| w.text.starts_with(['-', '(', '!']))
                .unwrap_or(rest.len());
            &rest[..paths]
        } else {
            rest
        };
        let itself = matches!(
            program,
            "echo" | "printf" | "gi" | "get-item" | "resolve-path"
        ) || program == "ls"
            && rest.iter().any(|w| {
                w.text.starts_with('-') && !w.text.starts_with("--") && w.text.contains('d')
            });
        let mut paths = self.paths(program, rest, &[]);
        if paths.is_empty() && !itself {
            paths.push(".".into());
        }
        paths
            .into_iter()
            .map(|path| {
                if itself || path.contains(['*', '?']) {
                    path
                } else {
                    format!("{path}/*")
                }
            })
            .collect()
    }

    fn git(&self, words: &[Word], fed: &[String]) -> Option<String> {
        let mut at_folder = self.cwd().to_owned();
        let mut words = words;
        let (sub, rest) = loop {
            let (first, rest) = words.split_first()?;
            match first.text.as_str() {
                "-C" | "--work-tree" => {
                    let folder = self.values(rest.get(..1)?, fed);
                    at_folder = match folder.as_slice() {
                        [one] => self.rooted_in(&at_folder, one),
                        _ => UNKNOWN.into(),
                    };
                    words = &rest[1..];
                }
                "-c" | "--git-dir" | "--namespace" | "--exec-path" => {
                    words = rest.get(1..)?;
                }
                option if option.starts_with('-') => words = rest,
                sub => break (sub, rest),
            }
        };
        let short = |letters: &str| {
            rest.iter()
                .take_while(|w| w.text != "--")
                .filter(|w| w.text.starts_with('-') && !w.text.starts_with("--"))
                .flat_map(|w| w.text.chars().skip(1))
                .filter(|c| letters.contains(*c))
                .count()
        };
        let long = |names: &[&str]| rest.iter().any(|w| names.contains(&&*w.text));
        let named = || -> Vec<String> {
            let names = rest.iter().filter(|w| !w.text.starts_with('-'));
            self.values(&names.cloned().collect::<Vec<_>>(), fed)
        };
        let work_goes = match sub {
            "worktree" => {
                let (action, rest) = rest.split_first()?;
                let mut paths = self.paths("git", rest, fed);
                match action.text.as_str() {
                    "remove" if paths.is_empty() => paths = fed.to_vec(),
                    "remove" => {}
                    "move" => paths.truncate(1),
                    _ => return None,
                }
                let paths: Vec<String> = paths
                    .iter()
                    .map(|p| self.rooted_in(&at_folder, p))
                    .collect();
                return self.any(&paths, Reach::Itself);
            }
            "branch" => {
                let deletes = short("dD") > 0 || long(&["--delete"]);
                let moves = short("mMC") > 0 || long(&["--move"]);
                if !deletes && !moves && short("f") == 0 && !long(&["--force"]) {
                    return None;
                }
                let mut names = named();
                if !deletes && !moves {
                    names.truncate(1);
                }
                return self.branches(&names);
            }
            "push" => {
                let deletes = short("d") > 0 || long(&["--delete"]);
                let mut names = named();
                names.drain(..names.len().min(1));
                if !deletes {
                    names.retain(|name| name.starts_with(':'));
                    if names.is_empty() {
                        return None;
                    }
                }
                return self.branches(&names);
            }
            "update-ref" if short("d") > 0 => return self.branches(&named()),
            "clean" => {
                if short("n") > 0 || long(&["--dry-run"]) {
                    return None;
                }
                // Forced twice, it also deletes the worktrees and clones inside the folder.
                if short("f") > 1
                    && let Some(refusal) = self.check(&format!("{at_folder}/*"), Reach::Itself)
                {
                    return Some(refusal);
                }
                true
            }
            "reset" => long(&["--hard"]),
            "checkout" => short("f") > 0 || long(&["--", ".", "--force"]),
            "switch" => short("f") > 0 || long(&["--force", "--discard-changes"]),
            "restore" => {
                short("S") == 0 && !long(&["--staged"]) || short("W") > 0 || long(&["--worktree"])
            }
            "rm" => !long(&["--cached"]),
            _ => false,
        };
        if work_goes {
            self.check(&at_folder, Reach::Inside)
        } else {
            None
        }
    }

    fn branches(&self, names: &[String]) -> Option<String> {
        if self.protected.branches.is_empty() {
            return None;
        }
        if names.is_empty() || names.iter().any(|name| name.contains([UNKNOWN, '*'])) {
            return Some(
                "Feresa stopped this: it does not say which branches it deletes, and some belong to other sessions. Name each branch."
                    .into(),
            );
        }
        names.iter().find_map(|name| {
            let name = name.trim_start_matches(':');
            let name = name.strip_prefix("refs/heads/").unwrap_or(name);
            let mut theirs = self.protected.branches.iter();
            let taken = theirs.find(|one| one.eq_ignore_ascii_case(name))?;
            Some(refusal(&format!(
                "the branch {taken} belongs to another session"
            )))
        })
    }

    fn any(&self, paths: &[String], reach: Reach) -> Option<String> {
        paths.iter().find_map(|path| self.check(path, reach))
    }

    fn check(&self, path: &str, reach: Reach) -> Option<String> {
        let target = match self.place(path) {
            Place::At(target) => target,
            Place::Somewhere(target) => return self.check_name(target.first()?),
            Place::SharedTemp => {
                return Some(
                    "Feresa stopped this: /tmp can hold other sessions' files. Name what to remove in it."
                        .into(),
                );
            }
        };
        let hit = self.protected.folders.iter().find(|folder| {
            let same = folder.parts.iter().zip(&target);
            if !same.into_iter().all(|(part, pattern)| fits(pattern, part)) {
                return false;
            }
            let holds = target.len() <= folder.parts.len();
            let is_in = target.len() >= folder.parts.len();
            let nothing_inside = matches!(folder.whose, Whose::Project | Whose::Session);
            match reach {
                Reach::Itself if holds => true,
                Reach::Itself => nothing_inside && !self.in_own(&target, folder),
                Reach::Inside => {
                    is_in
                        && (nothing_inside || holds && folder.whose == Whose::Unknown)
                        && !self.in_own(&target, folder)
                }
            }
        });
        hit.map(Folder::refusal)
    }

    /// Whether the target is in a folder of the session's own that is inside the protected one.
    fn in_own(&self, target: &[String], folder: &Folder) -> bool {
        self.protected.own.iter().any(|own| {
            let own = parts(own);
            own.starts_with(&folder.parts) && target.starts_with(&own)
        })
    }

    /// For a path in a folder nobody can tell: its first name can still be another session's.
    fn check_name(&self, name: &str) -> Option<String> {
        let ends = |parts: &[String]| parts.last().is_some_and(|last| last == name);
        if self.protected.own.iter().any(|own| ends(&parts(own))) {
            return None;
        }
        let mut theirs = self.protected.folders.iter();
        theirs
            .find(|folder| folder.whose == Whose::Session && ends(&folder.parts))
            .map(Folder::refusal)
    }

    fn rooted(&self, path: &str) -> String {
        self.rooted_in(self.cwd(), path)
    }

    /// The path from the root of its drive, as far as it can be told.
    fn rooted_in(&self, folder: &str, path: &str) -> String {
        let path = slashes(path);
        if path == "~" || path.starts_with("~/") {
            let home = home().unwrap_or_else(|| UNKNOWN.into());
            return format!("{}{}", slashes(&home), &path[1..]);
        }
        let on_a_drive = path.as_bytes().get(1) == Some(&b':');
        if on_a_drive || path.starts_with(['/', UNKNOWN]) {
            path
        } else {
            format!("{folder}/{path}")
        }
    }

    fn place(&self, path: &str) -> Place {
        let path = self.rooted(path).to_lowercase();
        let path = path.strip_prefix("//?/").unwrap_or(&path);
        let path = patterned(path);
        let mut known = !path.starts_with(UNKNOWN);
        let mut shared_temp = false;
        let path = match path.strip_prefix('/') {
            Some(rest) if self.shell == Shell::Bash => {
                let (first, below) = rest.split_once('/').unwrap_or((rest, ""));
                let drive = first.len() == 1 && first.as_bytes()[0].is_ascii_alphabetic();
                if drive {
                    format!("{first}:/{below}")
                } else if first == "tmp" {
                    (known, shared_temp) = (false, true);
                    below.to_owned()
                } else {
                    rest.to_owned()
                }
            }
            Some(rest) if !rest.starts_with('/') => {
                let drive = self.cwd().get(..2).unwrap_or_default().to_lowercase();
                format!("{drive}/{rest}")
            }
            _ => path,
        };
        let mut target: Vec<String> = Vec::new();
        for (at, part) in path.split('/').enumerate() {
            match part {
                "" | "." => {}
                ".." if known && target.len() <= 1 => {}
                ".." => {
                    target.pop();
                }
                _ if at == 0 && part.chars().all(|c| c == UNKNOWN) => {}
                _ => target.push(part.replace(UNKNOWN, "*")),
            }
        }
        if shared_temp
            && target
                .first()
                .is_none_or(|part| part.chars().all(|c| c == '*'))
        {
            return Place::SharedTemp;
        }
        if known {
            Place::At(as_on_disk(target))
        } else {
            Place::Somewhere(target)
        }
    }
}

fn joined(words: &[Word]) -> String {
    let words: Vec<&str> = words.iter().map(|word| word.text.as_str()).collect();
    words.join(" ")
}

fn home() -> Option<String> {
    std::env::var("USERPROFILE").ok()
}

/// Where the bracket that is open at the start of the text closes.
fn closing(text: &str, open: char, close: char) -> usize {
    let mut depth = 1;
    for (at, c) in text.char_indices() {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
        }
        if depth == 0 {
            return at;
        }
    }
    text.len()
}

/// Writes `[ab]` as `?` and `{a,b}` as `*`, which stand for as much and more.
fn patterned(path: &str) -> String {
    let mut out = String::new();
    let mut left = path;
    while let Some(c) = left.chars().next() {
        left = &left[c.len_utf8()..];
        let (close, sign) = match c {
            '[' => (']', '?'),
            '{' => ('}', '*'),
            _ => {
                out.push(c);
                continue;
            }
        };
        let end = closing(left, c, close);
        if end == left.len() {
            out.push(c);
        } else {
            out.push(sign);
            left = &left[end + 1..];
        }
    }
    out
}

/// Spells the part of the path that is there as `path_key` does, which follows links and short
/// names.
fn as_on_disk(target: Vec<String>) -> Vec<String> {
    let plain = target
        .iter()
        .position(|part| part.contains(['*', '?']))
        .unwrap_or(target.len());
    for there in (2..=plain).rev() {
        let path = target[..there].join("/");
        if let Ok(real) = dunce::canonicalize(&path) {
            let mut real = parts(&path_key(&real));
            real.extend_from_slice(&target[there..]);
            return real;
        }
    }
    target
}

fn fits(pattern: &str, text: &str) -> bool {
    let (pattern, text): (Vec<char>, Vec<char>) =
        (pattern.chars().collect(), text.chars().collect());
    let (mut p, mut t) = (0, 0);
    let mut star = None;
    while t < text.len() {
        if pattern.get(p) == Some(&'*') {
            star = Some((p, t));
            p += 1;
        } else if pattern.get(p).is_some_and(|c| *c == '?' || *c == text[t]) {
            p += 1;
            t += 1;
        } else if let Some((at, from)) = star {
            star = Some((at, from + 1));
            p = at + 1;
            t = from + 1;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}
