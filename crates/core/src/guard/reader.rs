//! Follows a command line through its folders, variables and pipelines to what it would delete or open.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;

use super::instead::OPENERS;
use super::saved::Line;
use super::{Folder, Protected, Whose, left_there, parts, refusal};
use crate::commands::{Command, Shell, Way, Word, is_shell, program, split, worktree_added};
use crate::worktrees::path_key;

/// Stands for text the command does not say, such as a variable set elsewhere.
pub(super) const UNKNOWN: char = '\0';
/// Stands for a `[` in quotes, which is part of a name and begins no pattern.
const BRACKET: char = '\u{1}';
/// A command in a command in a command is read this deep.
const NESTED: usize = 4;
/// The values read from one word with several variables in it.
const VALUES: usize = 64;

/// The names a regular expression for a whole path allows in its last part: how they begin, and
/// `*`. Any name where that is not plain.
fn named_by(regex: &str) -> String {
    let (folder, name) = regex.rsplit_once('/').unwrap_or(("", regex));
    // In a choice or a set, the last slash need not come before the name.
    if regex.contains(['|', '(']) || folder.contains('[') {
        return "*".into();
    }
    let mut start = String::new();
    let mut left = name;
    while let Some(c) = left.chars().next() {
        let (c, rest) = match left.strip_prefix("\\.") {
            Some(rest) => ('.', rest),
            None if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ') => {
                (c, &left[c.len_utf8()..])
            }
            None => break,
        };
        // One that can be there any number of times can be missing too.
        if rest.trim_start_matches('\\').starts_with(['*', '?', '{']) {
            break;
        }
        start.push(c);
        left = rest;
    }
    start + "*"
}

fn slashes(path: &str) -> String {
    path.replace('\\', "/")
}

#[derive(Clone)]
pub(super) struct Reader<'a> {
    pub(super) protected: &'a Protected,
    pub(super) shell: Shell,
    /// The folder of the shell and of each subshell around the command, the innermost last.
    cwds: Vec<String>,
    /// Those subshells.
    within: Vec<usize>,
    /// What a `read` gets whose input the text has only after it.
    unfed: Vec<String>,
    /// Where `cd -` goes.
    before: String,
    vars: HashMap<String, Vec<String>>,
    /// The names of the functions it defines, whose own commands are read where they stand.
    pub(super) functions: HashSet<String>,
    /// The ones of them that are surely functions, as the first can also be a lone command.
    pub(super) made: HashSet<String>,
    nested: usize,
    /// What the command gets to read.
    input: String,
    pub(super) line: Line,
}

/// The function that `name() { …` or `function name { …` begins. The first reads as a lone word.
fn defined(command: &Command) -> Option<String> {
    let name = match &command.words[..] {
        [name] if !name.text.contains(['/', '\\', '.']) => name,
        [function, name, ..] if function.text == "function" => name,
        _ => return None,
    };
    Some(name.text.trim_end_matches("()").to_owned())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// The folder or file goes.
    Itself,
    /// It goes to another place or name.
    Moved,
    /// It gets a name nothing has yet, in the folder it is in.
    Renamed,
    /// The folder stays, without some of its files.
    Inside,
}

/// Where a path leads, each part a pattern in which `*` and `?` stand for others.
pub(super) enum Place {
    At(Vec<String>),
    /// In a folder the command does not tell.
    Somewhere(Vec<String>),
    /// In Git Bash's `/tmp`, which it shares between the programs that run.
    InTmp(Vec<String>),
}

const ALL_OF_TMP: &str =
    "Feresa stopped this: /tmp can hold other sessions' files. Name what to remove in it.";
