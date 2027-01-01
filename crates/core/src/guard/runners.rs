//! What npm, make and the like run, as their own files name it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::Value;

/// How far up a runner's file is looked for.
const MOST_ABOVE: usize = 12;
/// How often a variable may stand for another one.
const MOST_FILLED: usize = 3;
/// How much all lines of a file may come to. One with variables that stand for many others each can
/// be made to have no end.
const MOST_GROWN: usize = 256 * 1024;
/// How many folders are looked at for a package of the workspace.
const MOST_PACKAGES: usize = 300;

/// The commands a runner starts, as one script.
pub(super) struct Tasks {
    /// The folder they run in.
    pub folder: PathBuf,
    /// In words for the owner.
    pub whose: String,
    pub lines: String,
    /// There are more than were read.
    pub is_long: bool,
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

/// The values of an option, each as a word of its own or after a `=`.
fn all_given<'w>(words: &'w [String], names: &[&str]) -> Vec<&'w str> {
    let given = words.iter().enumerate().filter_map(|(at, word)| {
        if names.contains(&word.as_str()) {
            return words.get(at + 1).map(String::as_str);
        }
        let (name, value) = word.split_once('=')?;
        names.contains(&name).then_some(value)
    });
    given.collect()
}

fn given<'w>(words: &'w [String], names: &[&str]) -> Option<&'w str> {
    all_given(words, names).first().copied()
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
    let of: &[&str] = match program {
        "npm" => &["-w", "--workspace"],
        "pnpm" | "bun" => &["-F", "--filter"],
        _ => &[],
    };
    let named = given(words, &at);
    let folder = named.map_or_else(|| folder.to_owned(), |named| folder.join(named));
    let mut of_packages = all_given(words, of);
    let is_value = |place: usize| {
        let before = place.checked_sub(1).map(|before| words[before].as_str());
        before.is_some_and(|it| at.contains(&it) || of.contains(&it))
    };
    let plain = words.iter().enumerate();
    let plain = plain.take_while(|(_, word)| *word != "--");
    let plain = plain.filter(|(at, word)| !word.starts_with('-') && !is_value(*at));
    let mut plain = plain.map(|(_, word)| word);
    let mut first = plain.next().map_or("install", String::as_str);
    if (program, first) == ("yarn", "workspace") {
        of_packages.push(plain.next()?);
        first = plain.next()?;
    }
    let names = match first {
        "run" | "run-script" => vec![plain.next()?.as_str()],
        "t" | "tst" => vec!["test"],
        "i" | "ci" | "install" => vec!["install", "prepare"],
        // The others also take the name of a script for a command of their own.
        "test" | "start" | "stop" | "restart" => vec![first],
        _ if program != "npm" => vec![first],
        _ => return None,
    };
    let own = beside(&folder, &["package.json"], MOST_ABOVE)?;
    let folder = own.parent().unwrap_or(&folder).to_owned();
    let packages: Vec<PathBuf> = match of_packages.is_empty() {
        true => vec![folder.clone()],
        false => of_packages
            .iter()
            .filter_map(|named| package_in(&folder, named))
            .collect(),
    };
    let mut lines = Vec::new();
    for package in &packages {
        let Some(said) = package_at(package) else {
            continue;
        };
        if *package != folder {
            lines.push(format!("cd '{}'", package.to_string_lossy()));
        }
        for name in &names {
            let around = [
                format!("pre{name}"),
                (*name).to_owned(),
                format!("post{name}"),
            ];
            let own = around.iter().map(|name| said["scripts"][name].as_str());
            lines.extend(own.flatten().map(str::to_owned));
        }
    }
    (!lines.is_empty()).then(|| Tasks {
        folder,
        whose: format!("{program} {}", names[0]),
        lines: lines.join("\n"),
        is_long: false,
    })
}

fn package_at(folder: &Path) -> Option<Value> {
    serde_json::from_str(&text_of(&folder.join("package.json"))?).ok()
}

