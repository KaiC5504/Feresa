//! The files a command writes and reads, as what one chat's command prints of a stranger's text can
//! be read from a file by another chat.

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::parts;
use super::reader::{Place, Reader, UNKNOWN, as_on_disk, fits, is_text};
use crate::commands::{Command, Shell, Way, Word, is_shell};
use crate::outside::Prints;
use crate::worktrees::path_key;

/// Longer than any path, as a text that is given to a program can be.
const LONGEST: usize = 1000;
/// How many places of one text are tried for the path of a file.
const MOST_NAMED: usize = 200;
/// A longer file counts as one that has what is searched for.
const MOST_SEARCHED: u64 = 4 * 1024 * 1024;

/// What a command does with files.
#[derive(Debug, Default)]
pub(crate) struct Files {
    pub written: Vec<Wrote>,
    /// One that it writes or copies holds some already.
    pub matters: bool,
    /// How often something was printed so far that a stranger can have written.
    printed: usize,
}

/// What a command does to one file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Wrote {
    /// As `path_key` spells it.
    pub path: String,
    /// Nothing stays of what was in it.
    pub whole: bool,
    /// What the command prints of strangers goes there.
    pub holds: bool,
    /// What strangers wrote that comes from another file, without being shown.
    pub copied: Vec<String>,
    /// The command removes it.
    pub gone: bool,
}

/// A file that holds what strangers wrote.
#[derive(Debug, Clone)]
pub(super) struct Saved {
    parts: Vec<String>,
    /// In words for the owner.
    what: Vec<String>,
}

impl Saved {
    pub fn new(path: &str, what: Vec<String>) -> Saved {
        Saved {
            parts: parts(path),
            what,
        }
    }

    fn name(&self) -> &str {
        self.parts.last().map_or("", String::as_str)
    }
}

/// The pipeline that is read.
#[derive(Debug, Clone, Default)]
pub(super) struct Line {
    pipeline: Option<usize>,
    /// `Files::printed` as it began.
    before: usize,
    /// What it prints can come from a command that stands before it.
    is_open: bool,
    /// It is in a command that gets what was printed.
    is_fed: bool,
    /// A command of it stands before this one.
    is_later: bool,
}

/// Programs that write what they are given into the files they name.
const WRITE: [&str; 7] = [
    "tee",
    "tee-object",
    "out-file",
    "set-content",
    "add-content",
    "sc",
    "ac",
];
const COPY: [&str; 14] = [
    "cp",
    "copy",
    "copy-item",
    "cpi",
    "mv",
    "move",
    "move-item",
    "mi",
    "ren",
    "rni",
    "rename-item",
    "ln",
    "install",
    "rsync",
];
const REMOVE: [&str; 10] = [
    "rm",
    "rd",
    "ri",
    "rmdir",
    "del",
    "erase",
    "remove-item",
    "unlink",
    "shred",
    "trash",
];
/// Programs that look through files. Most of them go into every folder by themselves.
const SEARCH: [&str; 6] = ["rg", "ag", "ack", "grep", "egrep", "fgrep"];
/// Programs that show nothing of what is in the files they name.
const SHOW_NOTHING: [&str; 36] = [
    "ls",
    "dir",
    "gci",
    "get-childitem",
    "gi",
    "get-item",
    "test-path",
    "test",
    "[",
    "[[",
    "stat",
    "file",
    "touch",
    "mkdir",
    "new-item",
    "ni",
    "chmod",
    "wc",
    "du",
    "echo",
    "printf",
    "write-output",
    "write-host",
    "basename",
    "dirname",
    "realpath",
    "resolve-path",
    "cd",
    "pushd",
    "set-location",
    "sha256sum",
    "md5sum",
    "get-filehash",
    "git",
    "gh",
    "find",
];

/// A path as it is kept, from its parts.
fn spelled(parts: &[String]) -> String {
    let path = parts.join("/");
    match path.contains(':') {
        true => path,
        false => format!("/{path}"),
    }
}

