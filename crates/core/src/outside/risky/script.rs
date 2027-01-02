//! Studies a script for an interpreter by the rules of its own language, so that its quotes, `|` and
//! names are not taken for a shell's.

use std::collections::HashSet;

use super::{
    Body, Command, Flow, Found, INTERPRETERS, Item, MAX_QUOTED, Open, RUN_TEXT, SHELLS, Segment,
    Study, Sub, TEXT_STARTERS, Value, Word, file_of, flatten, is_address, is_glued, name_of,
    text_at,
};

mod lexer;

use lexer::{filling, lex};

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Language {
    #[default]
    Python,
    Js,
    Ruby,
    Perl,
    Php,
    Other,
}

impl Language {
    fn of(interpreter: &str) -> Self {
        match interpreter {
            "python" | "py" => Self::Python,
            "node" | "bun" | "deno" | "tsx" => Self::Js,
            "ruby" => Self::Ruby,
            "perl" => Self::Perl,
            "php" => Self::Php,
            _ => Self::Other,
        }
    }
}

/// What the function that is called does with a text.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Starts {
    #[default]
    Nothing,
    Program,
    Shell,
}

/// What a function looks for, so that what it gives back does not hold it.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Asks {
    Nothing,
    /// It gives back parts of the other text, as `re.search(pattern, text)` does.
    ForFirst,
    /// It gives back a number, or yes or no.
    Whether,
}

/// Programs that hand what they are given on to a program in their arguments.
const PASSERS: [&str; 24] = [
    "uv",
    "poetry",
    "pipenv",
    "pdm",
    "hatch",
    "conda",
    "mamba",
    "micromamba",
    "pixi",
    "docker",
    "podman",
    "kubectl",
    "ssh",
    "wsl",
    "timeout",
    "nice",
    "ionice",
    "stdbuf",
    "setsid",
    "chroot",
    "su",
    "runuser",
    "winpty",
    "flatpak",
];
/// Options of `ssh` that have a value of their own.
const SSH_VALUES: &str = "BbcDEeFIiJLlmOopQRSWw";

/// The name for what a script turns into Base64 itself from a text that stands there.
pub(super) const ENCODED: &str = "encoded_by_script";

/// Things with a `get` that goes online.
const CLIENTS: [&str; 24] = [
    "requests",
    "httpx",
    "session",
    "sess",
    "client",
    "http",
    "https",
    "node:http",
    "node:https",
    "axios",
    "superagent",
    "needle",
    "got",
    "ky",
    "urllib3",
    "poolmanager",
    "cloudscraper",
    "aiohttp",
    "asyncclient",
    "clientsession",
    "uri",
    "httparty",
    "faraday",
    "restclient",
];
const METHODS: [&str; 7] = ["get", "post", "put", "request", "stream", "send", "open"];

/// Where the shell or interpreter stands that reads what `command` is given.
pub(super) fn reader<'a>(command: &Command<'a>) -> Option<(usize, &'a str)> {
    let text = |at: usize| text_at(&command.words, at);
    let is_code = |name: &str| SHELLS.contains(&name) || INTERPRETERS.contains(&name);
    let is_user = command.first > 0 && matches!(text(command.first - 1), "-u" | "--user");
    if is_code(command.name) {
        return (!is_user).then_some((command.first, command.name));
    }
    if !PASSERS.contains(&command.name) {
        return None;
    }
    let mut from = command.first + 1;
    if command.name == "ssh" {
        while let Some(flag) = text(from).strip_prefix('-') {
            let raw = command.words[from].map_or("", |word| word.raw.as_str());
            let has_value = flag.len() == 1 && raw.ends_with(|c| SSH_VALUES.contains(c));
            from += if has_value { 2 } else { 1 };
        }
        from += 1;
        if opens_shell(command, from) {
            return Some((command.words.len() - 1, "sh"));
        }
    }
    let last = command.words.iter().rposition(Option::is_some)?;
    if command.name == "uv" && text(from) == "run" && text(last) == "-" && last == from + 1 {
        return Some((last, "python"));
    }
    let has_image = matches!(command.name, "docker" | "podman") && text(from) == "run";
    (from..=last).find_map(|at| {
        let name = name_of(text(at));
        let image = name.split(':').next().unwrap_or(name);
        let is_image = has_image && at == last && is_code(image);
        let before = text(at - 1);
        let is_value = (before.starts_with("--") && !before.contains('='))
            && !matches!(before, "--" | "--rm" | "--init" | "--tty" | "--interactive")
            || matches!(before, "-u" | "-n" | "-w" | "-h" | "-v");
        let after = &command.words[at + 1..];
        let reads = is_code(name) && super::takes_code(name, after);
        (!is_value && (is_image || reads)).then_some((at, if is_image { image } else { name }))
    })
}

