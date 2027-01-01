//! What npm, make and the like run, as their own files name it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::Value;

/// How far up a runner's file is looked for.
const MOST_ABOVE: usize = 12;
/// How often a variable may stand for another one.
const MOST_FILLED: usize = 3;

/// The commands a runner starts, as one script.
pub(super) struct Tasks {
    /// The folder they run in.
    pub folder: PathBuf,
    /// In words for the owner.
    pub whose: String,
    pub lines: String,
}

/// What `program` would run in `folder` with these words, `None` for one that runs no task Feresa
/// can read.
pub(super) fn tasks(program: &str, words: &[String], folder: &Path) -> Option<Tasks> {
    match program {
        "npm" | "pnpm" | "yarn" | "bun" => of_package(program, words, folder),
        "make" | "gmake" | "mingw32-make" => {
            let names = ["GNUmakefile", "makefile", "Makefile"];
            of_rules(words, folder, &names, 1)
        }
        "just" => of_rules(
            words,
            folder,
            &["justfile", "Justfile", ".justfile"],
            MOST_ABOVE,
        ),
        _ => None,
    }
}

/// The value of an option, as a word of its own or after a `=`.
fn given<'w>(words: &'w [String], names: &[&str]) -> Option<&'w str> {
    words.iter().enumerate().find_map(|(at, word)| {
        if names.contains(&word.as_str()) {
            return words.get(at + 1).map(String::as_str);
        }
        let (name, value) = word.split_once('=')?;
        names.contains(&name).then_some(value)
    })
}

fn beside(folder: &Path, names: &[&str], above: usize) -> Option<PathBuf> {
    let files = folder.ancestors().take(above);
    let mut files = files.flat_map(|folder| names.iter().map(|name| folder.join(name)));
    files.find(|file| file.is_file())
}

fn text_of(file: &Path) -> Option<String> {
    match super::scripts::read(file)? {
        super::scripts::Script::Text(text) => Some(text),
        super::scripts::Script::TooLong { .. } => None,
    }
}

fn of_package(program: &str, words: &[String], folder: &Path) -> Option<Tasks> {
    let at = ["-C", "--prefix", "--dir", "--cwd"];
    let named = given(words, &at);
    let folder = named.map_or_else(|| folder.to_owned(), |named| folder.join(named));
    let mut plain = words
        .iter()
        .take_while(|word| *word != "--")
        .filter(|word| !word.starts_with('-') && Some(word.as_str()) != named);
    let first = plain.next().map_or("install", String::as_str);
    let names = match first {
        "run" | "run-script" => vec![plain.next()?.as_str()],
        "t" | "tst" => vec!["test"],
        "i" | "ci" | "install" => vec!["install", "prepare"],
        // The others also take the name of a script for a command of their own.
        "test" | "start" | "stop" | "restart" => vec![first],
        _ if program != "npm" => vec![first],
        _ => return None,
    };
    let file = beside(&folder, &["package.json"], MOST_ABOVE)?;
    let said: Value = serde_json::from_str(&text_of(&file)?).ok()?;
    let lines = names.iter().flat_map(|name| {
        let around = [
            format!("pre{name}"),
            (*name).to_owned(),
            format!("post{name}"),
        ];
        around.map(|name| said["scripts"][&name].as_str().map(str::to_owned))
    });
    let lines: Vec<String> = lines.flatten().collect();
    (!lines.is_empty()).then(|| Tasks {
        folder: file.parent().unwrap_or(&folder).to_owned(),
        whose: format!("{program} {}", names[0]),
        lines: lines.join("\n"),
    })
}

/// One target of a Makefile or a recipe of a justfile.
#[derive(Default)]
struct Rule {
    names: Vec<String>,
    needs: Vec<String>,
    lines: Vec<String>,
}

fn of_rules(words: &[String], folder: &Path, names: &[&str], above: usize) -> Option<Tasks> {
    let at = given(words, &["-C", "--directory", "-d", "--working-directory"]);
    let folder = at.map_or_else(|| folder.to_owned(), |at| folder.join(at));
    let named = given(words, &["-f", "--file", "--makefile", "--justfile"]);
    let file = match named {
        Some(named) => folder.join(named),
        None => beside(&folder, names, above)?,
    };
    let text = text_of(&file)?;
    let (rules, mut vars) = rules(&text);
    vars.entry("MAKE".into()).or_insert_with(|| "make".into());
    let is_number = |word: &str| word.chars().all(|c| c.is_ascii_digit());
    let mut asked: Vec<String> = Vec::new();
    for word in words.iter().filter(|word| !word.starts_with('-')) {
        if let Some((name, value)) = word.split_once('=') {
            vars.insert(name.to_owned(), value.to_owned());
        } else if ![at, named].contains(&Some(word)) && !is_number(word) {
            asked.push(word.clone());
        }
    }
    if asked.is_empty() {
        let first = rules.iter().flat_map(|rule| &rule.names);
        asked.extend(
            first
                .into_iter()
                .find(|name| !name.starts_with('.'))
                .cloned(),
        );
    }
    let whose = asked.first()?.clone();
    let (mut seen, mut lines) = (HashSet::new(), Vec::new());
    while let Some(name) = asked.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        for rule in rules.iter().filter(|rule| rule.names.contains(&name)) {
            asked.extend(rule.needs.iter().cloned());
            lines.extend(rule.lines.iter().map(|line| filled(line, &vars)));
        }
    }
    let of = file.file_name().unwrap_or_default().to_string_lossy();
    let folder = match at.is_some() || above == 1 {
        true => folder,
        false => file.parent().unwrap_or(&folder).to_owned(),
    };
    (!lines.is_empty()).then(|| Tasks {
        folder,
        whose: format!("{whose} of the {of}"),
        lines: lines.join("\n"),
    })
}