/// Where a path may end and begin in a program's code.
fn is_beside(c: char) -> bool {
    c.is_whitespace() || "\"'`,;=<>@()[]{}|&".contains(c)
}

/// The paths in a text that lead to a file of this name, which is in small letters as `low` is.
fn named_in<'t>(text: &'t str, low: &str, name: &str) -> Vec<&'t str> {
    let mut found = Vec::new();
    for (at, _) in low.match_indices(name).take(MOST_NAMED) {
        let end = at + name.len();
        let mut after = text[end..].chars();
        let goes_on = match after.next() {
            Some('.') => after.next().is_some_and(char::is_alphanumeric),
            Some(c) => c.is_alphanumeric() || "_-".contains(c),
            None => false,
        };
        if goes_on {
            continue;
        }
        let start = |ends: fn(char) -> bool| {
            let before = text[..at].char_indices().rev().take(LONGEST);
            let mut before = before.skip_while(|(_, c)| !ends(*c));
            before.next().map_or(0, |(at, c)| at + c.len_utf8())
        };
        // The folders of a path in quotes can have spaces in their names.
        for start in [start(is_beside), start(|c| "\"'`\n".contains(c))] {
            let path = &text[start..end];
            if !found.contains(&path) {
                found.push(path);
            }
        }
    }
    found
}

fn last_of(path: &str) -> &str {
    let path = path.trim_end_matches(['/', '\\']);
    path.rsplit(['/', '\\']).next().unwrap_or_default()
}

/// Whether the parts of a pattern fit those of a path, or of a folder it is in.
fn leads_to(at: &[String], path: &[String]) -> bool {
    at.len() <= path.len() && at.iter().zip(path).all(|(a, b)| fits(a, b))
}

/// Whether what is searched for can be in the file.
fn may_have(file: &str, pattern: Option<&String>) -> bool {
    let is_plain = |c: char| c.is_alphanumeric() || " _-#".contains(c);
    let Some(pattern) = pattern.filter(|it| it.chars().all(is_plain)) else {
        return true;
    };
    let is_long = |it: std::fs::Metadata| it.len() > MOST_SEARCHED;
    if std::fs::metadata(file).is_ok_and(is_long) {
        return true;
    }
    let Ok(bytes) = std::fs::read(file) else {
        return true;
    };
    let text = String::from_utf8_lossy(&bytes).to_lowercase();
    text.contains(&pattern.to_lowercase()) || text.contains('\0')
}

