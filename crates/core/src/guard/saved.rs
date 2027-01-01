//! The files a command writes and reads, as what one chat's command prints of a stranger's text can
//! be read from a file by another chat.

use std::path::Path;

use super::parts;
use super::reader::{Place, Reader, UNKNOWN, as_on_disk, is_text};
use crate::commands::{Command, Shell, Way, Word};
use crate::outside::Prints;
use crate::worktrees::path_key;

/// Longer than any path, as a text that is given to a program can be.
const LONGEST: usize = 1000;

/// What a command does with files.
#[derive(Debug, Default)]
pub(crate) struct Files {
    /// Each with whether nothing stays of what was in it, as `path_key` spells them.
    pub written: Vec<(String, bool)>,
    /// What strangers wrote that it copies from one file to another, without showing it.
    pub copied: Vec<String>,
    /// One that it writes or copies holds some already.
    pub matters: bool,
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
/// Programs that show nothing of what is in the files they name.
const SHOW_NOTHING: [&str; 46] = [
    "rm",
    "rmdir",
    "rd",
    "ri",
    "del",
    "erase",
    "remove-item",
    "unlink",
    "shred",
    "trash",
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

impl Reader<'_> {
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

    /// What strangers wrote in the file, unless the command itself put something else there.
    fn held_in(&self, path: &str) -> Vec<String> {
        if self.protected.saved.is_empty() {
            return Vec::new();
        }
        let Some(at) = self.file_at(path) else {
            return Vec::new();
        };
        let files = self.protected.files.borrow();
        let is_it = |saved: &&Saved| {
            let fits = saved.parts.len() == at.len()
                && at.iter().zip(&saved.parts).all(|(a, b)| super::fits(a, b));
            let path = spelled(&saved.parts);
            let is_new = files
                .written
                .iter()
                .any(|(it, whole)| *whole && *it == path);
            fits && !is_new && Path::new(&path).is_file()
        };
        let held = self.protected.saved.iter().filter(is_it);
        held.flat_map(|saved| saved.what.clone()).collect()
    }

    fn writes(&self, path: &str, is_whole: bool) {
        let Some(at) = self.file_at(path) else {
            return;
        };
        if at.is_empty() || at.iter().any(|part| part.contains(['*', '?'])) {
            return;
        }
        let path = spelled(&at);
        let mut files = self.protected.files.borrow_mut();
        files.matters |= self.protected.saved.iter().any(|it| it.parts == at);
        if !files.written.contains(&(path.clone(), is_whole)) {
            files.written.push((path, is_whole));
        }
    }

    /// For the files a command is redirected from, and `to` for those it is redirected to.
    pub(super) fn redirects(&self, command: &Command, to: bool) {
        for (way, file) in &command.files {
            if (*way == Way::From) == to {
                continue;
            }
            for path in self.filled(file, &[]) {
                match way {
                    Way::From => self.shows(&path),
                    _ => self.writes(&path, *way == Way::Into),
                }
            }
        }
    }

    fn shows(&self, path: &str) {
        let held = self.held_in(path).into_iter();
        held.for_each(|what| self.prints(Prints::Unknown(what)));
    }

    /// `fed` holds the paths that the command gets as further words.
    pub(super) fn uses_files(&self, first: &Word, program: &str, rest: &[Word], fed: &[String]) {
        if self.shell == Shell::PowerShell && is_text(first) && !first.called {
            return;
        }
        if WRITE.contains(&program) {
            let has = |names: &[&str]| {
                let mut words = rest.iter().map(|word| word.text.to_lowercase());
                words.any(|word| names.contains(&&*word))
            };
            let adds = matches!(program, "add-content" | "ac") || has(&["-a", "-append"]);
            let named = self.paths(program, rest, &[]);
            return named.iter().for_each(|path| self.writes(path, !adds));
        }
        if COPY.contains(&program) {
            return self.copies(program, rest, fed);
        }
        if SHOW_NOTHING.contains(&program) || self.protected.saved.is_empty() {
            return;
        }
        for path in self.values(rest, fed).iter().chain(fed) {
            self.shows(path);
            // As in `--input=a.json` and `-d @a.json`.
            let inner = path.split_once('=').map_or(path.as_str(), |(_, it)| it);
            let inner = inner.trim_start_matches('@');
            if inner != path {
                self.shows(inner);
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
        let held: Vec<String> = from.iter().flat_map(|path| self.held_in(path)).collect();
        {
            let mut files = self.protected.files.borrow_mut();
            files.matters |= !held.is_empty();
            files.copied.extend(held);
        }
        let is_folder = to.ends_with(['/', '\\'])
            || self
                .file_at(&to)
                .is_some_and(|at| Path::new(&spelled(&at)).is_dir());
        if !is_folder {
            return self.writes(&to, true);
        }
        for path in &from {
            let name = path.trim_end_matches(['/', '\\']);
            let name = name.rsplit(['/', '\\']).next().unwrap_or_default();
            self.writes(&format!("{to}/{name}"), true);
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
        for name in ["a.json", "b.json"] {
            std::fs::write(folder.path().join(name), "[]").unwrap();
        }
        std::fs::create_dir(folder.path().join("sub")).unwrap();
        let file = path_key(&folder.path().join("a.json"));
        let protected = Protected {
            instead: Instead {
                browser: false,
                repo: Some("Owner/App".into()),
            },
            saved: vec![Saved::new(&file, vec![MIKAS.into()])],
            ..Protected::default()
        };
        let cwd = folder.path().to_string_lossy();
        assert_eq!(judge(command, shell, &cwd, &protected), None, "{command}");
        let mut files = protected.files.into_inner();
        let root = path_key(folder.path());
        for (path, _) in &mut files.written {
            *path = path.replace(&format!("{root}/"), "");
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
        ] {
            let (prints, _) = used(command, Shell::Bash);
            let what = Prints::Unknown(MIKAS.into());
            assert!(prints.contains(&what), "{command}: {prints:?}");
        }
        let (prints, _) = used(
            "Get-Content .\\a.json | ConvertFrom-Json",
            Shell::PowerShell,
        );
        assert_eq!(prints, [Prints::Unknown(MIKAS.into())]);

        for command in [
            "cat b.json",
            "ls -l a.json",
            "rm a.json",
            "echo a.json",
            "cp a.json sub/",
            "gh issue create -R a/b -t x --body-file a.json",
            "cargo test > a.json 2>&1; tail a.json",
            "cat \"$SOMEWHERE/a.json\"",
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
            let found = files
                .written
                .iter()
                .map(|(path, whole)| (path.as_str(), *whole));
            assert_eq!(found.collect::<Vec<_>>(), written, "{command}");
            assert_eq!(!files.copied.is_empty(), copied, "{command}");
        }
    }
}