/// Whether `ssh` starts the other computer's own shell, as no command for it stands at `from`.
fn opens_shell(command: &Command, from: usize) -> bool {
    let is_end = command.words.len() <= from;
    let is_sent = matches!(text_at(&command.words, from), ">" | "2>" | "<");
    // `-N` and the like run nothing there.
    let mut options = command
        .after(command.first)
        .take_while(|word| word.raw.starts_with('-'));
    let only_connects = options.any(|word| {
        let is_plain = word.raw[1..]
            .chars()
            .all(|c| !SSH_VALUES.contains(c) || c == 'W');
        is_plain && word.raw.contains(['N', 'W', 'V', 'G'])
    });
    (is_end || is_sent) && command.words.len() > command.first + 1 && !only_connects
}

/// The interpreter that reads what `command` is given, unless a shell reads it.
pub(super) fn interpreter<'a>(command: &Command<'a>) -> Option<&'a str> {
    let text = |at: usize| text_at(&command.words, at);
    let is_user = |at: usize| at > 0 && matches!(text(at - 1), "-u" | "--user");
    if INTERPRETERS.contains(&command.name) && !is_user(command.first) {
        return Some(command.name);
    }
    if let Some((_, name)) = reader(command) {
        return INTERPRETERS.contains(&name).then_some(name);
    }
    if command.has(&SHELLS) || command.has(&["iex", "invoke-expression", "eval"]) {
        return None;
    }
    // Further on, `node` may as well be a user, a computer or a file.
    let mut names = command.names.iter();
    let found = names.find(|(at, name)| {
        let is_started = text(at + 1) == "-"
            || super::is_code_flag(name, text(at + 1))
            || (*at > 0 && text(at - 1) == "run");
        INTERPRETERS.contains(name) && !is_user(*at) && is_started
    });
    found.map(|(_, name)| *name)
}

/// The last part of a name with dots in it, and what stands before it.
fn method_of(text: &str) -> (&str, &str) {
    text.rsplit_once('.').unwrap_or(("", text))
}

fn is_name(word: &Word) -> bool {
    let is_part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '@' | '.');
    !word.quoted && !word.text.is_empty() && word.text.chars().all(is_part)
}

/// Whether a word is `.name` after a text or a bracket, and not a text such as `.sh`.
fn is_method(items: &[Item], at: usize) -> bool {
    let (Some(Item::Word(word)), Some(Item::Group(_))) = (items.get(at), items.get(at + 1)) else {
        return false;
    };
    let rest = word.text.strip_prefix('.').unwrap_or("");
    !rest.is_empty()
        && rest
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'))
}

/// The files that a script names or is given, any of which it can write.
fn files_of(command: &Command, statements: &[Segment]) -> HashSet<String> {
    let mut words: Vec<&Word> = command.after(command.first).collect();
    for statement in statements {
        flatten(&statement.items, &mut words);
    }
    let is_name = |word: &&&Word| !word.text.contains(char::is_whitespace);
    let files = words.iter().filter(is_name);
    let files = files.map(|word| file_of(&word.text).to_string());
    files.filter(|file| !file.is_empty()).collect()
}

impl Study {
    /// Reads a script for the interpreter `name`. Says what the texts that it does not run itself
    /// could do, as it can print or write them.
    pub(super) fn script(
        &mut self,
        command: &Command,
        name: &str,
        body: &Body,
        depth: usize,
    ) -> Found {
        let code = body.text.as_str();
        if body.expands {
            for command in filling(code) {
                self.nested(&command, &Flow::default(), depth, true);
            }
        }
        if depth >= MAX_QUOTED || self.is_endless(code) {
            return Found::default();
        }
        let language = Language::of(name);
        let statements = lex(code, language);
        let outer = (self.in_script, self.language, self.starting);
        let outer_holds = std::mem::take(&mut self.script_holds);
        let outer_given = std::mem::take(&mut self.starts_given);
        (self.in_script, self.language) = (true, language);
        self.starting = Starts::Nothing;
        self.run(&statements, &Flow::default(), depth + 1, false);
        (self.in_script, self.language, self.starting) = outer;
        let holds = std::mem::replace(&mut self.script_holds, outer_holds);
        if std::mem::replace(&mut self.starts_given, outer_given) {
            self.found.add(holds);
        }
        if holds.is_risky() {
            self.hold_any(files_of(command, &statements), holds);
        }
        holds
    }

    /// The value of a name such as `r` in `r.text`, or of `self.code` in `self.code.strip`.
    pub(super) fn value_of(&self, text: &str) -> Option<&Value> {
        let text = text.trim_start_matches(['$', '@']);
        let ends = text.match_indices('.').map(|(at, _)| at).take(3);
        ends.chain([text.len()])
            .find_map(|end| self.values.get(&text[..end]))
    }