impl Reader<'_> {
    /// Takes note of the command that is read next.
    pub(super) fn begins(&mut self, command: &Command) {
        let printed = self.protected.files.borrow().printed;
        if self.line.pipeline == Some(command.pipeline) {
            self.line.is_later = true;
        } else {
            self.line = Line {
                pipeline: Some(command.pipeline),
                before: printed,
                is_fed: self.line.is_fed,
                ..Line::default()
            };
        }
        let first = command.words.first().map_or("", |word| &word.text);
        let ends = ["done", "}", "fi", "esac", "exec"].contains(&first);
        let is_told = |word: &Word| !self.first_value(word).contains(UNKNOWN);
        self.line.is_open |= ends
            || !command.within.is_empty()
            || !command.blocks.is_empty()
            || command.input.contains(['$', '`'])
            || self.made.contains(first)
            || command.words.iter().any(|it| it.open && !is_told(it));
    }

    /// For the commands that this one runs by itself.
    pub(super) fn line_within(&self) -> Line {
        Line {
            is_fed: self.gets_printed(),
            ..Line::default()
        }
    }

    /// Whether what strangers wrote can be in the output of the pipeline so far.
    fn gets_printed(&self) -> bool {
        let printed = self.protected.files.borrow().printed;
        self.line.is_fed || printed > self.line.before || (self.line.is_open && printed > 0)
    }

    pub(super) fn has_printed(&self) {
        self.protected.files.borrow_mut().printed += 1;
    }

    /// Where a file is, which may be a pattern, as far as the text tells.
    fn file_at(&self, path: &str) -> Option<Vec<String>> {
        if path.is_empty() || path.len() > LONGEST || path.contains([UNKNOWN, '\n']) {
            return None;
        }
        match self.place(path) {
            Place::At(at) => Some(at),
            Place::InTmp(at) => {
                let mut path = parts(&path_key(&self.protected.tmp));
                path.extend(at);
                Some(as_on_disk(path))
            }
            Place::Somewhere(_) => None,
        }
    }

    fn holds_any(&self) -> bool {
        let files = self.protected.files.borrow();
        let holds = |it: &Wrote| it.holds || !it.copied.is_empty();
        !self.protected.saved.is_empty() || files.written.iter().any(holds)
    }

    /// The files at a path or below it that hold what strangers wrote, each as its path, what that
    /// is, and whether what this command printed is in it too.
    fn held_at(&self, at: &[String]) -> Vec<(Vec<String>, Vec<String>, bool)> {
        let files = self.protected.files.borrow();
        let before = self.protected.saved.iter().filter(|it| {
            let path = spelled(&it.parts);
            let is_new = files.written.iter().any(|it| it.whole && it.path == path);
            leads_to(at, &it.parts) && !is_new && Path::new(&path).is_file()
        });
        let before = before.map(|it| (it.parts.clone(), it.what.clone(), false));
        let now = files.written.iter().filter_map(|it| {
            let path = parts(&it.path);
            let holds = it.holds || !it.copied.is_empty();
            (holds && leads_to(at, &path)).then(|| (path, it.copied.clone(), it.holds))
        });
        before.chain(now).collect()
    }

    /// The same for a path as the command spells it. A look at the disk is saved for a name that no
    /// such file has.
    fn held_by(&self, path: &str) -> Vec<(Vec<String>, Vec<String>, bool)> {
        let name = last_of(path).to_lowercase();
        let may_be = name.contains(['*', '?', '[', '{'])
            || self.protected.saved.iter().any(|it| it.name() == name)
            || {
                let files = self.protected.files.borrow();
                files.written.iter().any(|it| last_of(&it.path) == name)
            };
        let Some(at) = self.file_at(path).filter(|_| may_be) else {
            return Vec::new();
        };
        let mut held = self.held_at(&at);
        held.retain(|(path, ..)| path.len() == at.len());
        held
    }

    fn writes(&self, path: &str, wrote: Wrote) {
        let Some(at) = self.file_at(path) else {
            return;
        };
        if at.is_empty() || at.iter().any(|part| part.contains(['*', '?'])) {
            return;
        }
        self.writes_at(&at, wrote);
    }

    fn writes_at(&self, at: &[String], wrote: Wrote) {
        let path = spelled(at);
        let mut files = self.protected.files.borrow_mut();
        files.matters |= !wrote.copied.is_empty();
        files.matters |= self.protected.saved.iter().any(|it| it.parts == at);
        match files.written.iter_mut().find(|it| it.path == path) {
            // Which of them runs last can depend on how the others end.
            Some(it) => {
                it.whole |= wrote.whole;
                it.holds |= wrote.holds;
                it.copied.extend(wrote.copied);
                it.gone = wrote.gone;
            }
            None => files.written.push(Wrote { path, ..wrote }),
        }
    }

    /// For the files a command is redirected from, and `to` for those it is redirected to.
    pub(super) fn redirects(&self, command: &Command, to: bool) {
        // What comes after it goes there too.
        let is_all = command
            .words
            .first()
            .is_some_and(|word| word.text == "exec");
        for (way, file) in &command.files {
            if (*way == Way::From) == to {
                continue;
            }
            for path in self.filled(file, &[]) {
                let wrote = Wrote {
                    whole: *way == Way::Into,
                    holds: is_all || self.gets_printed(),
                    ..Wrote::default()
                };
                match way {
                    Way::From => self.shows(&path),
                    _ => self.writes(&path, wrote),
                }
            }
        }
    }

    fn shows(&self, path: &str) {
        for (_, what, is_printed) in self.held_by(path) {
            self.shows_what(what, is_printed);
        }
    }

    fn shows_what(&self, what: Vec<String>, is_printed: bool) {
        let what = what.into_iter().map(Prints::Unknown);
        what.for_each(|what| self.prints(what));
        if is_printed {
            self.has_printed();
        }
    }

    /// For the files that a text names, such as a program's code. `folder` is another one than the
    /// shell's in which they can be.
    pub(super) fn shows_in(&self, text: &str, folder: Option<&str>) {
        if !self.holds_any() {
            return;
        }
        let low = text.to_lowercase();
        // Some letters have another length in the other case.
        let low = match low.len() == text.len() {
            true => low,
            false => text.to_ascii_lowercase(),
        };
        let temp = self
            .protected
            .temp
            .as_deref()
            .map(|it| it.to_string_lossy());
        let temp = temp.as_deref();
        let names: HashSet<String> = self.names_held().into_iter().collect();
        for name in names {
            for path in named_in(text, &low, &name) {
                self.shows(path);
                let own = last_of(path);
                // What stands before it can be in a variable of that code.
                let is_lone = path.trim_start_matches(['/', '\\']) == own;
                for folder in folder.into_iter().chain(temp).filter(|_| is_lone) {
                    self.shows(&format!("{folder}/{own}"));
                }
            }
        }
    }

    fn names_held(&self) -> Vec<String> {
        let files = self.protected.files.borrow();
        let written = files.written.iter().filter(|it| it.holds);
        let written = written.map(|it| last_of(&it.path).to_owned());
        let saved = self.protected.saved.iter().map(|it| it.name().to_owned());
        saved.chain(written).collect()
    }

    /// Whether a script has the name of such a file in it.
    pub(super) fn may_show(&self, text: &str) -> bool {
        let names = self.names_held();
        let low = match names.is_empty() {
            true => return false,
            false => text.to_lowercase(),
        };
        names.iter().any(|name| low.contains(name.as_str()))
    }

    /// `fed` holds the paths that the command gets as further words.
    pub(super) fn uses_files(&self, first: &Word, program: &str, rest: &[Word], fed: &[String]) {
        // Such a text can be a path that a program gets.
        if self.shell == Shell::PowerShell && is_text(first) && !first.called {
            let paths = self.values(std::slice::from_ref(first), &[]);
            return paths.iter().for_each(|path| self.shows(path));
        }
        if WRITE.contains(&program) {
            let has = |names: &[&str]| {
                let mut words = rest.iter().map(|word| word.text.to_lowercase());
                words.any(|word| names.contains(&&*word))
            };
            let adds = matches!(program, "add-content" | "ac") || has(&["-a", "-append"]);
            let wrote = Wrote {
                whole: !adds,
                holds: self.gets_printed(),
                ..Wrote::default()
            };
            let named = self.paths(program, rest, &[]);
            return named
                .iter()
                .for_each(|path| self.writes(path, wrote.clone()));
        }
        if COPY.contains(&program) {
            return self.copies(program, rest, fed);
        }
        if REMOVE.contains(&program) {
            return self.removes(&self.paths(program, rest, fed));
        }
        // The commands that these run are read by themselves.
        let runs_others = is_shell(program) || matches!(program, "cmd" | "eval" | "iex" | "ssh");
        if runs_others || SHOW_NOTHING.contains(&program) || !self.holds_any() {
            return;
        }
        if program == "join-path" {
            let parts = self.paths(program, rest, &[]);
            return self.shows(&parts.join("/"));
        }
        if SEARCH.contains(&program) && self.searches(program, rest) {
            return;
        }
        self.shows_words(rest, fed);
    }

    fn shows_words(&self, words: &[Word], fed: &[String]) {
        if !self.holds_any() {
            return;
        }
        let (long, short): (Vec<Word>, Vec<Word>) = words
            .iter()
            .cloned()
            .partition(|word| word.text.len() > LONGEST);
        for path in self.values(&short, fed).iter().chain(fed) {
            self.shows(path);
            // As in `--input=a.json`, `-d @a.json` and code.
            if path.contains(is_beside) {
                self.shows_in(path, None);
            }
        }
        long.iter().for_each(|word| self.shows_in(&word.text, None));
    }

    /// Looks for the files in the folders a search goes through. Gives whether it shows nothing of
    /// any file.
    fn searches(&self, program: &str, rest: &[Word]) -> bool {
        let by_itself = matches!(program, "rg" | "ag" | "ack");
        let (mut goes_deep, mut has_pattern) = (by_itself, false);
        let mut plain = Vec::new();
        let mut words = rest.iter().map(|word| self.first_value(word));
        while let Some(word) = words.next() {
            if let Some(name) = word.strip_prefix("--") {
                let name = name.split('=').next().unwrap_or_default();
                match name {
                    "files"
                    | "files-with-matches"
                    | "files-without-match"
                    | "count"
                    | "quiet"
                    | "silent" => return true,
                    "recursive" | "dereference-recursive" => goes_deep = true,
                    "regexp" | "file" => has_pattern = true,
                    _ => {}
                }
                continue;
            }
            let Some(letters) = word.strip_prefix('-').filter(|it| !it.is_empty()) else {
                plain.push(word);
                continue;
            };
            // The rest of the word, or the next one, is the value of such a letter.
            let valued = letters.find(|c| "ABCefmgtTdDM".contains(c));
            let (flags, value) = letters.split_at(valued.unwrap_or(letters.len()));
            if flags.contains(['l', 'c', 'q']) || (!by_itself && flags.contains('L')) {
                return true;
            }
            goes_deep |= !by_itself && flags.contains(['r', 'R']);
            has_pattern |= value.starts_with(['e', 'f']);
            if value.len() == 1 {
                words.next();
            }
        }
        if !goes_deep {
            return false;
        }
        let mut plain = plain.into_iter();
        let pattern = plain.next().filter(|_| !has_pattern);
        let mut folders: Vec<String> = plain.collect();
        if folders.is_empty() && !(by_itself && self.line.is_later) {
            folders.push(self.cwd().to_owned());
        }
        for folder in folders {
            let Some(at) = self.file_at(&folder) else {
                continue;
            };
            for (path, what, is_printed) in self.held_at(&at) {
                if path.len() > at.len() && may_have(&spelled(&path), pattern.as_ref()) {
                    self.shows_what(what, is_printed);
                }
            }
        }
        false
    }

    fn removes(&self, paths: &[String]) {
        for at in paths.iter().filter_map(|path| self.file_at(path)) {
            for (path, ..) in self.held_at(&at) {
                let wrote = Wrote {
                    whole: true,
                    gone: true,
                    ..Wrote::default()
                };
                self.writes_at(&path, wrote);
            }
        }
    }

    fn copies(&self, program: &str, rest: &[Word], fed: &[String]) {
        let told = rest.iter().position(|word| {
            let name = word.text.to_lowercase();
            matches!(&*name, "-destination" | "-newname" | "-t")
        });
        let mut from = self.paths(program, rest, fed);
        let to = match told.and_then(|at| rest.get(at + 1)) {
            Some(to) => Some(self.first_value(to)),
            None => from.pop(),
        };
        let Some(to) = to else { return };
        from.retain(|path| *path != to);
        let is_folder = to.ends_with(['/', '\\'])
            || self
                .file_at(&to)
                .is_some_and(|at| Path::new(&spelled(&at)).is_dir());
        for path in &from {
            let goes_to = |name: &str| match is_folder {
                true => format!("{to}/{name}"),
                false => to.clone(),
            };
            let whole = Wrote {
                whole: true,
                ..Wrote::default()
            };
            self.writes(&goes_to(last_of(path)), whole.clone());
            if !self.holds_any() {
                continue;
            }
            let Some(at) = self.file_at(path) else {
                continue;
            };
            for (file, copied, holds) in self.held_at(&at) {
                let (own, below) = file.split_at(at.len());
                let name = own.last().map_or("", String::as_str);
                let to = [&[goes_to(name)], below].concat().join("/");
                let wrote = Wrote {
                    copied,
                    holds,
                    ..whole.clone()
                };
                self.writes(&to, wrote);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::judge;
    use super::super::{Instead, Protected};
    use super::*;

    const MIKAS: &str = "issue #7 in o/app, by Mika";

    /// What a command in a folder with the files `a.json`, which holds Mika's text, and `b.json`
    /// shows of it, and what it does with files.
    fn used(command: &str, shell: Shell) -> (Vec<Prints>, Files) {
        let folder = feresa_testing::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("sub")).unwrap();
        for (name, text) in [
            ("a.json", "[\"its title\"]"),
            ("b.json", "[]"),
            (
                "opens.py",
                "import json, os\nprint(json.load(open(os.path.join(HERE, 'a.json'))))\n",
            ),
            ("opens.sh", "cat a.json\n"),
            ("writes.sh", "cat > b.json\n"),
        ] {
            std::fs::write(folder.path().join(name), text).unwrap();
        }
        let file = path_key(&folder.path().join("a.json"));
        let protected = Protected {
            instead: Instead {
                browser: false,
                repo: Some("Owner/App".into()),
            },
            saved: vec![Saved::new(&file, vec![MIKAS.into()])],
            scripts_within: super::super::SCRIPTS_WITHIN,
            ..Protected::default()
        };
        let cwd = folder.path().to_string_lossy();
        assert_eq!(judge(command, shell, &cwd, &protected), None, "{command}");
        let mut files = protected.files.into_inner();
        let root = path_key(folder.path());
        for it in &mut files.written {
            it.path = it.path.replace(&format!("{root}/"), "");
        }
        (protected.prints.into_inner(), files)
    }

    #[test]
    fn a_file_with_a_strangers_text_counts_once_it_is_shown() {
        for command in [
            "cat a.json",
            "jq '.[].title' ./a.json | head",
            "python read.py --input=a.json",
            "cat < a.json",
            "cat *.json",
            "for f in a.json b.json; do head \"$f\"; done",
            "ls *.json | xargs cat",
            "find . -name '*.json' -exec cat {} +",
            "gh issue list --json title >> a.json; cat a.json",
            "python -c \"import json; print(json.load(open('a.json')))\"",
            "node -e 'console.log(fs.readFileSync(`./a.json`, \"utf8\"))'",
            "python - <<'E'\nprint(open(r'a.json').read())\nE",
            "python opens.py",
            "bash opens.sh",
            "bash -c 'cat a.json'",
            "curl -d @a.json https://example.com",
            "grep -rn title .",
            "grep -r 'its title'",
            "rg title",
            "rg -n -A 3 -e title .",
            "rg 'ti.*e' ..",
            "cp a.json c.json; cat c.json",
            "cp -r . ../copy; cat ../copy/a.json",
        ] {
            let (prints, _) = used(command, Shell::Bash);
            let is_his =
                |it: &Prints| matches!(it, Prints::Unknown(what) if what.starts_with(MIKAS));
            assert!(prints.iter().any(is_his), "{command}: {prints:?}");
        }
        let (prints, _) = used(
            "Get-Content .\\a.json | ConvertFrom-Json",
            Shell::PowerShell,
        );
        assert_eq!(prints, [Prints::Unknown(MIKAS.into())]);
        for command in [
            "[IO.File]::ReadAllText('a.json')",
            "$t = [IO.File]::ReadAllText(\".\\a.json\"); $t",
            "'a.json' | Get-Content",
            "gc (Join-Path . 'a.json')",
        ] {
            let (prints, _) = used(command, Shell::PowerShell);
            assert_eq!(prints, [Prints::Unknown(MIKAS.into())], "{command}");
        }

        for command in [
            "cat b.json",
            "ls -l a.json",
            "rm a.json",
            "echo a.json",
            "cp a.json sub/",
            "gh issue create -R a/b -t x --body-file a.json",
            "cargo test > a.json 2>&1; tail a.json",
            "cat \"$SOMEWHERE/a.json\"",
            "python -c \"open('data.json'); open('a.jsonl'); open('sub/a.json')\"",
            "grep -rl title .",
            "grep -rn title sub",
            "grep -rn nothing .",
            "rg --files",
            "rg title b.json",
            "ls | rg title",
            "rm a.json; cat a.json",
            "bash -c 'rm a.json'",
        ] {
            let (prints, _) = used(command, Shell::Bash);
            assert_eq!(prints, [], "{command}");
        }
    }

    #[test]
    fn what_a_command_writes_and_copies_is_known() {
        for (command, shell, written, copied) in [
            (
                "ls > x.txt 2> e.txt",
                Shell::Bash,
                vec![("x.txt", true)],
                false,
            ),
            ("ls >> x.txt", Shell::Bash, vec![("x.txt", false)], false),
            (
                "(ls; pwd) > x.txt",
                Shell::Bash,
                vec![("x.txt", true)],
                false,
            ),
            (
                "ls | tee -a x.txt",
                Shell::Bash,
                vec![("x.txt", false)],
                false,
            ),
            ("ls &> x.txt", Shell::Bash, vec![("x.txt", true)], false),
            ("ls 2>&1 | cat", Shell::Bash, vec![], false),
            ("cp a.json x.txt", Shell::Bash, vec![("x.txt", true)], true),
            (
                "mv a.json b.json sub",
                Shell::Bash,
                vec![("sub/a.json", true), ("sub/b.json", true)],
                true,
            ),
            ("cp b.json x.txt", Shell::Bash, vec![("x.txt", true)], false),
            (
                "ls | Out-File x.txt",
                Shell::PowerShell,
                vec![("x.txt", true)],
                false,
            ),
            (
                "Copy-Item a.json -Destination x.txt",
                Shell::PowerShell,
                vec![("x.txt", true)],
                true,
            ),
        ] {
            let (_, files) = used(command, shell);
            let found = files.written.iter().map(|it| (it.path.as_str(), it.whole));
            assert_eq!(found.collect::<Vec<_>>(), written, "{command}");
            let copies = files.written.iter().any(|it| it.copied == [MIKAS]);
            assert_eq!(copies, copied, "{command}");
        }
    }

    #[test]
    fn a_text_counts_only_in_the_files_it_goes_to() {
        for (command, holds) in [
            ("gh issue list > x; cargo test > y", vec!["x"]),
            ("cargo test > y; gh issue list | jq . | tee x", vec!["x"]),
            ("(gh issue list; pwd) > x; ls > y", vec!["x"]),
            (
                "for n in 1 2; do gh issue view $n -R a/b; done > x; ls > y",
                vec!["x"],
            ),
            ("t=$(gh issue list); echo \"$t\" > x; ls > y", vec!["x"]),
            ("t=$(gh issue list); cat > x <<E\n$t\nE\nls > y", vec!["x"]),
            ("f() { gh issue list; }; f > x; ls > y", vec!["x"]),
            ("gh issue list | bash -c 'cat > x; ls'", vec!["x"]),
            ("gh issue list | bash writes.sh", vec!["b.json"]),
            ("bash -c 'gh issue list > x; ls > y'", vec!["x"]),
            ("gh issue list > x; cp x z; cat x > w", vec!["x", "z", "w"]),
            ("exec > x; gh issue list", vec!["x"]),
            (
                "gh issue list | while read -r l; do echo \"$l\" >> x; done",
                vec!["x"],
            ),
        ] {
            let (_, files) = used(command, Shell::Bash);
            let held = files.written.iter().filter(|it| it.holds);
            let held: Vec<&str> = held.map(|it| it.path.as_str()).collect();
            assert_eq!(held, holds, "{command}");
        }
        for command in [
            "gh issue list | Out-File x; ls > y",
            "$t = gh issue list; $t > x; ls > y",
            "gh issue list | % { $_ } | Set-Content x; ls | Set-Content y",
            "$t = gh issue list; Set-Content x -Value $t; ls > y",
        ] {
            let (_, files) = used(command, Shell::PowerShell);
            let held = files.written.iter().filter(|it| it.holds);
            let held: Vec<&str> = held.map(|it| it.path.as_str()).collect();
            assert_eq!(held, ["x"], "{command}");
        }
    }
}
