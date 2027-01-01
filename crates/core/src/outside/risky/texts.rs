//! Finds the commands that a program takes as a text in a way of its own: a setting of Git's, a script
//! for `package.json`, a line for a database or an editor.

use super::{Body, Command, Flow, Item, Open, Study, Word, flatten, name_of, text_at};

/// Variables that hold a command which another program starts.
const VARIABLES: [&str; 26] = [
    "git_pager",
    "git_editor",
    "git_sequence_editor",
    "git_ssh",
    "git_ssh_command",
    "git_askpass",
    "git_external_diff",
    "git_proxy_command",
    "ssh_askpass",
    "pager",
    "manpager",
    "systemd_pager",
    "aws_pager",
    "delta_pager",
    "bat_pager",
    "psql_pager",
    "psql_editor",
    "gh_pager",
    "gh_editor",
    "gh_browser",
    "editor",
    "visual",
    "browser",
    "lessopen",
    "lessclose",
    "prompt_command",
];
/// Commands that give variables their values.
const SETTERS: [&str; 7] = [
    "export", "declare", "typeset", "readonly", "local", "set", "env",
];
/// Variables of a Makefile that it runs.
const MAKE_VARIABLES: [&str; 17] = [
    "shell",
    ".shellflags",
    "cc",
    "cxx",
    "cpp",
    "ld",
    "ar",
    "as",
    "rm",
    "install",
    "make",
    "python",
    "node",
    "npm",
    "cargo",
    "go",
    "docker",
];
/// Options of Git's commands that are followed by a command.
const GIT_OPTIONS: [&str; 13] = [
    "-x",
    "--exec",
    "--extcmd",
    "--upload-pack",
    "--receive-pack",
    "--open-files-in-pager",
    "--tree-filter",
    "--index-filter",
    "--env-filter",
    "--msg-filter",
    "--parent-filter",
    "--commit-filter",
    "--tag-name-filter",
];
const SSH_KEYS: [&str; 4] = [
    "proxycommand",
    "localcommand",
    "remotecommand",
    "knownhostscommand",
];
const EDITORS: [&str; 8] = [
    "vim",
    "nvim",
    "vi",
    "ex",
    "gvim",
    "view",
    "emacs",
    "emacsclient",
];
const DATABASES: [&str; 9] = [
    "psql", "pgcli", "mysql", "mariadb", "mycli", "sqlite3", "sqlite", "litecli", "duckdb",
];
/// Calls in an editor's own language that run a text.
const EDITOR_CALLS: [&str; 9] = [
    "system(",
    "systemlist(",
    "jobstart(",
    "termopen(",
    "os.execute(",
    "io.popen(",
    "shell-command",
    "call-process",
    "start-process",
];

/// Programs that start the program in their words.
fn is_runner(name: &str) -> bool {
    matches!(
        name,
        "npx" | "bunx" | "pnpx" | "npm" | "pnpm" | "yarn" | "bun"
    )
}

/// The program that a command is about, which `npx` and the like only start.
pub(super) fn tool_of<'a>(command: &Command<'a>) -> &'a str {
    if !is_runner(command.name) {
        return command.name;
    }
    let is_plain = |word: &&Word| {
        let text = word.text.as_str();
        !text.starts_with('-') && !matches!(text, "exec" | "dlx" | "x")
    };
    let tool = command.after(command.first).find(is_plain);
    let tool = tool.map_or("", |word| word.text.as_str());
    name_of(tool.split_once('@').map_or(tool, |(name, _)| name))
}

/// Whether a setting of Git's with this name holds a command.
fn is_git_command(key: &str) -> bool {
    let (section, name) = match (key.split_once('.'), key.rsplit_once('.')) {
        (Some((section, _)), Some((_, name))) => (section, name),
        _ => return false,
    };
    match section {
        "alias" | "pager" => true,
        "core" => matches!(
            name,
            "pager" | "editor" | "sshcommand" | "askpass" | "fsmonitor" | "gitproxy"
        ),
        "sequence" => name == "editor",
        "credential" => name == "helper",
        "diff" => matches!(name, "external" | "command" | "textconv"),
        "interactive" => name == "difffilter",
        "difftool" | "mergetool" | "browser" | "man" | "trailer" => {
            matches!(name, "cmd" | "command" | "path")
        }
        "merge" => name == "driver",
        "filter" => matches!(name, "clean" | "smudge" | "process"),
        "gpg" => matches!(name, "program" | "defaultkeycommand"),
        "submodule" => name == "update",
        "remote" => matches!(name, "uploadpack" | "receivepack"),
        "uploadpack" => name == "packobjectshook",
        "tar" => name == "command",
        _ => false,
    }
}