    fn is_shell_exec(&self) -> bool {
        self.language != Language::Python
    }

    /// The function's name with what an import or a variable calls differently.
    fn function(&self, text: &str) -> String {
        let root = text.split('.').next().unwrap_or(text);
        let names = self.values.get(root).map(|value| value.names.as_str());
        match names.filter(|names| !names.is_empty()) {
            Some(names) => format!("{names}{}", &text[root.len()..]),
            None => text.to_string(),
        }
    }

    /// The function that the word at `at` calls, after what makes its object, as in
    /// `require('https').get`.
    fn function_at(&self, command: &Command, at: usize) -> Option<String> {
        let Some(Item::Word(word)) = command.items.get(at) else {
            return None;
        };
        if word.quoted {
            return None;
        }
        let made_by = at.checked_sub(2).map(|at| &command.items[at..=at + 1]);
        let object = match made_by {
            Some([Item::Word(maker), made @ Item::Group(_)])
                if word.text.starts_with('.') && !maker.quoted =>
            {
                if maker.text == "require" {
                    self.file_in(std::slice::from_ref(made))
                } else {
                    self.function(&maker.text)
                }
            }
            _ => String::new(),
        };
        Some(self.function(&(object + &word.text)))
    }

    /// What the function looks for that the bracket at `at` belongs to.
    pub(super) fn asks(&self, command: &Command, at: usize) -> Asks {
        let function = match at.checked_sub(1) {
            Some(before) if self.in_script => self.function_at(command, before),
            _ => None,
        };
        let Some((object, method)) = function.as_deref().and_then(|it| it.rsplit_once('.')) else {
            return Asks::Nothing;
        };
        match method {
            "startswith" | "endswith" | "find" | "rfind" | "index" | "rindex" | "indexof"
            | "lastindexof" | "includes" | "count" | "equals" | "compare" => Asks::Whether,
            "search" | "match" | "fullmatch" | "finditer" | "findall" if object == "re" => {
                Asks::ForFirst
            }
            // These split their first text itself.
            "split" | "rsplit" | "partition" | "rpartition"
                if !matches!(object, "shlex" | "str" | "bytes") =>
            {
                Asks::ForFirst
            }
            _ => Asks::Nothing,
        }
    }

    /// Whether a script compares the word at `at` or looks for it, and hands it on to nothing.
    pub(super) fn only_asks(&self, command: &Command, at: usize, word: &Word) -> bool {
        let is_sought = || {
            let mut joined = command.items.iter().take(at + 1).skip(1);
            self.looks_for && joined.all(is_glued)
        };
        let next = text_at(&command.words, at + 1);
        let is_in = || next == "in" || (next == "not" && text_at(&command.words, at + 2) == "in");
        self.in_script && (word.compared || is_sought() || (word.quoted && is_in()))
    }

    /// Whether the word at `at` calls, with `sub`, a function that fetches.
    pub(super) fn goes_online(&self, command: &Command, at: usize, sub: Option<&Sub>) -> bool {
        let Some(function) = self.function_at(command, at) else {
            return false;
        };
        let (object, method) = method_of(&function);
        let mut words = Vec::new();
        match sub {
            Some(sub) => sub
                .inside
                .iter()
                .for_each(|segment| flatten(&segment.items, &mut words)),
            None => flatten(&command.items[at + 1..], &mut words),
        }
        let is_client = CLIENTS.contains(&method_of(object).1);
        let is_online = if object.is_empty() && !is_client {
            matches!(
                method,
                "urlopen" | "urlretrieve" | "fetch" | "axios" | "got" | "curl_exec"
            ) || (self.language == Language::Perl && matches!(method, "get" | "getstore"))
                || (method == "open" && words.first().is_some_and(|it| it.text.contains("://")))
        } else {
            (METHODS.contains(&method) && is_client) || matches!(method, "urlopen" | "urlretrieve")
        };
        // `session.get('user')` looks into a table.
        let is_key = method == "get"
            && words.first().is_some_and(|word| {
                word.quoted
                    && !is_address(&word.text)
                    && !word.text.starts_with(['/', '$', '{'])
                    && !words.get(1).is_some_and(|next| next.glued)
            });
        is_online && !is_key && !self.is_from_here(&words)
    }