fn rules(text: &str) -> (Vec<Rule>, HashMap<String, String>) {
    let (mut rules, mut vars): (Vec<Rule>, _) = (Vec::new(), HashMap::new());
    for line in text.lines() {
        if line.starts_with([' ', '\t']) {
            if let Some(rule) = rules.last_mut().filter(|_| !line.trim().is_empty()) {
                let line = line.trim().trim_start_matches(['@', '-', '+']);
                rule.lines.push(line.to_owned());
            }
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let equals = line.find('=').unwrap_or(line.len());
        // `:` stands before the needs of a target, and in front of the `=` of `:=`.
        let colon = line
            .find(':')
            .filter(|at| !line[at + 1..].starts_with([':', '=']));
        // A recipe's argument can have a value of its own before the colon.
        let is_rule = colon.is_some_and(|at| at < equals || line[..equals].trim().contains(' '));
        if let Some(at) = colon.filter(|_| is_rule) {
            let (needs, own) = line[at + 1..]
                .split_once(';')
                .unwrap_or((&line[at + 1..], ""));
            let words = |text: &str| -> Vec<String> {
                let words = text.split_whitespace();
                words
                    .map(|word| word.trim_start_matches('@').to_owned())
                    .collect()
            };
            rules.push(Rule {
                names: words(&line[..at]),
                needs: words(needs),
                lines: own.split_terminator('\n').map(str::to_owned).collect(),
            });
        } else if let Some((name, value)) = line.split_once('=') {
            let name = name.trim_end_matches([':', '?', '+', ' ']).trim();
            let value = value.trim().trim_matches(['"', '\'']);
            vars.insert(name.to_owned(), value.to_owned());
        }
    }
    (rules, vars)
}

/// The line as the shell gets it, as far as the file tells.
fn filled(line: &str, vars: &HashMap<String, String>) -> String {
    let mut line = line.to_owned();
    for _ in 0..MOST_FILLED {
        for (name, value) in vars {
            for stands in [
                format!("$({name})"),
                format!("${{{name}}}"),
                format!("{{{{{name}}}}}"),
                format!("{{{{ {name} }}}}"),
            ] {
                line = line.replace(&stands, value);
            }
        }
    }
    line.replace("$$", "$")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(file: &str, text: &str, command: &str) -> Option<String> {
        let folder = feresa_testing::tempdir().unwrap();
        std::fs::write(folder.path().join(file), text).unwrap();
        let words: Vec<String> = command.split(' ').map(str::to_owned).collect();
        let found = tasks(&words[0], &words[1..], folder.path());
        found.map(|it| it.lines)
    }

    #[test]
    fn a_task_is_read_from_the_runners_file() {
        let package =
            r#"{"scripts": {"pretest": "echo a", "test": "vitest", "issues": "bash i.sh"}}"#;
        let make =
            "GH = gh issue\nall: list\n\techo done\nlist: FORCE\n\t@$(GH) list\nother:\n\tls\n";
        let just = "set shell := [\"bash\", \"-c\"]\nissues n='5': build\n    gh issue view {{n}}\nbuild:\n    cargo build\n";
        for (file, text, command, found) in [
            (
                "package.json",
                package,
                "npm run issues -- x",
                Some("bash i.sh"),
            ),
            ("package.json", package, "npm test", Some("echo a\nvitest")),
            ("package.json", package, "yarn issues", Some("bash i.sh")),
            ("package.json", package, "npm run nothing", None),
            ("package.json", package, "npm view issues", None),
            ("Makefile", make, "make", Some("echo done\ngh issue list")),
            ("Makefile", make, "make -j 4 other", Some("ls")),
            ("Makefile", make, "make list GH=ls", Some("ls list")),
            (
                "justfile",
                just,
                "just issues",
                Some("gh issue view {{n}}\ncargo build"),
            ),
        ] {
            assert_eq!(lines(file, text, command).as_deref(), found, "{command}");
        }
    }
}