/// The command in the value of a setting of Git's. An alias without a `!` goes on from `git`.
fn git_value(key: &str, value: &str) -> Option<String> {
    let key = key.to_ascii_lowercase();
    if !is_git_command(&key) {
        return None;
    }
    Some(match value.trim_start().strip_prefix('!') {
        Some(code) => code.into(),
        None if key.starts_with("alias.") => format!("git {value}"),
        None => value.into(),
    })
}

fn git_setting(setting: &str) -> Option<String> {
    let (key, value) = setting.split_once('=')?;
    git_value(key, value)
}

/// The command in the variable `name`, when another program starts what that holds.
pub(super) fn in_variable(name: &str, value: &str) -> Option<String> {
    if name.starts_with("git_config_value_") {
        return Some(value.trim_start().trim_start_matches('!').into());
    }
    if name == "git_config_parameters" {
        return git_setting(&value.trim_matches('\'').replace("'='", "="));
    }
    VARIABLES.contains(&name).then(|| value.into())
}

/// `NAME=value` in one word, with the name in lower case.
pub(super) fn assigned(word: &Word) -> Option<(&str, &str)> {
    let (name, _) = word.text.split_once('=')?;
    let is_name = !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_alphanumeric() || c == '_');
    is_name.then(|| (name, &word.raw[name.len() + 1..]))
}

/// Whether a variable of this name can be one that other programs read, and is not only the
/// shell's own.
pub(super) fn is_for_all(name: &str) -> bool {
    !name.contains(|c: char| c.is_ascii_lowercase())
}

/// The value of an option, in the word after it or behind its `=`.
fn option_value<'a>(
    before: &str,
    word: &'a Word,
    is_option: impl Fn(&str) -> bool,
) -> Option<&'a str> {
    if is_option(before) {
        return Some(&word.raw);
    }
    let (option, _) = word.text.split_once('=')?;
    (option.starts_with("--") && is_option(option)).then(|| &word.raw[option.len() + 1..])
}

/// The command that `word`, after the word `before`, gives to `program`. `verbs` are the first plain
/// words, such as `config set`.
fn in_word(program: &str, verbs: &[&str], before: &str, word: &Word) -> Option<String> {
    let (raw, text) = (word.raw.as_str(), word.text.as_str());
    match program {
        "git" => {
            if let Some(setting) = option_value(before, word, |it| matches!(it, "-c" | "--config"))
            {
                return git_setting(setting);
            }
            if is_git_command(before) && verbs.contains(&"config") {
                return git_value(before, raw);
            }
            option_value(before, word, |it| GIT_OPTIONS.contains(&it)).map(Into::into)
        }
        "gh" => {
            let is_key = matches!(before, "pager" | "editor" | "browser");
            if verbs.contains(&"config") && is_key {
                return Some(raw.into());
            }
            let is_alias = verbs.starts_with(&["alias", "set"]);
            is_alias.then(|| raw.trim_start_matches('!').into())
        }
        "ssh" | "scp" | "sftp" | "rsync" => {
            if program == "rsync"
                && let Some(code) = option_value(before, word, |it| matches!(it, "-e" | "--rsh"))
            {
                return Some(code.into());
            }
            let setting = match before {
                "-o" => raw,
                _ => raw.strip_prefix("-o")?,
            };
            let (key, value) = setting.split_once(['=', ' '])?;
            let is_command = SSH_KEYS.contains(&key.to_ascii_lowercase().as_str());
            is_command.then(|| value.into())
        }
        "npm" | "pnpm" | "yarn" | "bun" => {
            if verbs.contains(&"set-script") {
                return Some(raw.into());
            }
            let (key, _) = text.split_once('=')?;
            let value = &raw[key.len() + 1..];
            let sets = verbs.contains(&"pkg") && verbs.contains(&"set");
            match sets && key.starts_with("scripts") {
                // A table of scripts, each text of which can be one.
                true if key == "scripts" => Some(value.replace(['"', '{', '}', ','], "\n")),
                true => Some(value.into()),
                false => None,
            }
        }
        "make" | "gmake" | "mingw32-make" | "nmake" => {
            let (name, _) = text.split_once('=')?;
            let value = &raw[name.len() + 1..];
            let name = name.trim_end_matches([':', '?', '+']);
            (name == "--eval" || MAKE_VARIABLES.contains(&name)).then(|| value.into())
        }
        _ if SETTERS.contains(&program) => {
            let (name, value) = assigned(word)?;
            in_variable(name, value)
        }
        "setx" => in_variable(before, raw),
        _ => None,
    }
}