    /// Gives the parameters of the functions in `sub` what the function they are given to hands on.
    pub(super) fn take(&mut self, sub: &Sub, flow: &Flow) {
        for segment in &sub.inside {
            let mut names: Vec<&str> = segment.takes.iter().map(String::as_str).collect();
            for (at, item) in segment.items.iter().enumerate() {
                let is_function = matches!(item, Item::Word(word) if word.text == "function");
                let rest = segment.items.get(at + 1..at + 3).unwrap_or(&[]);
                let given = rest.iter().find_map(|item| match item {
                    Item::Group(sub) if sub.open == Open::Round => Some(sub),
                    _ => None,
                });
                if let Some(given) = given.filter(|_| is_function) {
                    let words = given.words();
                    names.extend(words.iter().map(|word| word.text.as_str()));
                }
            }
            for name in names {
                self.name(name, flow);
            }
        }
    }

    fn name(&mut self, name: &str, flow: &Flow) {
        let name = name.trim_start_matches(['$', '@']);
        let value = Value {
            flow: flow.quiet(),
            by_shell: true,
            ..Value::default()
        };
        self.values.insert(name.into(), value);
    }

    /// What the function at `at` does with its arguments, or else the one around it.
    fn starts(&self, command: &Command, at: usize, words: &[&Word]) -> Starts {
        self.starts_itself(command, at, words)
            .unwrap_or(self.starting)
    }

    fn starts_itself(&self, command: &Command, at: usize, words: &[&Word]) -> Option<Starts> {
        let function = self.function_at(command, at)?;
        let is_code = || {
            // A program that is no text, such as `sys.executable`, runs code too.
            let reader = words.iter().enumerate().find_map(|(at, word)| {
                let name = if word.quoted {
                    first_name(word)
                } else {
                    "python"
                };
                (SHELLS.contains(&name) || INTERPRETERS.contains(&name)).then_some((at, name))
            });
            let is_flagged = reader.is_some_and(|(at, name)| {
                let mut after = words[at + 1..].iter();
                after.any(|word| super::is_code_flag(name, &word.text))
            });
            is_flagged || words.iter().any(|word| word.text == "shell")
        };
        let before = at.checked_sub(1).map(|at| text_at(&command.words, at));
        match method_of(&function).1 {
            "system"
            | "popen"
            | "execsync"
            | "getoutput"
            | "getstatusoutput"
            | "passthru"
            | "shell_exec"
            | "popen3"
            | "capture2"
            | "capture3"
            | "exec_command"
            | "create_subprocess_shell" => Some(Starts::Shell),
            // AppleScript's `do shell script "…"`, and Terminal's `do script "…"`.
            "script" if matches!(before, Some("shell" | "do")) => Some(Starts::Shell),
            "exec" if self.is_shell_exec() && (function == "exec" || is_node_exec(&function)) => {
                Some(Starts::Shell)
            }
            "execute" if function == "os.execute" => Some(Starts::Shell),
            "spawn" if self.language == Language::Ruby => Some(Starts::Shell),
            "run"
            | "call"
            | "check_call"
            | "check_output"
            | "spawn"
            | "spawnsync"
            | "execa"
            | "execvp"
            | "execfile"
            | "execfilesync"
            | "startfile"
            | "create_subprocess_exec" => Some(match is_code() {
                true => Starts::Shell,
                false => Starts::Program,
            }),
            _ => None,
        }
    }

    /// Whether a call that starts programs is given one by a name that the script gives no value, as
    /// a function's own argument has none.
    fn starts_unknown(&self, starts: Starts, words: &[&Word]) -> bool {
        let is_unknown = |word: &&Word| {
            is_name(word) && !word.text.contains('.') && self.value_of(&word.text).is_none()
        };
        let Some(first) = words.first().filter(|_| starts != Starts::Nothing) else {
            return false;
        };
        let after_flag = words.windows(2).any(|pair| {
            super::is_code_flag(first_name(first), &pair[0].text) && is_unknown(&pair[1])
        });
        let is_filled = starts == Starts::Shell
            && first.filled
            && super::variables(&first.text).any(|name| !self.values.contains_key(name));
        let over_ssh = first_name(first) == "ssh" && words.get(2).is_some_and(is_unknown);
        is_unknown(first) || (after_flag && starts_text(first)) || is_filled || over_ssh
    }

    /// What the function at `at` does with the texts among its arguments: `git` and the like take
    /// them for data.
    pub(super) fn starts_texts(&self, command: &Command, at: usize, words: &[&Word]) -> Starts {
        let starts = self.starts(command, at, words);
        match words.first() {
            Some(word) if starts == Starts::Program && !starts_text(word) => Starts::Nothing,
            _ => starts,
        }
    }

