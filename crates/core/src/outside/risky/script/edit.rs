//! Tells a script that only edits files, whose texts run only when one of those files does.

use std::collections::HashSet;

use super::super::{Command, Item, Segment, Word, file_of, flatten, is_program};
use super::Language;
use super::lexer::Script;

const PYTHON_MODULES: [&str; 28] = [
    "__future__",
    "argparse",
    "base64",
    "bisect",
    "codecs",
    "collections",
    "copy",
    "csv",
    "dataclasses",
    "datetime",
    "difflib",
    "enum",
    "functools",
    "glob",
    "hashlib",
    "io",
    "itertools",
    "json",
    "math",
    "os",
    "pathlib",
    "re",
    "shutil",
    "string",
    "sys",
    "textwrap",
    "time",
    "typing",
];
const JS_MODULES: [&str; 6] = ["fs", "fs/promises", "path", "os", "url", "util"];
/// What of Python's `os` starts nothing.
const OS_PARTS: [&str; 20] = [
    "path", "environ", "getcwd", "listdir", "walk", "makedirs", "mkdir", "remove", "unlink",
    "rename", "replace", "sep", "linesep", "getenv", "chdir", "stat", "scandir", "fspath", "utime",
    "name",
];
/// Parts of a name that can start or download something, or reach what can.
const STARTING: [&str; 41] = [
    "subprocess",
    "runpy",
    "importlib",
    "ctypes",
    "pty",
    "fetch",
    "urlopen",
    "urlretrieve",
    "requests",
    "exec",
    "eval",
    "compile",
    "getattr",
    "globals",
    "locals",
    "vars",
    "builtins",
    "modules",
    "system",
    "popen",
    "startfile",
    "fork",
    "forkpty",
    "function",
    "constructor",
    "execsync",
    "execfile",
    "execfilesync",
    "spawn",
    "spawnsync",
    "child_process",
    "binding",
    "dlopen",
    "mainmodule",
    "globalthis",
    "global",
    "bun",
    "deno",
    "worker",
    "createrequire",
    "getbuiltinmodule",
];
/// Files that something runs without being told to.
const RUN_BY_OTHERS: [&str; 12] = [
    "makefile",
    "gnumakefile",
    "justfile",
    "dockerfile",
    "containerfile",
    "rakefile",
    "gemfile",
    "procfile",
    "package.json",
    "crontab",
    "sudoers",
    "authorized_keys",
];

/// The files a script may have written, unless it could run something itself or one of the files runs
/// by itself.
pub(super) fn files(
    command: &Command,
    script: &Script,
    language: Language,
) -> Option<HashSet<String>> {
    if script.calls_in_text || !matches!(language, Language::Python | Language::Js) {
        return None;
    }
    let mut words = Vec::new();
    for statement in &script.statements {
        if !imports_known(&statement.items, language) {
            return None;
        }
        flatten(&statement.items, &mut words);
    }
    if words
        .iter()
        .any(|word| !word.quoted && can_start(word, language))
    {
        return None;
    }
    let prints_to = command.words.iter().enumerate();
    let mut prints_to = prints_to.filter(|(_, word)| word.is_some_and(|word| word.text == ">"));
    if prints_to.any(|(at, _)| command.words.get(at + 1).copied().flatten().is_none()) {
        return None;
    }
    let is_name = |word: &&&Word| !word.text.contains(char::is_whitespace) && word.text.len() < 300;
    let mut files = HashSet::new();
    let named = words.iter().filter(|word| word.quoted);
    let around = command.after(command.first);
    let around: Vec<&Word> = around.filter(|word| !word.text.starts_with('-')).collect();
    for word in named.filter(is_name).chain(around.iter().filter(is_name)) {
        if runs_by_itself(&word.text) {
            return None;
        }
        files.insert(file_of(&word.text).to_string());
    }
    files.remove("");
    Some(files)
}