const ALL_OF_TMP_MOVED: &str =
    "Feresa stopped this: /tmp can hold other sessions' files. Name what to move in it.";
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
/// What can name a file before a move makes it, and leaves none there.
const MAKE_NOTHING: [&str; 17] = [
    "[",
    "[[",
    "test",
    "test-path",
    "ls",
    "dir",
    "gci",
    "get-childitem",
    "stat",
    "file",
    "cat",
    "echo",
    "printf",
    "cd",
    "pushd",
    "set-location",
    "push-location",
];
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
            within: Vec::new(),
            unfed: Vec::new(),
            before: slashes(cwd),
            vars: HashMap::new(),
            functions: HashSet::new(),
            made: HashSet::new(),
            nested: 0,
            input: String::new(),
            line: Line::default(),
        }
    }

    pub fn read(&mut self, commands: &[Command]) -> Option<String> {
        let lists = commands.iter().filter(|c| lists_worktrees(&c.words));
        self.unfed = lists.flat_map(|c| self.listed(&c.words)).collect();
        self.functions.extend(commands.iter().filter_map(defined));
        let made = commands.iter().filter(|command| {
            let first = command.words.first().map_or("", |word| &word.text);
            first.ends_with("()") || first == "function"
        });
        self.made.extend(made.filter_map(defined));
        // All are read, for every folder they would delete.
        let refusals = (0..commands.len()).filter_map(|at| self.step(commands, at));
        refusals.reduce(|first, _| first)
    }

    pub(super) fn step(&mut self, commands: &[Command], at: usize) -> Option<String> {
        let command = &commands[at];
        let same = self.within.iter().zip(&command.within);
        let same = same.take_while(|(a, b)| a == b).count();
        self.within.truncate(same);
        self.cwds.truncate(same + 1);
        for subshell in &command.within[same..] {
            self.within.push(*subshell);
            self.cwds.push(self.cwd().to_owned());
        }
        let fed: Vec<String> = commands[..at]
            .iter()
            .filter(|before| before.pipeline == command.pipeline)
            .flat_map(|before| self.listed(&before.words))
            .collect();
        self.input = self.read_by(commands, at);
        self.begins(command);
        self.redirects(command, false);
        let refusal = self
            .stops_by_name(commands, at)
            .or_else(|| self.command(&command.words, &fed));
        self.redirects(command, true);
        self.keep_named(command);
        refusal
    }

    pub(super) fn sets(&mut self, name: &str, value: &str) {
        self.vars.insert(name.to_owned(), vec![value.to_owned()]);
    }

    /// The text the command reads, as far as the ones before it in the pipeline tell.
    fn read_by(&self, commands: &[Command], at: usize) -> String {
        let command = &commands[at];
        let mut texts = Vec::new();
        for before in commands[..=at]
            .iter()
            .filter(|it| it.pipeline == command.pipeline)
        {
            texts.push(before.input.clone());
            let said = match before.words.split_first() {
                Some((first, rest)) if matches!(&*program(first), "echo" | "printf") => rest,
                Some((first, _)) if first.quoted || first.text.starts_with('$') => &before.words,
                _ => continue,
            };
            texts.extend(said.iter().map(|word| self.first_value(word)));
        }
        texts.join("\n")
    }

    /// The worktrees the commands add, as far as their text and the variables they set tell.
    pub fn adds(&mut self, commands: &[Command]) -> Vec<Added> {
        let mut adds = Vec::new();
        for (at, command) in commands.iter().enumerate() {
            if let Some((folder, branch)) = worktree_added(&command.words) {
                let folders = self.names(folder, last_name);
                for branch in self.names(branch, |name| name) {
                    adds.extend(folders.iter().map(|folder| Added {
                        folder: folder.clone(),
                        branch: branch.clone(),
                    }));
                }
            }
            self.step(commands, at);
        }
        adds
    }

    pub fn folders(&mut self, commands: &[Command]) -> Vec<String> {
        let mut folders = Vec::new();
        for (at, command) in commands.iter().enumerate() {
            self.step(commands, at);
            let words = self.without_prefix(&command.words);
            let git = words
                .split_first()
                .filter(|(first, _)| program(first) == "git");
            let folder = git.and_then(|(_, rest)| Some(self.git_at(rest, &[])?.0));
            let folder = folder.unwrap_or_else(|| self.cwd().to_owned());
            folders.extend(match self.place(&folder) {
                Place::At(parts) => Some(parts.join("/")),
                Place::InTmp(parts) => {
                    let tmp = path_key(&self.protected.tmp);
                    Some(format!("{tmp}/{}", parts.join("/")))
                }
                Place::Somewhere(_) => None,
            });
        }
        folders
    }

    /// Each name the word can be, `None` for one the text does not tell.
    fn names(&self, word: Option<&Word>, part: fn(&str) -> &str) -> Vec<Option<String>> {
        let Some(word) = word else {
            return vec![None];
        };
        let names = self.filled(word, &[]);
        let told =
            |name: &str| !matches!(name, "" | "." | "..") && !name.contains([UNKNOWN, '*', '?']);
        let names = names.iter().map(|name| part(name));
        names
            .map(|name| told(name).then(|| name.to_owned()))
            .collect()
    }

    /// What the command that is looked at reads.
    pub(super) fn input(&self) -> &str {
        &self.input
    }

    pub(super) fn cwd(&self) -> &str {
        self.cwds.last().map_or("", String::as_str)
    }

    /// `fed` holds the paths that come from the commands before it in the pipeline.
    fn command(&mut self, words: &[Word], fed: &[String]) -> Option<String> {
        if let Some((name, value)) = self.assignment(words) {
            let values = self.value_of(&value);
            self.vars.insert(name, values);
            return match value.first() {
                Some(first) if !is_text(first) => self.command(&value, &[]),
                _ => None,
            };
        }
        if self.sets_variable(words) {
            return None;
        }
        let all = words;
        let mut words = self.without_prefix(all);
        let (before, after) = all.split_at(all.len() - words.len());
        let adds = before.iter().any(|word| program(word) == "xargs");
        // What `xargs` adds can be the item that GitHub CLI is asked for.
        if adds && after.first().is_some_and(|word| program(word) == "gh") {
            words.push(Word {
                text: UNKNOWN.into(),
                ..Word::default()
            });
        }
        let (first, rest) = words.split_first()?;
        let program = program(first);
        let program = program.as_str();
        self.looks_at(first, program, rest, fed);
        // What of it is somebody's is only known later.
        if matches!(program, "gh" | "curl" | "wget" | "iwr" | "irm")
            || program.starts_with("invoke-")
        {
            self.has_printed();
        }
        self.script_prints(first, program, rest);
        self.uses_files(first, program, rest, if adds { fed } else { &[] });
        let or_fed = |targets: Vec<String>| match targets.is_empty() {
            true => fed.to_vec(),
            false => targets,
        };
        match program {
            _ if REMOVE.contains(&program) => {
                self.any(&or_fed(self.paths(program, rest, fed)), Reach::Itself)
            }
            _ if MOVE.contains(&program) => {
                let (from, to) = self.move_ends(program, rest);
                let alone = !adds && fed.is_empty();
                let reach = match (from.as_slice(), to) {
                    ([from], Some(to)) if alone && self.renames(program, from, &to) => {
                        Reach::Renamed
                    }
                    _ => Reach::Moved,
                };
                self.any(&or_fed(self.values(&from, fed)), reach)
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
                    .or_else(|| moved.and_then(|path| self.check(path, Reach::Moved)))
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
            "read" => {
                let values = match (fed, self.unfed.as_slice()) {
                    ([], []) => vec![UNKNOWN.to_string()],
                    ([], unfed) => unfed.to_vec(),
                    (fed, _) => fed.to_vec(),
                };
                for name in rest.iter().filter(|w| !w.text.starts_with('-')) {
                    self.vars.insert(name.text.to_lowercase(), values.clone());
                }
                None
            }
            "git" => self.git(rest, fed),
            "ssh" => self.on_mac(rest, &self.input),
            "gh" => self.gh(rest).or_else(|| self.merges(rest)),
            _ if OPENERS.contains(&program) => self
                .opens_page(program, rest, fed)
                .or_else(|| self.opens_app(program, rest)),
            "cmd" => {
                let at = rest
                    .iter()
                    .position(|w| matches!(&*w.text.to_lowercase(), "/c" | "/k" | "//c" | "//k"))?;
                match &rest[at + 1..] {
                    [line] => {
                        let mut commands = split(&line.text, Shell::PowerShell);
                        // To cmd a quoted program is no text.
                        let firsts = commands.iter_mut().filter_map(|it| it.words.first_mut());
                        firsts.for_each(|first| first.called = true);
                        self.inner(&commands, Shell::PowerShell)
                    }
                    words => {
                        let mut words = words.to_vec();
                        words.iter_mut().take(1).for_each(|it| it.called = true);
                        Reader {
                            shell: Shell::PowerShell,
                            ..self.clone()
                        }
                        .command(&words, fed)
                    }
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
            "curl" | "wget" | "iwr" | "irm" | "invoke-webrequest" | "invoke-restmethod" => self
                .fetches(rest, fed)
                .or_else(|| self.runs_app(first, rest)),
            "eval" | "iex" | "invoke-expression" => self.nested(&joined(rest), self.shell),
            _ => self.runs_app(first, rest),
        }
    }

    fn nested(&self, line: &str, shell: Shell) -> Option<String> {
        self.inner(&split(line, shell), shell)
    }

    fn inner(&self, commands: &[Command], shell: Shell) -> Option<String> {
        if self.nested == NESTED {
            return None;
        }
        let cwd = self.cwd().to_owned();
        let mut inner = Reader {
            shell,
            before: cwd.clone(),
            cwds: vec![cwd],
            within: Vec::new(),
            nested: self.nested + 1,
            line: self.line_within(),
            ..self.clone()
        };
        inner.read(commands)
    }

    fn go(&mut self, to: &str) {
        let to = self.rooted(to);
        if let Some(cwd) = self.cwds.last_mut() {
            self.before = std::mem::replace(cwd, to);
        }
    }

    /// PowerShell's `$name = …`: the name, and what it is set to.
    fn assignment(&self, words: &[Word]) -> Option<(String, Vec<Word>)> {
        let (first, rest) = words.split_first()?;
        if self.shell != Shell::PowerShell || first.quoted {
            return None;
        }
        let text = first.text.strip_prefix('$')?;
        let (name, value) = match text.split_once('=') {
            Some((name, value)) => {
                let value = Word {
                    text: value.to_owned(),
                    // Whether it began with a quote is not known; a text has no words after it.
                    quoted: rest.is_empty() || value.ends_with(','),
                    open: first.open,
                    called: false,
                };
                let value = (!value.text.is_empty()).then_some(value);
                (
                    name,
                    value.into_iter().chain(rest.iter().cloned()).collect(),
                )
            }
            None => match rest.split_first()? {
                (sign, value) if sign.text == "=" => (text, value.to_vec()),
                _ => return None,
            },
        };
        is_name(name).then(|| (name.to_lowercase(), value))
    }

    /// What PowerShell gets from words that are a text, a variable or a command.
    fn value_of(&self, words: &[Word]) -> Vec<String> {
        let found = self.listed(words);
        match words {
            _ if !found.is_empty() => found,
            [one] => self.values(std::slice::from_ref(one), &[]),
            _ => vec![UNKNOWN.to_string()],
        }
    }

    /// The texts of `'a', 'b'` and of `$a + 'b'`; nothing for other sums.
    fn texts(&self, words: &[Word]) -> Vec<String> {
        let joins = words.iter().skip(1).step_by(2).all(|word| word.text == "+");
        if words.len() > 2 && joins {
            let parts = words.iter().step_by(2).map(|word| self.filled(word, &[]));
            return parts.reduce(|a, b| product(&a, "", &b)).unwrap_or_default();
        }
        let lists = words
            .windows(2)
            .all(|pair| pair[0].text.ends_with(',') || pair[1].text.starts_with(','));
        if lists {
            self.values(words, &[])
        } else {
            Vec::new()
        }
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
        if words.get(1).is_some_and(|word| word.text == "in") && is_name(name) {
            let values = if self.shell == Shell::PowerShell {
                self.value_of(&words[2..])
            } else {
                self.values(&words[2..], &[])
            };
            self.vars.insert(name.to_lowercase(), values);
            return true;
        }
        for word in words {
            let set = word.text.split_once('=');
            let set = set.filter(|(name, _)| is_name(name) && self.shell == Shell::Bash);
            let Some((name, value)) = set else {
                return false;
            };
            let value = Word {
                text: value.to_owned(),
                ..word.clone()
            };
            let values = self.values(&[value], &[]);
            self.vars.insert(name.to_lowercase(), values);
        }
        true
    }

    pub(super) fn without_prefix<'w>(&self, words: &'w [Word]) -> Vec<Word> {
        let mut words: &'w [Word] = words;
        while let Some((first, rest)) = words.split_first() {
            let name = program(first);
            let is_set = |(name, _): (&str, &str)| {
                let mut letters = name.chars();
                letters.all(|c| c.is_ascii_alphanumeric() || c == '_')
            };
            let sets = self.shell == Shell::Bash && first.text.split_once('=').is_some_and(is_set);
            let valued = match name.as_str() {
                "sudo" => "ugpC",
                "env" => "uC",
                "nice" => "n",
                "timeout" => "sk",
                "xargs" => "nIPLdsEa",
                name if sets || BEFORE.contains(&name) => {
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
    pub(super) fn paths(&self, program: &str, words: &[Word], fed: &[String]) -> Vec<String> {
        self.values(&self.operands(program, words), fed)
    }

    fn operands(&self, program: &str, words: &[Word]) -> Vec<Word> {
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
        paths
    }

    /// What a program of `MOVE` moves, and the new path or name; none for a folder that `mv -t`
    /// puts them in.
    fn move_ends(&self, program: &str, words: &[Word]) -> (Vec<Word>, Option<Word>) {
        let powershell = self.shell == Shell::PowerShell;
        let mut words = words.to_vec();
        let target = words
            .iter()
            .enumerate()
            .find_map(|(at, word)| Some((at, target_option(&word.text, powershell)?)));
        if let Some((at, takes)) = target {
            let to = words.drain(at..words.len().min(at + takes)).nth(1);
            let to = to.filter(|_| powershell);
            return (self.operands(program, &words), to);
        }
        let mut from = self.operands(program, &words);
        let to = if from.len() > 1 { from.pop() } else { None };
        (from, to)
    }

    /// Whether what is there only gets another name in its folder, one that nothing has.
    fn renames(&self, program: &str, from: &Word, to: &Word) -> bool {
        let (Some(from), Some(mut to)) = (self.told(from), self.told(to)) else {
            return false;
        };
        if matches!(program, "ren" | "rni" | "rename-item") && !to.contains(['/', '\\']) {
            to = format!("{from}/../{to}");
        }
        let (Some(from), Some(to)) = (self.entry(&from), self.entry(&to)) else {
            return false;
        };
        let on_disk = |entry: &[String]| std::fs::symlink_metadata(entry.join("/"));
        let mut renamed = self.protected.renamed.borrow_mut();
        // This finds a folder wrongly read from the text too: what is moved is not in it.
        let is_there = on_disk(&from).is_ok() || renamed.iter().any(|(_, to)| *to == from);
        // Another spelling of the same name is no other file.
        let is_free = from == to
            || matches!(on_disk(&to), Err(err) if err.kind() == ErrorKind::NotFound)
                && !renamed
                    .iter()
                    .any(|(before, taken)| to.starts_with(taken) && *before != from)
                && !self.names_before(&to);
        let renames = is_there && is_free && from[..from.len() - 1] == to[..to.len() - 1];
        if renames {
            renamed.push((from, to));
        }
        renames
    }

    /// Whether an earlier command names the path or one in it, and so can have made it.
    fn names_before(&self, path: &[String]) -> bool {
        let named = self.protected.named.borrow();
        named.iter().any(|named| {
            let named = as_on_disk(named.clone());
            let mut same = named.iter().zip(path);
            named.len() >= path.len() && same.all(|(pattern, part)| fits(pattern, part))
        })
    }

    /// Keeps the paths a command names that can make files.
    fn keep_named(&self, command: &Command) {
        let words = self.without_prefix(&command.words);
        let makes = words
            .split_first()
            .filter(|(first, _)| !MAKE_NOTHING.contains(&&*program(first)));
        let words = makes.map_or(&[][..], |(_, rest)| rest).iter();
        let files = command.files.iter().filter(|(way, _)| *way != Way::From);
        let mut named = self.protected.named.borrow_mut();
        for word in words.chain(files.map(|(_, file)| file)) {
            for value in self.values(std::slice::from_ref(word), &[]) {
                if let Place::At(path) = self.written(&value) {
                    named.push(path);
                }
            }
        }
    }

    /// The path the word surely is. Its last name has to be written out.
    fn told(&self, word: &Word) -> Option<String> {
        let name = last_name(&word.text);
        let mut values = self.values(std::slice::from_ref(word), &[]);
        let value = values.pop().filter(|_| values.is_empty())?;
        // `${name%…}` and the like change what the variable holds.
        let whole = word.text.split("${").skip(1).all(|after| {
            let inner = after.split_once('}').map_or("", |(inner, _)| inner);
            is_name(inner.trim_start_matches("env:"))
        });
        let is_told = !word.open || whole && !name.contains('$');
        if !is_told || last_name(&value) != name {
            return None;
        }
        Some(if word.quoted {
            value.replace('[', &BRACKET.to_string())
        } else {
            value
        })
    }

    /// The path as it is on the disk, but for a link that it names itself.
    fn entry(&self, path: &str) -> Option<Vec<String>> {
        let Place::At(mut entry) = self.written(path) else {
            return None;
        };
        if entry.iter().any(|part| part.contains(['*', '?'])) {
            return None;
        }
        for part in &mut entry {
            *part = part.replace(BRACKET, "[");
        }
        let name = entry.pop().filter(|name| !name.contains(':'))?;
        entry = as_on_disk(entry);
        entry.push(name);
        Some(entry)
    }

    /// What the words can be once their variables are filled in.
    pub(super) fn values(&self, words: &[Word], fed: &[String]) -> Vec<String> {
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

    /// What the word is, or one of what it can be.
    pub(super) fn first_value(&self, word: &Word) -> String {
        self.filled(word, &[])
            .into_iter()
            .next()
            .unwrap_or_default()
    }

    pub(super) fn filled(&self, word: &Word, fed: &[String]) -> Vec<String> {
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
        let without_property = |rest: &'t str| {
            let found = [".FullName", ".Path", ".PSPath"].iter().find(|property| {
                self.shell == Shell::PowerShell
                    && rest
                        .get(..property.len())
                        .is_some_and(|start| start.eq_ignore_ascii_case(property))
            });
            &rest[found.map_or(0, |property| property.len())..]
        };
        if let Some(inner) = text.strip_prefix('(') {
            let end = closing(inner, '(', ')');
            let rest = inner.get(end + 1..).unwrap_or_default();
            let inner = inner[..end].trim();
            let values = match inner.strip_prefix('$') {
                Some(variable) if is_name(variable) => self.variable(variable, fed).0,
                _ => self.output(inner),
            };
            return (values, without_property(rest));
        }
        let in_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let name_of = |text: &str| {
            let env = text
                .get(..4)
                .filter(|start| start.eq_ignore_ascii_case("env:"));
            let start = env.map_or(0, str::len);
            let end = text[start..].find(|c| !in_name(c));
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
        let mut rest = without_property(&text[end..]);
        if self.shell == Shell::PowerShell
            && let Some(after) = rest.strip_prefix(".Name")
        {
            (values, rest) = (unknown(), after);
        }
        (values, rest)
    }

    /// The paths a `$(…)` stands for.
    fn output(&self, inner: &str) -> Vec<String> {
        let commands = split(inner, self.shell);
        let last = commands.last().map(|command| command.pipeline);
        let printed: Vec<String> = commands
            .iter()
            .filter(|command| Some(command.pipeline) == last)
            .flat_map(|command| self.listed(&command.words))
            .collect();
        if printed.is_empty() {
            vec![UNKNOWN.to_string()]
        } else {
            printed
        }
    }

    fn named(&self, name: &str, fed: &[String]) -> Vec<String> {
        let name = name.to_lowercase();
        if name == "_" && !fed.is_empty() {
            return fed.to_vec();
        }
        if let Some(values) = self.vars.get(&name) {
            return values.clone();
        }
        let value = match (name.as_str(), &self.protected.temp) {
            ("tmp", _) => Some(self.protected.tmp.to_string_lossy().into_owned()),
            ("temp" | "claude_code_tmpdir", Some(temp)) => Some(temp.to_string_lossy().into()),
            ("pwd", _) => Some(self.cwd().to_owned()),
            ("home", _) => home(),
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
        if self.shell == Shell::PowerShell && is_text(first) {
            // `$_` in a script block is what the pipeline gave, which is there already.
            return if first.text.starts_with("$_") {
                Vec::new()
            } else {
                self.texts(&words)
            };
        }
        match program {
            "git" if lists_worktrees(&words) => {
                let folders = self.protected.folders.iter();
                return folders
                    .map(|folder| slashes(&folder.path.to_string_lossy()))
                    .collect();
            }
            "pwd" | "get-location" => return vec![self.cwd().to_owned()],
            "join-path" => {
                let paths = rest.iter().filter(|w| !w.text.starts_with('-'));
                let paths = paths.map(|word| self.filled(word, &[]));
                return paths
                    .reduce(|a, b| product(&a, "/", &b))
                    .unwrap_or_default();
            }
            _ if !LIST.contains(&program) => return Vec::new(),
            _ => {}
        }
        let narrowed = self.name_filters(program, rest);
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
        // `ls` prints names alone, which the command then puts after a folder of its choice.
        let names = self.shell == Shell::Bash && matches!(program, "ls" | "dir") && !itself;
        let mut listed = Vec::new();
        for path in paths {
            if itself || path.contains(['*', '?']) {
                listed.push(path);
            } else {
                listed.extend(narrowed.iter().map(|name| format!("{path}/{name}")));
                // `find` also looks at the folder it starts in.
                let own = last_name(&path).to_lowercase();
                let fits_own = |name: &String| name != "*" && fits(&name.to_lowercase(), &own);
                if program == "find" && narrowed.iter().any(fits_own) {
                    listed.push(path);
                }
            }
        }
        listed.extend(names.then(|| "*".to_owned()));
        listed
    }

    /// The names a listing of one folder is limited to; any name when it goes deeper.
    fn name_filters(&self, program: &str, words: &[Word]) -> Vec<String> {
        let lower: Vec<String> = words.iter().map(|w| w.text.to_lowercase()).collect();
        let has = |options: &[&str]| lower.iter().any(|word| options.contains(&&**word));
        let one_level = lower
            .windows(2)
            .any(|pair| pair[0] == "-maxdepth" && pair[1] == "1");
        let exact = match program {
            "find" => one_level && !has(&["!", "-not", "-o", "-or"]),
            "gci" | "get-childitem" => !has(&["-recurse", "-r", "-s", "-depth"]),
            _ => false,
        };
        let after = |options: &[&str]| {
            let at = lower.iter().position(|word| options.contains(&&**word))?;
            words.get(at + 1)
        };
        if !exact {
            return vec!["*".into()];
        }
        if let Some(name) = after(&["-name", "-iname", "-filter"]) {
            return self.filled(name, &[]);
        }
        let regex = after(&["-regex", "-iregex"]).map(|regex| self.filled(regex, &[]));
        let regex = regex.unwrap_or_default();
        if regex.is_empty() {
            return vec!["*".into()];
        }
        regex.iter().map(|regex| named_by(regex)).collect()
    }

    /// The folder git works in, its subcommand and the words after that.
    pub(super) fn git_at<'w>(
        &self,
        words: &'w [Word],
        fed: &[String],
    ) -> Option<(String, &'w str, &'w [Word])> {
        let mut at_folder = self.cwd().to_owned();
        let mut words = words;
        loop {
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
                sub => return Some((at_folder, sub, rest)),
            }
        }
    }

    fn git(&self, words: &[Word], fed: &[String]) -> Option<String> {
        let (at_folder, sub, rest) = self.git_at(words, fed)?;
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
                let moves = action.text == "move";
                if let Some(refusal) = paths.iter().find_map(|path| self.check_tail(path, moves)) {
                    return Some(refusal);
                }
                let paths: Vec<String> = paths
                    .iter()
                    .map(|p| self.rooted_in(&at_folder, p))
                    .collect();
                let reach = if moves { Reach::Moved } else { Reach::Itself };
                return self.any(&paths, reach);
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
                return self.branches(&names, moves && !deletes);
            }
            "push" => {
                let deletes = short("d") > 0 || long(&["--delete"]);
                let mut names = named();
                let own_folder = match self.place(&at_folder) {
                    Place::At(at) => self.protected.own().any(|own| at.starts_with(&own)),
                    Place::Somewhere(_) | Place::InTmp(_) => false,
                };
                let all = long(&["--all", "--mirror", "--branches"]);
                if let Some(refusal) = self.pushes(&names, all, own_folder) {
                    return Some(refusal);
                }
                names.drain(..names.len().min(1));
                if !deletes {
                    names.retain(|name| name.starts_with(':'));
                    if names.is_empty() {
                        return None;
                    }
                }
                return self.branches(&names, false);
            }
            "update-ref" if short("d") > 0 => return self.branches(&named(), false),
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
            "stash" => match rest.first().map_or("push", |word| word.text.as_str()) {
                // Every worktree of a repository keeps its stashes in the one list.
                "clear" if !self.protected.branches.is_empty() => {
                    return Some(refusal("the stash holds other sessions' work too"));
                }
                action => action.starts_with('-') || ["push", "save"].contains(&action),
            },
            _ => false,
        };
        work_goes
            .then(|| self.check(&at_folder, Reach::Inside))
            .flatten()
    }

    fn branches(&self, names: &[String], moves: bool) -> Option<String> {
        if self.protected.branches.is_empty() {
            return None;
        }
        if names.is_empty() || names.iter().any(|name| name.contains([UNKNOWN, '*'])) {
            let does = if moves { "renames" } else { "deletes" };
            return Some(format!(
                "Feresa stopped this: it does not say which branches it {does}, and some belong to other sessions. Name each branch."
            ));
        }
        names.iter().find_map(|name| {
            let name = name.trim_start_matches(':');
            let name = name.strip_prefix("refs/heads/").unwrap_or(name);
            let mut theirs = self.protected.branches.iter();
            let taken = theirs.find(|one| one.eq_ignore_ascii_case(name))?;
            let why = format!("the branch {taken} belongs to another session");
            Some(if moves {
                left_there(&why)
            } else {
                refusal(&why)
            })
        })
    }

    fn any(&self, paths: &[String], reach: Reach) -> Option<String> {
        // All are checked, for what `check` keeps of each.
        let refusals = paths.iter().filter_map(|path| self.check(path, reach));
        refusals.reduce(|first, _| first)
    }

    fn want(&self, folder: &Folder) {
        let mut wanted = self.protected.wanted.borrow_mut();
        if !matches!(
            folder.whose,
            Whose::Project | Whose::StillUsed | Whose::ClaudesOwn
        ) && !wanted.contains(&folder.path)
        {
            wanted.push(folder.path.clone());
        }
    }

    fn check(&self, path: &str, reach: Reach) -> Option<String> {
        let moves = matches!(reach, Reach::Moved | Reach::Renamed);
        let target = match self.place(path) {
            Place::At(target) => target,
            Place::Somewhere(target) => return self.check_name(target.first()?, moves),
            Place::InTmp(target) => {
                let named = target.first();
                let Some(name) = named.filter(|name| !name.chars().all(|c| c == '*')) else {
                    let all = if moves { ALL_OF_TMP_MOVED } else { ALL_OF_TMP };
                    return Some(all.into());
                };
                // A program started otherwise can have made it another folder than the usual one.
                if let Some(refusal) = self.check_name(name, moves) {
                    return Some(refusal);
                }
                let mut path = parts(&path_key(&self.protected.tmp));
                path.extend(target);
                as_on_disk(path)
            }
        };
        if reach == Reach::Itself {
            let mut folders = self.protected.folders.iter();
            if let Some(folder) = folders.find(|folder| folder.parts == target) {
                self.want(folder);
            }
        }
        let hit = self.protected.folders.iter().find(|folder| {
            let same = folder.parts.iter().zip(&target);
            if !same.into_iter().all(|(part, pattern)| fits(pattern, part)) {
                return false;
            }
            let holds = target.len() <= folder.parts.len();
            let is_in = target.len() >= folder.parts.len();
            let nothing_inside = matches!(folder.whose, Whose::Project | Whose::Session);
            match reach {
                Reach::Renamed if !holds && folder.whose == Whose::Project => {
                    let gits = target[folder.parts.len()..]
                        .iter()
                        .any(|part| part == ".git");
                    let mut own = self.protected.own();
                    gits && !self.in_own(&target, folder)
                        || own.any(|own| own.len() > target.len() && own.starts_with(&target))
                }
                Reach::Itself | Reach::Moved | Reach::Renamed => {
                    holds || nothing_inside && !self.in_own(&target, folder)
                }
                Reach::Inside => {
                    is_in
                        && (nothing_inside || holds && folder.whose == Whose::Unknown)
                        && !self.in_own(&target, folder)
                }
            }
        });
        hit.map(|folder| folder.refusal(moves))
    }

    /// Whether the target is in a folder of the session's own that is inside the protected one.
    fn in_own(&self, target: &[String], folder: &Folder) -> bool {
        let mut own = self.protected.own();
        own.any(|own| own.starts_with(&folder.parts) && target.starts_with(&own))
    }

    /// For a path in a folder nobody can tell: its first name can still be another session's.
    fn check_name(&self, name: &str, moves: bool) -> Option<String> {
        let ends = |parts: &[String]| parts.last().is_some_and(|last| last == name);
        if self.protected.own().any(|own| ends(&own)) {
            return None;
        }
        let mut theirs = self.protected.folders.iter();
        theirs
            .find(|folder| folder.whose == Whose::Session && ends(&folder.parts))
            .map(|folder| folder.refusal(moves))
    }

    /// Git takes a worktree by the last parts of its path, from any folder.
    fn check_tail(&self, path: &str, moves: bool) -> Option<String> {
        let tail = parts(&slashes(path).to_lowercase());
        if tail.is_empty() || self.protected.own().any(|own| own.ends_with(&tail)) {
            return None;
        }
        let named = |folder: &&Folder| {
            !matches!(folder.whose, Whose::StillUsed | Whose::ClaudesOwn)
                && folder.parts.ends_with(&tail)
        };
        let named: Vec<&Folder> = self.protected.folders.iter().filter(named).collect();
        if let ([one], false) = (named.as_slice(), moves) {
            self.want(one);
        }
        named.first().map(|folder| folder.refusal(moves))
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

    pub(super) fn place(&self, path: &str) -> Place {
        match self.written(path) {
            Place::At(target) => Place::At(as_on_disk(target)),
            place => place,
        }
    }

    /// As `place`, before links are followed.
    fn written(&self, path: &str) -> Place {
        let path = self.rooted(path).to_lowercase();
        let path = path.strip_prefix("//?/").unwrap_or(&path);
        let path = patterned(path);
        let mut known = !path.starts_with(UNKNOWN);
        let mut in_tmp = false;
        let path = match path.strip_prefix('/') {
            Some(rest) if self.shell == Shell::Bash => {
                let (first, below) = rest.split_once('/').unwrap_or((rest, ""));
                let drive = first.len() == 1 && first.as_bytes()[0].is_ascii_alphabetic();
                if drive {
                    format!("{first}:/{below}")
                } else if first == "tmp" {
                    (known, in_tmp) = (false, true);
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
        if in_tmp {
            Place::InTmp(target)
        } else if known {
            Place::At(target)
        } else {
            Place::Somewhere(target)
        }
    }
}

/// The worktree a `git worktree add` makes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Added {
    /// The name of its folder.
    pub folder: Option<String>,
    /// The branch it makes.
    pub branch: Option<String>,
}

impl Added {
    /// Whether the command's text tells neither.
    pub fn is_unnamed(&self) -> bool {
        self.folder.is_none() && self.branch.is_none()
    }
}

/// How many words the option that names a move's target takes, itself included.
fn target_option(option: &str, powershell: bool) -> Option<usize> {
    if powershell {
        let option = option.to_lowercase();
        let long = ["-destination", "-newname"];
        let names = option.len() > 1 && long.iter().any(|name| name.starts_with(&option));
        return names.then_some(2);
    }
    if option.starts_with("--") {
        let (name, folder) = option
            .split_once('=')
            .map_or((option, None), |(name, folder)| (name, Some(folder)));
        let names = name.len() > 2 && "--target-directory".starts_with(name);
        return names.then_some(if folder.is_some() { 1 } else { 2 });
    }
    let (flags, folder) = option.strip_prefix('-')?.split_once('t')?;
    // What follows `-S` is a suffix.
    let names = flags.chars().all(|c| c.is_ascii_alphabetic() && c != 'S');
    names.then_some(if folder.is_empty() { 2 } else { 1 })
}

fn last_name(path: &str) -> &str {
    let path = path.trim_end_matches(['/', '\\']);
    path.rsplit(['/', '\\', ':']).next().unwrap_or_default()
}

fn is_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether PowerShell takes a command that starts with the word as a text and not as a program.
pub(super) fn is_text(first: &Word) -> bool {
    first.quoted || first.text.starts_with(['$', ','])
}

fn lists_worktrees(words: &[Word]) -> bool {
    words
        .windows(2)
        .any(|pair| pair[0].text == "worktree" && pair[1].text == "list")
}

fn product(starts: &[String], between: &str, ends: &[String]) -> Vec<String> {
    let all = starts
        .iter()
        .flat_map(|start| ends.iter().map(move |end| format!("{start}{between}{end}")));
    all.take(VALUES).collect()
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
pub(super) fn as_on_disk(target: Vec<String>) -> Vec<String> {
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

pub(super) fn fits(pattern: &str, text: &str) -> bool {
    let text: Vec<char> = text.chars().collect();
    // How much of the text the pattern so far can stand for.
    let mut fitted = vec![0];
    for sign in pattern.chars() {
        if sign == '*' {
            let Some(least) = fitted.first() else { break };
            fitted = (*least..=text.len()).collect();
        } else {
            fitted.retain(|at| text.get(*at).is_some_and(|c| sign == '?' || sign == *c));
            fitted.iter_mut().for_each(|at| *at += 1);
        }
    }
    fitted.contains(&text.len())
}