/// The command after `git bisect run` or `git submodule foreach`, in the words that come last.
fn in_rest(command: &Command, verbs: &[&str]) -> Option<String> {
    let last = verbs.windows(2).find_map(|pair| match pair {
        ["bisect", "run"] | ["submodule", "foreach"] => Some(pair[1]),
        _ => None,
    })?;
    let mut words = command.after(command.first);
    words.find(|word| word.text == last);
    let words: Vec<&Word> = words
        .skip_while(|word| word.text.starts_with('-'))
        .collect();
    if let [only] = words.as_slice() {
        return Some(only.raw.clone());
    }
    let quoted = words.iter().map(|word| match word.quoted {
        true => format!("'{}'", word.raw),
        false => word.raw.clone(),
    });
    Some(quoted.collect::<Vec<_>>().join(" "))
}

/// What stands in the quotes that `text` starts with, after brackets and spaces.
fn in_quotes(text: &str) -> Option<&str> {
    let text = text.trim_start_matches([' ', '(', '[', '{', '\\']);
    let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let inside = &text[1..];
    Some(&inside[..inside.rfind(quote).unwrap_or(inside.len())])
}

/// The commands in the lines that a database client is given.
fn in_database(program: &str, text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for line in text.lines() {
        let line = line.trim_start();
        // All but SQLite's clients take `\!`, in the middle of a line too.
        if let Some((_, code)) = line.split_once("\\!") {
            found.push(code.into());
        }
        let (first, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let first = first.to_ascii_lowercase();
        let is_shell = match program {
            "mysql" | "mariadb" | "mycli" => first == "system",
            "sqlite3" | "sqlite" | "litecli" | "duckdb" => {
                matches!(first.as_str(), ".shell" | ".system" | ".sh" | ".sy")
            }
            _ => false,
        };
        let is_piped = matches!(
            first.as_str(),
            ".output" | ".once" | ".import" | ".read" | "\\o" | "\\g"
        );
        if is_shell {
            found.push(rest.into());
        } else if let Some(code) = rest.trim_start_matches(['"', '\'']).strip_prefix('|')
            && is_piped
        {
            found.push(code.trim_end_matches(['"', '\'']).into());
        }
        let lower = line.to_ascii_lowercase();
        let program = lower
            .find("program")
            .map(|at| &line[at + "program".len()..]);
        if let Some(code) = program.and_then(in_quotes)
            && lower.contains("copy")
        {
            found.push(code.into());
        }
    }
    found
}

/// The commands in the lines that an editor is given to run.
fn in_editor(text: &str) -> Vec<String> {
    const MOST: usize = 20;
    let mut found = Vec::new();
    for line in text.lines().take(MOST) {
        // `!ls`, `silent !ls`, `%!sort` and `r !ls`, but not `q!`.
        if let Some((_, code)) = line.split_once('!') {
            found.push(code.into());
        }
        let calls = EDITOR_CALLS.iter().filter_map(|call| {
            let at = line.find(call)? + call.len();
            let rest = &line[at..];
            Some(&rest[rest.find(['"', '\''])?..])
        });
        // `(call-process "sh" nil nil nil "-c" "ls")` has its command last.
        for code in calls.filter_map(in_quotes) {
            let last = code.rsplit(['"', '\'']).next().unwrap_or(code);
            found.extend([code.replace('\\', ""), last.into()]);
        }
    }
    found
}

/// The name and value in `[Environment]::SetEnvironmentVariable('NAME', 'value')`.
fn in_method(command: &Command) -> Option<String> {
    command.items.windows(2).find_map(|pair| match pair {
        [Item::Word(method), sub @ Item::Group(_)]
            if method.text.ends_with("::setenvironmentvariable") =>
        {
            let mut words = Vec::new();
            flatten(std::slice::from_ref(sub), &mut words);
            in_variable(&words.first()?.text, &words.get(1)?.raw)
        }
        _ => None,
    })
}

/// Whether a part of the word at `at` comes from a command in brackets.
fn is_filled(command: &Command, at: usize) -> bool {
    let has_sub = matches!(&command.items[at], Item::Word(word) if !word.subs.is_empty());
    has_sub
        || matches!(command.items.get(at + 1), Some(Item::Group(sub))
            if sub.glued && matches!(sub.open, Open::Dollar | Open::Tick))
}

impl Study {
    /// Reads the texts that the command's program runs by itself as the commands they are.
    pub(super) fn texts_run(
        &mut self,
        command: &Command,
        given: &Flow,
        stdin: &Flow,
        depth: usize,
    ) {
        let mut names = command.names.iter();
        let database = names.find(|(_, name)| DATABASES.contains(name));
        let database = database.filter(|_| !command.speaks()).copied();
        let is_editor = EDITORS.contains(&command.name);
        let plain = command
            .after(command.first)
            .filter(|word| !word.text.starts_with('-'));
        let verbs: Vec<&str> = plain.take(4).map(|word| word.text.as_str()).collect();
        let rest = (command.name == "git")
            .then(|| in_rest(command, &verbs))
            .flatten();
        let mut codes: Vec<String> = in_method(command).into_iter().chain(rest).collect();
        for (at, word) in command.words.iter().enumerate() {
            let Some(word) = word else { continue };
            let before = text_at(&command.words, at.wrapping_sub(1));
            let code = if at > command.first {
                in_word(command.name, &verbs, before, word)
            } else {
                let is_seen =
                    |name: &str| at < command.first || is_for_all(&word.raw[..name.len()]);
                let set = assigned(word).filter(|(name, _)| is_seen(name));
                set.and_then(|(name, value)| in_variable(name, value))
            };
            if let Some(code) = code {
                if given.fetched && is_filled(command, at) {
                    self.run_flow(given);
                }
                codes.push(code);
            }
            if let Some((from, name)) = database
                && at > from
            {
                codes.extend(in_database(name, &word.raw));
            }
            let is_told = word.text.starts_with('+')
                || matches!(
                    before,
                    "-c" | "--cmd" | "-s" | "--eval" | "-eval" | "-e" | "--execute"
                );
            if is_editor && at > command.first && (is_told || word.text.starts_with("--eval=")) {
                codes.extend(in_editor(&word.raw));
            }
        }
        if database.is_some() || is_editor {
            let bodies = command.items.iter().filter_map(|item| match item {
                Item::Body(body) => Some(body),
                _ => None,
            });
            let said = stdin.said.as_ref().filter(|_| command.piped);
            for Body { text, .. } in bodies.chain(said) {
                codes.extend(match database {
                    Some((_, name)) => in_database(name, text),
                    None => in_editor(text),
                });
            }
        }
        for code in codes {
            self.nested(&code, &Flow::default(), depth, true);
        }
    }

    /// Notes what a variable would have another program run.
    pub(super) fn variable_run(&mut self, name: &str, value: &str, flow: &Flow, depth: usize) {
        if let Some(code) = in_variable(name, value) {
            if VARIABLES.contains(&name) {
                self.run_flow(flow);
            }
            self.nested(&code, &Flow::default(), depth, true);
        }
    }
}

#[cfg(test)]
mod tests;