fn runs_by_itself(file: &str) -> bool {
    let name = file_of(file);
    let is_dotted = |part: &str| part.starts_with('.') && part.trim_matches('.').len() > 1;
    let has_ending = name.contains('.');
    is_program(file)
        || RUN_BY_OTHERS.contains(&name)
        || file.split(['/', '\\']).any(is_dotted)
        || (file.starts_with(['/', '~']) && file.len() > 1 && !has_ending)
        || is_autostart(file)
}

/// Whether something in this folder or of this name is started without anybody asking for it.
pub(in super::super) fn is_autostart(file: &str) -> bool {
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
        "/etc/ld.so.preload",
    ];
    let is_profile = name.starts_with('.')
        && (name.ends_with("rc") || name.ends_with("profile") || name.ends_with("_login"))
        && ["bash", "zsh", "profile", "ksh", "csh"]
            .iter()
            .any(|shell| name.contains(shell));
    is_profile || folders.iter().any(|folder| file.contains(folder))
}

fn can_start(word: &Word, language: Language) -> bool {
    let mut parts = word.text.split('.').peekable();
    let is_js_function = word.raw.starts_with("function") && word.raw.len() == "function".len();
    // In Python these are plain names, and `global` only says where one is from.
    let is_plain = |part: &str| {
        let names = ["global", "function", "constructor", "binding", "worker"];
        language == Language::Python && names.contains(&part)
    };
    let mut before = "";
    parts.any(|part| {
        let is_pattern = before == "re" && part == "compile";
        let is_os =
            before == "os" && !OS_PARTS.contains(&part) && !matches!(part, "eol" | "tmpdir");
        before = part;
        is_os
            || (STARTING.contains(&part) && !is_js_function && !is_pattern && !is_plain(part))
            || (part.starts_with("__") && !matches!(part, "__file__" | "__name__" | "__future__"))
            || part.contains("spawn")
            || (part.starts_with("exec") && part.len() <= 7)
    })
}

fn imports_known(items: &[Item], language: Language) -> bool {
    let word = |at: usize| match items.get(at) {
        Some(Item::Word(word)) => Some(word),
        _ => None,
    };
    let text = |at: usize| word(at).map_or("", |word| word.text.as_str());
    if language == Language::Python {
        let is_known = |module: &str| {
            let root = module.split('.').next().unwrap_or(module);
            PYTHON_MODULES.contains(&root)
        };
        return match text(0) {
            "from" => is_known(text(1)),
            "import" => {
                let mut is_alias = false;
                (1..items.len()).all(|at| {
                    let skips = is_alias || text(at) == "as";
                    is_alias = text(at) == "as";
                    skips || is_known(text(at))
                })
            }
            _ => true,
        };
    }
    let is_known = |module: &str| {
        let module = module.strip_prefix("node:").unwrap_or(module);
        JS_MODULES.contains(&module)
    };
    let mut at = 0;
    while at < items.len() {
        let is_fine = match (&items[at], items.get(at + 1)) {
            (Item::Word(word), Some(Item::Group(sub)))
                if !word.quoted && matches!(word.text.as_str(), "require" | "import") =>
            {
                match sub.inside.as_slice() {
                    [segment] => match segment.items.as_slice() {
                        [Item::Word(module)] => module.quoted && is_known(&module.text),
                        [] => true,
                        _ => word.text == "import" && at == 0,
                    },
                    _ => false,
                }
            }
            (Item::Word(word), Some(Item::Word(module)))
                if !word.quoted
                    && module.quoted
                    && matches!(word.text.as_str(), "from" | "import") =>
            {
                is_known(&module.text)
            }
            (Item::Word(word), _) if !word.quoted && word.text == "require" => false,
            (Item::Group(sub), _) => {
                let known = |segment: &Segment| imports_known(&segment.items, language);
                sub.inside.iter().all(known)
            }
            _ => true,
        };
        if !is_fine {
            return false;
        }
        at += 1;
    }
    true
}
