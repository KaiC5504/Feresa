//! What becomes of the files that a command downloads or writes itself.

use std::collections::HashSet;

use super::script::{reader, reader_of_file};
use super::{
    Body, Command, Flow, Found, INTERPRETERS, MAX_FILES, SCRIPT_FILES, SHELLS, STARTERS, Study,
    Word, ending, file_of, is_flag, is_program, is_variable, path_of,
};

/// A word that a command starts, and the shell or interpreter it is given to.
type Started<'a> = (&'a Word, Option<&'a str>);

fn is_data(text: &str) -> bool {
    let end = ending(text);
    !end.is_empty() && !is_program(text) && !SCRIPT_FILES.contains(&end) && !is_variable(text)
}

/// Whether something in this folder or of this name is started without anybody asking for it.
fn is_autostart(file: &str) -> bool {
    let name = file_of(file);
    let file = file.replace('\\', "/");
    let folders = [
        "/etc/cron",
        "/etc/profile.d/",
        "/etc/init.d/",
        "/systemd/",
        "/launchagents/",
        "/launchdaemons/",
        "/start menu/programs/startup/",
        ".git/hooks/",
        "$profile",
        "/etc/ld.so.preload",
    ];
    let is_profile = name.starts_with('.')
        && (name.ends_with("rc") || name.ends_with("profile") || name.ends_with("_login"))
        && ["bash", "zsh", "profile", "ksh", "csh"]
            .iter()
            .any(|shell| name.contains(shell));
    is_profile || folders.iter().any(|folder| file.contains(folder))
}

fn plain_path(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("./").to_string()
}

/// Whether a command takes an archive's files out of it, and does not only list or read them.
fn unpacks(command: &Command) -> bool {
    let words: Vec<&Word> = command.after(command.first).collect();
    let first = words.first().map_or("", |word| word.text.as_str());
    let flagged = |letters: &[char]| {
        words.iter().any(|word| {
            let flags = word.raw.strip_prefix('-').unwrap_or("");
            !flags.starts_with('-') && flags.contains(letters)
        })
    };
    match command.name {
        "tar" | "bsdtar" | "gtar" => {
            flagged(&['x'])
                || command.says(&["--extract", "--get"])
                || (!first.starts_with('-') && first.contains('x'))
        }
        "unzip" => !flagged(&['l', 'Z', 'p', 'c', 't', 'v', 'z']),
        "7z" | "7za" | "unrar" => command.says(&["x", "e"]),
        _ => true,
    }
}

/// Whether an archive's files go to the output.
fn shows_files(command: &Command) -> bool {
    let is_short = |raw: &str| raw.starts_with('-') && !raw.starts_with("--");
    let is_flag = |word: &Word| match command.name {
        "tar" | "bsdtar" | "gtar" => {
            word.text == "--to-stdout" || (word.raw.contains('O') && is_short(&word.raw))
        }
        "unzip" => matches!(
            word.raw.as_str(),
            "-p" | "-c" | "-qp" | "-pq" | "-qc" | "-cq"
        ),
        "7z" | "7za" => word.text == "-so",
        _ => false,
    };
    command.after(command.first).any(is_flag)
}

/// The name of an archive without its endings, which the folder in it often has too.
fn stem_of(archive: &str) -> &str {
    let name = file_of(archive);
    let ends = [
        ".zip", ".7z", ".rar", ".gz", ".tgz", ".xz", ".bz2", ".zst", ".tar",
    ];
    let cut = |name: &'_ str| {
        ends.iter()
            .find_map(|end| name.strip_suffix(end).map(str::len))
    };
    let once = cut(name).map_or(name, |length| &name[..length]);
    cut(once).map_or(once, |length| &once[..length])
}

fn is_within(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder.trim_end_matches('/'))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The folder an archive goes to, when the command says so.
fn unpacks_to(command: &Command) -> Option<String> {
    let mut words = command.after(command.first);
    let is_option = |word: &&Word| {
        let text = word.text.as_str();
        text == "-d"
            || text == "-c" && word.raw == "-C"
            || "-destinationpath".starts_with(text) && text.len() > 3
    };
    words.find(is_option)?;
    let folder = plain_path(&words.next()?.text);
    (!folder.is_empty() && folder != ".").then_some(folder)
}

/// Whether what is put into the file counts as run without a look at who starts it.
fn is_for_running(file: &str) -> bool {
    is_program(file) || is_autostart(file)
}

impl Study {
    pub(super) fn saved(&mut self, file: &str, address: &str) {
        let name = self.name_of_file(file);
        self.found.program |=
            is_program(&name) || (ending(&name).is_empty() && is_program(path_of(address)));
        self.found.runs |= is_autostart(&name);
        for file in [file, &name].map(file_of) {
            if !file.is_empty() && self.files.len() < MAX_FILES {
                self.files.push(file.into());
            }
        }
    }