    /// A call of the function at `at`, given `sub`, in which `flow` says what is not the script's own.
    /// Says whether what it gives back was downloaded.
    pub(super) fn call(
        &mut self,
        command: &Command,
        at: usize,
        sub: &Sub,
        flow: &Flow,
        given: &Flow,
    ) -> bool {
        let Some(function) = self.function_at(command, at) else {
            return false;
        };
        let (_, name) = method_of(&function);
        let words = sub.words();
        if let [only] = words.as_slice()
            && matches!(only.text.as_str(), "eval" | "exec" | "execsync")
            && !only.quoted
        {
            self.run_flow(given);
        }
        let first = words.first().copied();
        if name == "urlretrieve" && self.goes_online(command, at, Some(sub)) {
            let file = self.file_in(std::slice::from_ref(&command.items[at + 1]));
            self.saved(&file, "");
        }
        let is_saved = |word: &&Word| self.is_saved_word(word);
        let starts_file = matches!(
            name,
            "startfile" | "run_path" | "require" | "import" | "execfile"
        ) || function == "load";
        let starts = self.starts(command, at, &words);
        let is_program = first.is_some_and(|word| self.is_saved_program(word));
        let by_itself = first.is_some_and(|word| {
            matches!(word.text.as_str(), "sys.executable" | "process.execpath")
        });
        let is_run = (starts_file && words.iter().any(|word| self.is_saved_program(word)))
            || (starts != Starts::Nothing && is_program)
            || (by_itself && words.get(1).is_some_and(is_saved));
        self.found.runs |= is_run;

        let reads = matches!(
            name,
            "open" | "read_text" | "read_bytes" | "readfile" | "readfilesync" | "file_get_contents"
        );
        let read = reads && {
            let file = self.file_of_call(command, at, &words);
            !file.is_empty() && self.is_saved(&file)
        };
        if starts != Starts::Nothing || starts_file {
            for word in words.iter().filter(|word| word.quoted) {
                word.text
                    .split_whitespace()
                    .for_each(|part| self.held_run(file_of(part)));
            }
        }
        self.starts_given |= self.starts_unknown(starts, &words);
        self.keeps(command, at, &words, flow);
        if !flow.is_open() {
            return read;
        }
        if starts != Starts::Nothing && first.is_some_and(starts_text) {
            self.found.add(flow.holds);
        }

        let starts_itself = self.starts_itself(command, at, &words);
        let evaluates = matches!(
            name,
            "runinthiscontext" | "runinnewcontext" | "runincontext"
        ) || (matches!(name, "function" | "script")
            && at > 0
            && text_at(&command.words, at - 1) == "new");
        let runs = starts_itself == Some(Starts::Shell) || evaluates;
        // Nobody needs escapes to write how a command or a script starts.
        let is_spelled = |word: &&Word| {
            let start = word.text.split_whitespace().next().unwrap_or("");
            word.quoted && super::has_escapes(start)
        };
        self.found.hides |= (starts_itself.is_some() && first.as_ref().is_some_and(is_spelled))
            || (evaluates && words.iter().any(is_spelled));
        // In `'git tag ' + text` and `['curl', address]` the script itself says what runs.
        let runs_code = |word: &Word| {
            let program = first_name(word);
            word.quoted && (SHELLS.contains(&program) || INTERPRETERS.contains(&program))
        };
        let names_program = first.is_some_and(|word| word.quoted && !runs_code(word));
        let feeds = match name {
            "run" | "check_output" | "check_call" | "execfilesync" | "spawnsync" => {
                first.is_some_and(runs_code)
                    && words.iter().any(|word| word.text == "input")
                    && !gets_data(&words)
            }
            "communicate" => {
                let mut before = Vec::new();
                flatten(&command.items[..at], &mut before);
                let started = before.iter().position(|word| runs_code(word));
                started.is_some_and(|at| !gets_data(&before[at..]))
            }
            _ => false,
        };
        if (runs && !names_program) || feeds {
            self.run_flow(flow);
        }
        read
    }

    /// Where a call puts what it is given: a file, or a list of its object.
    fn keeps(&mut self, command: &Command, at: usize, words: &[&Word], flow: &Flow) {
        let function = text_at(&command.words, at);
        let (object, name) = method_of(function);
        if flow.is_open() && matches!(name, "push" | "append" | "extend") && !object.is_empty() {
            let mut all = flow.quiet();
            if let Some(value) = self.value_of(object) {
                all.add(&value.flow);
            }
            self.name(object, &all);
            return;
        }
        let writes = matches!(
            name,
            "write"
                | "write_text"
                | "write_bytes"
                | "writelines"
                | "writefile"
                | "writefilesync"
                | "writetextfile"
                | "writetextfilesync"
                | "appendfile"
                | "appendfilesync"
                | "file_put_contents"
                | "copyfileobj"
                | "binwrite"
                | "getstore"
        );
        let pipes = name == "pipe" && self.value_of(object).is_some_and(|it| it.flow.fetched);
        if (flow.fetched && writes) || pipes {
            let file = self.file_of_call(command, at, words);
            if !file.is_empty() {
                self.saved(&file, "");
            }
        }
        if writes && flow.holds.is_risky() {
            let file = self.file_of_call(command, at, words);
            if !file.is_empty() {
                self.hold(&file, flow.holds);
            }
        }
    }