/// The folder of a package of the workspace in `root`, by its path or its name.
fn package_in(root: &Path, named: &str) -> Option<PathBuf> {
    let named = named.trim_matches(['.', '^', '{', '}']);
    let there = root.join(named.trim_start_matches('/'));
    if there.join("package.json").is_file() {
        return Some(there);
    }
    let folders_in = |folder: &PathBuf| -> Vec<PathBuf> {
        let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let entries = entries.filter(|it| {
            let name = it.file_name();
            let is_hidden = name.to_string_lossy().starts_with('.');
            !is_hidden && name != "node_modules" && it.file_type().is_ok_and(|it| it.is_dir())
        });
        entries.take(MOST_PACKAGES).map(|it| it.path()).collect()
    };
    let first = folders_in(&root.to_owned());
    let second = first.iter().flat_map(folders_in);
    let mut all = first.iter().cloned().chain(second).take(MOST_PACKAGES);
    all.find(|folder| {
        let said = package_at(folder);
        let name = said.as_ref().and_then(|said| said["name"].as_str());
        name.is_some_and(|name| name == named || name.ends_with(&format!("/{named}")))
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
    let mut by_name: HashMap<&str, Vec<&Rule>> = HashMap::new();
    for rule in &rules {
        for name in &rule.names {
            by_name.entry(name).or_default().push(rule);
        }
    }
    let (mut seen, mut lines) = (HashSet::new(), Vec::new());
    let mut filler = Filler {
        vars: &vars,
        left: MOST_GROWN,
    };
    while let Some(name) = asked.pop().filter(|_| filler.left > 0) {
        if !seen.insert(name.clone()) {
            continue;
        }
        for rule in by_name.get(name.as_str()).into_iter().flatten() {
            filler.left = filler.left.saturating_sub(rule.needs.len());
            asked.extend(rule.needs.iter().take(filler.left).cloned());
            for line in &rule.lines {
                lines.push(filler.line(line));
                if filler.left == 0 {
                    break;
                }
            }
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
        is_long: filler.left == 0,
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

/// Writes lines as the shell gets them, as far as the file tells.
struct Filler<'v> {
    vars: &'v HashMap<String, String>,
    /// How much more it may write.
    left: usize,
}

impl Filler<'_> {
    fn line(&mut self, line: &str) -> String {
        let mut out = String::new();
        self.left = self.left.saturating_sub(1);
        self.fill(line, MOST_FILLED, &mut out);
        out
    }

    /// `depth` is how often a variable in it can still stand for another one.
    fn fill(&mut self, text: &str, depth: usize, out: &mut String) {
        let vars = self.vars;
        let mut rest = text;
        while let Some(c) = rest.chars().next().filter(|_| self.left > 0) {
            self.left -= 1;
            if let Some(after) = rest.strip_prefix("$$") {
                out.push('$');
                rest = after;
                continue;
            }
            let signs = [("$(", ")"), ("${", "}"), ("{{", "}}")];
            let stands = signs.iter().find_map(|(from, to)| {
                let inner = rest.strip_prefix(from)?;
                let is_in = |c: char| c.is_alphanumeric() || "_-. ".contains(c);
                let end = inner.find(|c| !is_in(c))?;
                let value = vars.get(inner[..end].trim())?;
                Some((value, inner[end..].strip_prefix(to)?))
            });
            match stands.filter(|_| depth > 0) {
                Some((value, after)) => {
                    self.fill(value, depth - 1, out);
                    rest = after;
                }
                None => {
                    out.push(c);
                    rest = &rest[c.len_utf8()..];
                }
            }
        }
    }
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
            ("package.json", package, "yarn workspace nothing test", None),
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

    #[test]
    fn a_task_of_a_package_in_the_workspace_is_read_there() {
        let folder = feresa_testing::tempdir().unwrap();
        let package = folder.path().join("packages").join("web");
        std::fs::create_dir_all(&package).unwrap();
        for (at, text) in [
            (folder.path(), r#"{"scripts": {"list": "echo root"}}"#),
            (
                &package,
                r#"{"name": "@o/web", "scripts": {"list": "bash i.sh"}}"#,
            ),
        ] {
            std::fs::write(at.join("package.json"), text).unwrap();
        }
        for command in [
            "npm -w packages/web run list",
            "npm run list --workspace=@o/web",
            "pnpm --filter web list",
            "yarn workspace @o/web list",
        ] {
            let words: Vec<String> = command.split(' ').map(str::to_owned).collect();
            let found = tasks(&words[0], &words[1..], folder.path()).unwrap().lines;
            assert!(found.ends_with("bash i.sh"), "{command}: {found}");
            assert!(found.starts_with("cd '"), "{command}: {found}");
        }
        assert_eq!(
            tasks("npm", &["run".into(), "list".into()], folder.path())
                .unwrap()
                .lines,
            "echo root"
        );
    }

    #[test]
    fn variables_that_stand_for_each_other_many_times_come_to_an_end() {
        let refers = |to: &str| format!("$({to})").repeat(2000);
        let make = format!(
            "A = {}\nB = {}\nC = {}\nD = gh issue list\nall:\n\t$(A)\n",
            refers("B"),
            refers("C"),
            refers("D"),
        );
        let folder = feresa_testing::tempdir().unwrap();
        std::fs::write(folder.path().join("Makefile"), make).unwrap();
        let found = tasks("make", &[], folder.path()).unwrap();
        assert!(found.is_long);
        assert!(found.lines.len() <= MOST_GROWN);
    }
}