    /// Notes what a command puts into `file`, and reads it at once when it is a script for a shell.
    pub(super) fn written(&mut self, file: &str, body: Option<Body>, depth: usize) {
        let shown = self.name_of_file(file);
        let name = file_of(&shown).to_string();
        let kept = match body {
            Some(body) if is_for_running(&shown) => {
                self.nested(&body.text, &Flow::default(), depth, true);
                None
            }
            body => body,
        };
        if self.own_files.len() < MAX_FILES && !name.is_empty() {
            self.own_files.insert(name, kept);
        }
    }

    /// The text that the variable of this name has.
    fn named(&self, text: &str) -> String {
        let value = self.values.get(text.trim_matches(['$', '%']));
        value.map(|value| value.text.clone()).unwrap_or_default()
    }

    /// The file that a word names, by itself or as a variable.
    fn name_of_file(&self, word: &str) -> String {
        let known = self.named(word);
        if known.is_empty() { word.into() } else { known }
    }

    pub(super) fn is_saved(&self, text: &str) -> bool {
        let file = file_of(text);
        !file.is_empty() && self.files.iter().any(|saved| saved == file)
    }

    pub(super) fn is_saved_word(&self, word: &Word) -> bool {
        self.is_saved(&word.text)
            || (!word.quoted && self.in_script && self.is_saved(&self.named(&word.text)))
    }

    pub(super) fn is_saved_program(&self, word: &Word) -> bool {
        let known = if word.quoted {
            String::new()
        } else {
            self.named(&word.text)
        };
        self.is_saved_word(word) && !is_data(&word.text) && !is_data(&known)
    }