    /// The file that a call such as `open('a', 'w').write(…)`, `f.write(…)` or `writeFile('a', …)` is
    /// about.
    fn file_of_call(&self, command: &Command, at: usize, words: &[&Word]) -> String {
        let (object, name) = method_of(text_at(&command.words, at));
        let is_of_object = matches!(
            name,
            "write" | "write_text" | "write_bytes" | "writelines" | "read_text" | "read_bytes"
        );
        if is_of_object && object.is_empty() {
            let before = at.checked_sub(1).and_then(|at| command.items.get(at..=at));
            return self.file_in(before.unwrap_or(&[]));
        }
        if is_of_object && let Some(value) = self.value_of(object) {
            return value.text.clone();
        }
        let file = self.file_among(words);
        if file.is_empty() && name == "open" {
            // A file may have no ending, as in `open('go', 'w')`.
            let first = words.first().filter(|word| word.quoted);
            return first.map_or(String::new(), |word| word.text.clone());
        }
        file
    }

    /// The first word that looks like a file, or the first text when it stands for one.
    pub(super) fn file_in(&self, items: &[Item]) -> String {
        let mut words = Vec::new();
        flatten(items, &mut words);
        let file = self.file_among(&words);
        let first = words.iter().find(|word| word.quoted);
        match first {
            Some(word) if file.is_empty() && !word.text.contains(char::is_whitespace) => {
                word.text.clone()
            }
            _ => file,
        }
    }

    fn file_among(&self, words: &[&Word]) -> String {
        let is_file = |text: &str| {
            !super::ending(text).is_empty()
                && !text.contains(char::is_whitespace)
                && !text.contains("://")
        };
        let found = words.iter().find_map(|word| {
            if word.quoted {
                return is_file(&word.text).then(|| word.text.clone());
            }
            let value = self.values.get(word.text.trim_start_matches('$'))?;
            (!value.text.is_empty()).then(|| value.text.clone())
        });
        found.unwrap_or_default()
    }

    /// What one statement does with a text that it got online or decoded.
    pub(super) fn statement(&mut self, command: &Command, flow: &Flow) {
        let text = |at: usize| text_at(&command.words, at);
        let is_import = matches!(text(0), "import" | "from");
        let mut from = 0;
        for at in 1..command.words.len().saturating_sub(1) {
            if text(at) != "as" {
                continue;
            }
            let name = text(at + 1).to_string();
            let mut value = Value {
                flow: flow.quiet(),
                by_shell: true,
                ..Value::default()
            };
            if is_import {
                value.names = text(at - 1).to_string();
            } else {
                value.text = self.file_in(command.items.get(from..at).unwrap_or(&[]));
            }
            self.values.insert(name, value);
            from = at + 2;
        }
        let is_loop = matches!(text(0), "for" | "const" | "let" | "var");
        let each = (1..command.words.len()).find(|&at| matches!(text(at), "in" | "of"));
        if let Some(each) = each.filter(|_| is_loop) {
            let names = command.words[1..each].iter().copied().flatten();
            for word in names.filter(|word| is_name(word)) {
                self.name(&word.text, flow);
            }
        }
    }

    /// The texts of a statement, each with what is added to it, and whether something was filled in.
    pub(super) fn texts(&self, items: &[Item]) -> Vec<(String, bool)> {
        const LONGEST_FILLED: usize = 2_000;
        let mut texts = Vec::new();
        let mut at = 0;
        while at < items.len() {
            let more = items[at + 1..].iter().take_while(|item| is_glued(item));
            let end = at + 1 + more.count();
            let is_text = |at: usize| {
                matches!(&items[at], Item::Word(word) if word.quoted) && !is_method(items, at)
            };
            if !(at..end).any(is_text) {
                at = end;
                continue;
            }
            let (mut all, mut is_filled) = (String::new(), false);
            for at in at..end {
                let Item::Word(word) = &items[at] else {
                    continue;
                };
                if is_method(items, at) {
                    continue;
                }
                is_filled |= word.filled || !word.quoted;
                if word.quoted {
                    all.push_str(&word.raw);
                    continue;
                }
                let name = word.text.trim_start_matches(['$', '@', '.']);
                let known = self.values.get(name).map(|value| value.raw.as_str());
                match known.filter(|raw| !raw.is_empty() && all.len() < LONGEST_FILLED) {
                    Some(raw) => all.push_str(raw),
                    None if self.encodes(items, at) => {
                        all.push('$');
                        all.push_str(ENCODED);
                    }
                    None if name.is_empty() || word.text.starts_with('.') => {}
                    None => {
                        all.push('$');
                        let is_part = |c: &char| c.is_alphanumeric() || *c == '_';
                        all.extend(name.chars().take_while(is_part));
                    }
                }
            }
            texts.push((all, is_filled));
            at = end;
        }
        texts
    }

    /// Whether the call at `at` turns into Base64 what can be read in the script.
    fn encodes(&self, items: &[Item], at: usize) -> bool {
        let (Some(Item::Word(word)), Some(sub @ Item::Group(_))) =
            (items.get(at), items.get(at + 1))
        else {
            return false;
        };
        let mut words = Vec::new();
        flatten(std::slice::from_ref(sub), &mut words);
        let is_plain = |word: &&Word| {
            let is_online = word.text.contains("urlopen")
                || matches!(method_of(&word.text).1, "get" | "post" | "request");
            let is_hidden = super::is_coded(&word.raw)
                || super::VEILS.iter().any(|veil| word.text.contains(veil));
            let value = self.value_of(&word.text).filter(|_| !word.quoted);
            let is_known =
                value.is_none_or(|it| !(it.flow.fetched || it.flow.veiled || it.flow.coded));
            !is_online && !is_hidden && is_known
        };
        word.text.contains("b64encode") && words.iter().all(is_plain)
    }

    /// What `segment` gives its name in a script.
    pub(super) fn made(&self, segment: &Segment, flow: Flow) -> Value {
        const LONGEST: usize = 300;
        let texts = self.texts(&segment.items);
        let starts_with_text =
            matches!(segment.items.first(), Some(Item::Word(word)) if word.quoted);
        let raw = match texts.into_iter().next() {
            Some((text, _)) if starts_with_text => text.chars().take(LONGEST).collect(),
            _ => String::new(),
        };
        let mut words = segment.items.iter().enumerate();
        let names = words.find_map(|(at, item)| match item {
            Item::Word(word) if matches!(word.text.as_str(), "new" | "await" | "async") => None,
            Item::Word(word) if word.text == "require" => {
                Some(self.file_in(&segment.items[at + 1..]))
            }
            Item::Word(word) if word.text.ends_with("promisify") => {
                let mut given = Vec::new();
                flatten(&segment.items[at + 1..], &mut given);
                given.first().map(|word| self.function(&word.text))
            }
            Item::Word(word) if !word.quoted => Some(self.function(&word.text)),
            _ => Some(String::new()),
        });
        let text = if raw.is_empty() {
            self.file_in(&segment.items)
        } else {
            raw.to_lowercase()
        };
        Value {
            flow,
            text: text.chars().take(LONGEST).collect(),
            raw,
            names: names.unwrap_or_default(),
            by_shell: true,
        }
    }

    /// Whether a command of a script runs a text as code of its own language.
    pub(super) fn is_eval(&self, command: &Command) -> bool {
        command.items.iter().enumerate().any(|(at, item)| {
            let Item::Word(word) = item else { return false };
            let is_block = matches!(command.items.get(at + 1),
                Some(Item::Group(sub)) if sub.open == Open::Brace);
            let is_exec = word.text == "exec" && !self.is_shell_exec();
            !word.quoted
                && !is_block
                && (is_exec || (word.text != "exec" && RUN_TEXT.contains(&name_of(&word.text))))
        })
    }
}

/// The interpreter that a file is for, as its name or its first line says.
pub(super) fn reader_of_file(file: &str, text: &str) -> Option<&'static str> {
    match super::ending(file) {
        "py" => Some("python"),
        "js" | "mjs" | "cjs" | "ts" => Some("node"),
        "rb" => Some("ruby"),
        "pl" => Some("perl"),
        "php" => Some("php"),
        _ => {
            let first = text.lines().next().filter(|line| line.starts_with("#!"))?;
            let mut names = INTERPRETERS.iter().copied();
            names.find(|name| first.contains(name))
        }
    }
}

/// Whether the shell or interpreter that `words` start surely takes its input for data, as
/// `['python', 'a.py']` does. Any option that is not known here may have a value that only looks
/// like a script, or make it read code after the script.
fn gets_data(words: &[&Word]) -> bool {
    let Some((program, given)) = words.split_first() else {
        return false;
    };
    if program.text.contains(char::is_whitespace) {
        return false;
    }
    let name = first_name(program);
    let length = given.iter().take_while(|word| word.quoted).count();
    let given = &given[..length];
    let mut at = 0;
    while let Some(word) = given.get(at) {
        let rest = &given[at + 1..];
        match option_of(name, &word.raw) {
            Passed::Alone => at += 1,
            Passed::WithValue => at += 2,
            Passed::Module => {
                // These run what they read.
                let runs_input = ["-", "code", "asyncio", "ipython", "pdb"];
                return rest.first().is_some_and(|module| {
                    !module.filled && !runs_input.contains(&module.text.as_str())
                }) && !rest.iter().any(|word| {
                    let name = first_name(word);
                    is_input(&word.text) || SHELLS.contains(&name) || INTERPRETERS.contains(&name)
                });
            }
            // Each further word is an argument of the code for these, which it may run.
            Passed::Code if name != "cmd" && rest.len() != 1 => return false,
            Passed::Code => return only_reads(rest),
            Passed::Other => return name != "cmd" && is_script_file(&word.text),
        }
    }
    false
}