    fn started<'a>(&self, command: &Command<'a>) -> Vec<Started<'a>> {
        let mut started = Vec::new();
        for (at, name) in &command.names {
            let after = command.after(*at);
            if SHELLS.contains(name) || INTERPRETERS.contains(name) {
                let is_option =
                    |text: &str| is_flag(text) || matches!(text, "bypass" | "hidden" | "<" | "run");
                let mut script = None;
                let mut only_checks = false;
                for word in after {
                    let text = word.text.as_str();
                    if matches!(text, "-" | "-s")
                        || (INTERPRETERS.contains(name) && matches!(text, "-c" | "-e" | "-m"))
                    {
                        break;
                    }
                    if !is_option(text) {
                        script = Some(word);
                        break;
                    }
                    only_checks |= match text {
                        "-n" => SHELLS.contains(name),
                        "--check" => *name == "node",
                        _ => false,
                    };
                }
                let script = script.filter(|_| !only_checks);
                started.extend(script.map(|word| (word, Some(*name))));
            } else if !self.in_script && (STARTERS.contains(name) || (*name == "." && *at == 0)) {
                started.extend(
                    after
                        .filter(|word| !is_flag(&word.text))
                        .map(|word| (word, None)),
                );
            }
        }
        if command.name == "ssh" && reader(command).is_some() {
            let mut words = command.after(command.first);
            words.find(|word| word.text == "<");
            started.extend(words.next().map(|word| (word, Some("sh"))));
        }
        let first = command.words.get(command.first).copied().flatten();
        if !self.in_script {
            started.extend(first.map(|word| (word, None)));
        }
        started
    }

    pub(super) fn files_run(
        &mut self,
        command: &Command,
        stdin: &Flow,
        flow: &mut Flow,
        depth: usize,
    ) {
        let has_files =
            !(self.files.is_empty() && self.own_files.is_empty() && self.held.is_empty());
        let has_saved = |study: &Self| {
            let mut after = command.after(command.first);
            has_files && after.any(|word| study.is_saved(&word.text))
        };
        match command.name {
            "expand-archive" | "tar" | "bsdtar" | "gtar" | "unzip" | "7z" | "7za" | "unrar" => {
                let is_download = stdin.fetched || has_saved(self);
                if is_download && shows_files(command) {
                    flow.fetched = true;
                } else if is_download && unpacks(command) {
                    self.unpacked = true;
                    let folder = unpacks_to(command);
                    // What a variable names can be any folder.
                    let is_named = |folder: &String| !folder.contains(['$', '%', '*']);
                    self.unpacked_anywhere |= !folder.as_ref().is_some_and(is_named);
                    self.unpacked_here |= folder.is_none();
                    let mut words = command.after(command.first);
                    let archive = words.find(|word| self.is_saved(&word.text));
                    let folder = folder.or_else(|| Some(stem_of(&archive?.text).to_string()));
                    if let Some(folder) = folder.filter(|folder| !folder.is_empty())
                        && self.unpacked_to.len() < MAX_FILES
                    {
                        self.unpacked_to.push(folder);
                    }
                }
                return;
            }
            "chmod" => {
                let mut modes = command.after(command.first);
                // `chmod 600` lets nobody start it.
                let is_plain = modes.next().is_some_and(|word| {
                    let digits = word.text.as_str();
                    digits.len() >= 3 && digits.chars().all(|c| matches!(c, '0' | '2' | '4' | '6'))
                });
                self.found.program |= !is_plain && has_saved(self);
                return;
            }
            "cat" | "gc" | "get-content" | "type" | "base64" | "base32" | "gunzip" | "zcat"
            | "xzcat" | "bzcat" | "head" | "tail" | "iconv" | "xxd" => {
                flow.fetched |= has_saved(self);
                return;
            }
            "mv" | "cp" | "move" | "copy" | "ren" | "move-item" | "copy-item" | "rename-item"
            | "install" | "ln" => {
                self.unpacked_anywhere |= self.unpacked;
                self.renamed(command, depth);
                return;
            }
            "cd" | "pushd" | "set-location" | "sl" | "push-location" => {
                if self.unpacked {
                    let mut words = command.after(command.first);
                    let folder = words.find(|word| !is_flag(&word.text));
                    self.in_archive = folder.is_some_and(|word| self.goes_into_archive(&word.text));
                    self.unpacked_anywhere = true;
                }
                return;
            }
            _ if !has_files && !self.unpacked => return,
            _ => {}
        }
        for (word, reader) in self.started(command) {
            let text = word.text.as_str();
            let is_local = text.starts_with("./") || text.starts_with(".\\");
            let from_archive =
                self.unpacked && (is_local || is_program(text)) && self.may_be_unpacked(text);
            self.found.runs |= match reader {
                Some(_) => self.is_saved_word(word) || self.is_script_of_archive(text),
                None => !is_data(text) && (self.is_saved(text) || from_archive),
            };
            let holds = self.reads_file(command, word, reader, depth);
            flow.holds.add(holds);
        }
    }

    /// Whether a folder is one that came out of an archive.
    fn goes_into_archive(&self, folder: &str) -> bool {
        let folder = plain_path(folder);
        if self.is_of_archive(&folder) {
            return true;
        }
        let is_deeper = !folder.is_empty() && !folder.starts_with(['/', '~', '-', '.', '$', '%']);
        // Only an archive that went to this folder can have brought one with any name.
        is_deeper && !folder.contains(':') && (self.in_archive || self.unpacked_here)
    }

    fn is_of_archive(&self, path: &str) -> bool {
        self.unpacked_to
            .iter()
            .any(|folder| is_within(path, folder))
    }

    /// Whether a file given to a shell or an interpreter came out of an archive.
    fn is_script_of_archive(&self, text: &str) -> bool {
        let is_script = is_program(text) || SCRIPT_FILES.contains(&ending(text));
        if !self.unpacked || !is_script || text.contains(char::is_whitespace) {
            return false;
        }
        let path = plain_path(text);
        let is_inside = !path.starts_with(['/', '~', '.', '$', '%']) && !path.contains(':');
        (self.in_archive && is_inside) || self.is_of_archive(&path)
    }

    fn may_be_unpacked(&self, file: &str) -> bool {
        let file = plain_path(file);
        self.unpacked_anywhere
            || !file.contains('/')
            || file.contains(['$', '%', '*'])
            || self.unpacked_to.iter().any(|to| file.starts_with(to))
    }

    /// Reads what the command wrote itself into a file that it now starts. Says what the file hands on
    /// could do.
    fn reads_file(
        &mut self,
        command: &Command,
        word: &Word,
        reader: Option<&str>,
        depth: usize,
    ) -> Found {
        let mut holds = Found::default();
        let known = self.named(&word.text);
        for file in [&word.text, &known] {
            let file = file_of(file);
            if file.is_empty() {
                continue;
            }
            self.held_run(file);
            if let Some(body) = self.own_files.get_mut(file).and_then(Option::take) {
                let reader = reader.map_or_else(|| reader_of_file(file, &body.text), Some);
                let interpreter = reader.filter(|name| INTERPRETERS.contains(name));
                holds.add(self.code(command, interpreter, &body, depth));
            }
        }
        holds
    }

    /// Notes what would happen if `file` was run, which counts at once for a file that runs by itself.
    pub(super) fn hold(&mut self, file: &str, holds: Found) {
        let name = self.name_of_file(file);
        if is_for_running(&name) {
            self.found.add(holds);
        } else {
            self.hold_any([file_of(&name).to_string()].into(), holds);
        }
    }

    pub(super) fn hold_any(&mut self, files: HashSet<String>, holds: Found) {
        if holds.is_risky() && self.held.len() < MAX_FILES {
            self.held.push((files, holds));
        }
    }

    pub(super) fn held_run(&mut self, file: &str) {
        for (files, holds) in &self.held {
            if files.contains(file) {
                self.found.add(*holds);
            }
        }
    }

    fn renamed(&mut self, command: &Command, depth: usize) {
        let words = command.after(command.first);
        let words: Vec<&Word> = words.filter(|word| !is_flag(&word.text)).collect();
        let Some((to, from)) = words.split_last() else {
            return;
        };
        for word in from {
            let file = file_of(&word.text);
            if self.is_saved(&word.text) {
                self.saved(&to.text, "");
            } else {
                let body = self.own_files.get(file).cloned().flatten();
                self.written(&to.text, body, depth);
            }
            for (files, _) in &mut self.held {
                if files.contains(file) {
                    files.insert(file_of(&to.text).into());
                }
            }
        }
    }

    /// The text that `cat` and the like show when the command wrote the file itself.
    pub(super) fn shown(&self, command: &Command) -> Option<Body> {
        let mut words = command.after(command.first);
        words.find_map(|word| self.own_files.get(file_of(&word.text)).cloned().flatten())
    }
}