/// Whether the command in `words` is made only of programs that do nothing but read their input and
/// show some of it.
fn only_reads(words: &[&Word]) -> bool {
    const READERS: [&str; 10] = [
        "cat",
        "cut",
        "findstr",
        "grep",
        "head",
        "jq",
        "sha256sum",
        "tail",
        "uniq",
        "wc",
    ];
    let code: Vec<&str> = words.iter().map(|word| word.text.as_str()).collect();
    let code = code.join(" ");
    !words.iter().any(|word| word.filled)
        && !code.contains(['$', '`', '%', '<', '>', '(', '{', '\n'])
        && code.split(['|', ';', '&']).all(|command| {
            let program = command.split_whitespace().next();
            program.is_none_or(|program| READERS.contains(&program))
        })
        && !code.trim().is_empty()
}

/// What a word before the script tells a shell or an interpreter.
enum Passed {
    Alone,
    WithValue,
    Module,
    Code,
    /// The script itself, or what nothing is known about.
    Other,
}

fn option_of(program: &str, option: &str) -> Passed {
    let lower = option.to_lowercase();
    let is_python = matches!(program, "python" | "py");
    let is_shell = SHELLS.contains(&program);
    let letters = option.strip_prefix('-').unwrap_or("");
    let has_only =
        |wanted: &str| !letters.is_empty() && letters.chars().all(|c| wanted.contains(c));
    match program {
        "cmd" if lower == "/c" => Passed::Code,
        "cmd" if matches!(lower.as_str(), "/q" | "/d" | "/s") => Passed::Alone,
        "powershell" | "pwsh" => match lower.as_str() {
            "-noprofile" | "-nop" | "-nologo" | "-noninteractive" | "-file" => Passed::Alone,
            "-executionpolicy" | "-ep" | "-ex" | "-windowstyle" | "-w" => Passed::WithValue,
            "-command" | "-c" => Passed::Code,
            _ => Passed::Other,
        },
        _ if is_python && option == "-m" => Passed::Module,
        _ if is_python && matches!(option, "-X" | "-W") => Passed::WithValue,
        _ if is_python && has_only("uBEIsSOqb") => Passed::Alone,
        "node" if matches!(option, "--no-warnings" | "--enable-source-maps") => Passed::Alone,
        "bun" | "deno" if option == "run" || option == "-A" => Passed::Alone,
        "deno" if option.starts_with("--allow-") => Passed::Alone,
        _ if is_shell && has_only("euxl") => Passed::Alone,
        _ if is_shell && letters.ends_with('o') && has_only("euxlo") => Passed::WithValue,
        _ if is_shell && letters.ends_with('c') && has_only("euxlc") => Passed::Code,
        _ => Passed::Other,
    }
}

/// Whether a word stands for what a program is given as its input.
fn is_input(text: &str) -> bool {
    text == "-" || text.starts_with("/dev/") || text.starts_with("/proc/")
}

/// Whether a word is a script's file for certain, by its ending or as a path.
fn is_script_file(text: &str) -> bool {
    let has_ending = super::is_program(text)
        || super::SCRIPT_FILES.contains(&super::ending(text))
        || matches!(super::ending(text), "ts" | "cjs" | "php" | "lua");
    !text.starts_with('-')
        && !text.contains(char::is_whitespace)
        && !text.contains("://")
        && !is_input(text)
        && (has_ending || text.contains(['/', '\\']))
}

/// The program that a text names first.
fn first_name(word: &Word) -> &str {
    name_of(word.text.split_whitespace().next().unwrap_or(""))
}

/// Whether a program that a script starts so can run the texts it is given.
fn starts_text(word: &Word) -> bool {
    let name = first_name(word);
    !word.quoted
        || [&SHELLS[..], &INTERPRETERS, &PASSERS, &TEXT_STARTERS]
            .iter()
            .any(|programs| programs.contains(&name))
}

fn is_node_exec(function: &str) -> bool {
    function.contains("child_process") || function.contains("shelljs")
}

#[cfg(test)]
mod tests;
