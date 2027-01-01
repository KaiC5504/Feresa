//! Reads the text of a shell command far enough to tell which programs it runs on what.

use std::iter::Peekable;
use std::str::Chars;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    Bash,
    PowerShell,
}

impl Shell {
    /// The one Claude Code's tool of this name runs.
    pub fn of(tool: &str) -> Shell {
        if tool == "PowerShell" {
            Shell::PowerShell
        } else {
            Shell::Bash
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Word {
    pub text: String,
    /// Holds a variable or a command's output, so the text is not what the program gets.
    pub open: bool,
    /// Starts with a quote, which makes it a text and no command to PowerShell.
    pub quoted: bool,
    /// Has PowerShell's `&` before it, which runs it all the same.
    pub called: bool,
}

/// Where a command's output goes, or its input comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// `>`, which leaves nothing of what the file had.
    Into,
    /// `>>`
    After,
    /// `<`
    From,
}

/// One program and its arguments, without quotes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Command {
    pub words: Vec<Word>,
    /// What a heredoc or a `<<<` gives it to read.
    pub input: String,
    /// The same for the commands of one pipeline.
    pub pipeline: usize,
    /// The subshells it is in, the innermost last.
    pub within: Vec<usize>,
    /// The PowerShell script blocks it is in, the innermost last.
    pub blocks: Vec<usize>,
    /// The same for the commands before one `&` of Bash, which the shell does not wait for.
    pub apart: Option<usize>,
    /// The `((…))` of Bash in it or right before it, which run nothing, each with how many words
    /// stand in front of it.
    pub sums: Vec<(usize, String)>,
    /// The files it is redirected to and from, but for where its errors go.
    pub files: Vec<(Way, Word)>,
}

/// The simple commands of a line, the ones in a `$(…)` before the one that takes their output.
pub fn split(line: &str, shell: Shell) -> Vec<Command> {
    let mut splitter = Splitter::new(line, shell);
    splitter.run();
    splitter.commands
}

struct Splitter<'a> {
    chars: Peekable<Chars<'a>>,
    shell: Shell,
    commands: Vec<Command>,
    words: Vec<Word>,
    word: Option<Word>,
    /// The next command has a `&` before it.
    called: bool,
    /// The next word is where output goes or input comes from.
    redirected: bool,
    way: Option<Way>,
    files: Vec<(Way, Word)>,
    /// That word is itself what the command reads.
    here_word: bool,
    input: String,
    pipeline: usize,
    within: Vec<usize>,
    subshells: usize,
    /// Open PowerShell script blocks, which belong to the pipeline they are in.
    blocks: Vec<usize>,
    opened: usize,
    /// Where the commands start that a `&` would send off, here and outside each open subshell.
    list_start: usize,
    outer_starts: Vec<usize>,
    apart: usize,
    sums: Vec<(usize, String)>,
    /// What ends each heredoc whose text starts at the next line, and the command it is for once
    /// that has ended.
    heredocs: Vec<(String, Option<usize>)>,
}

/// What PowerShell has brackets after that are not an argument.
const KEYWORDS: [&str; 10] = [
    "if", "elseif", "while", "until", "foreach", "for", "switch", "param", "catch", "return",
];
const SHELLS: [&str; 7] = ["bash", "sh", "zsh", "dash", "pwsh", "powershell", "cmd"];

/// The name of the program a word starts, without its folder and `.exe`.
pub fn program(word: &Word) -> String {
    let name = word.text.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = name.to_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).to_owned()
}

pub fn is_shell(program: &str) -> bool {
    SHELLS.contains(&program)
}

/// The line a shell is given to run, as in `bash -c '…'`.
pub fn given_to_shell(words: &[Word]) -> Option<(String, Shell)> {
    let name = program(words.first()?);
    if !is_shell(&name) {
        return None;
    }
    let powershell = matches!(name.as_str(), "pwsh" | "powershell");
    let gives = |word: &Word| {
        let option = word.text.to_lowercase();
        matches!(
            option.as_str(),
            "-c" | "-lc" | "/c" | "//c" | "-command" | "/d/c"
        )
    };
    let at = words.iter().position(gives)?;
    let rest: Vec<&str> = words[at + 1..].iter().map(|it| it.text.as_str()).collect();
    let shell = if powershell {
        Shell::PowerShell
    } else {
        Shell::Bash
    };
    Some((rest.join(" "), shell))
}

fn closed(chars: &mut Peekable<Chars>, open: char, close: char) -> String {
    let mut inner = String::new();
    let mut depth = 1;
    for c in chars.by_ref() {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
        }
        if depth == 0 {
            break;
        }
        inner.push(c);
    }
    inner
}

/// One pair of brackets holds all of the text, which makes the ones around it a sum's in Bash.
fn is_bracketed(text: &str) -> bool {
    let Some(rest) = text.strip_prefix('(') else {
        return false;
    };
    let mut rest = rest.chars().peekable();
    closed(&mut rest, '(', ')');
    text.ends_with(')') && rest.next().is_none()
}

impl<'a> Splitter<'a> {
    fn new(line: &'a str, shell: Shell) -> Splitter<'a> {
        Splitter {
            chars: line.chars().peekable(),
            shell,
            commands: Vec::new(),
            words: Vec::new(),
            word: None,
            called: false,
            redirected: false,
            way: None,
            files: Vec::new(),
            here_word: false,
            input: String::new(),
            pipeline: 0,
            within: Vec::new(),
            subshells: 0,
            blocks: Vec::new(),
            opened: 0,
            list_start: 0,
            outer_starts: Vec::new(),
            apart: 0,
            sums: Vec::new(),
            heredocs: Vec::new(),
        }
    }

    fn run(&mut self) {
        let powershell = self.shell == Shell::PowerShell;
        let escape = if powershell { '`' } else { '\\' };
        while let Some(c) = self.chars.next() {
            match c {
                _ if c == escape => {
                    let next = self.chars.next();
                    // A line that ends in it goes on in the next one.
                    if next == Some('\r') {
                        self.chars.next_if_eq(&'\n');
                    } else if let Some(next) = next.filter(|next| *next != '\n') {
                        self.push(next);
                    }
                }
                '@' if powershell
                    && self.word.is_none()
                    && self.chars.peek().is_some_and(|c| "'\"".contains(*c)) =>
                {
                    self.here_string();
                }
                '\'' => self.single_quoted(),
                '"' => self.double_quoted(escape),
                '$' | '`' => self.dollar(c),
                '#' if self.word.is_none() => while self.chars.next_if(|c| *c != '\n').is_some() {},
                '<' | '>' => self.redirection(c),
                '\n' => {
                    self.end_command();
                    self.heredoc_texts();
                    self.next_pipeline();
                    self.list_start = self.commands.len();
                }
                ';' => {
                    self.end_command();
                    self.next_pipeline();
                    self.list_start = self.commands.len();
                }
                '&' | '|' => {
                    self.end_command();
                    let twice = self.chars.next_if_eq(&c).is_some();
                    if c == '|' && !twice {
                        self.chars.next_if_eq(&'&');
                    } else {
                        self.next_pipeline();
                        self.called = powershell && c == '&' && !twice;
                        if !powershell && c == '&' && !twice {
                            self.sent_off();
                        }
                    }
                }
                '(' if powershell && self.at_argument() => self.bracketed(),
                '(' if !powershell && self.runs_nothing() => {}
                '(' => {
                    self.end_command();
                    self.subshells += 1;
                    self.within.push(self.subshells);
                    self.outer_starts.push(self.list_start);
                    self.list_start = self.commands.len();
                }
                // The pattern of a `case`, as nothing is open that this could close.
                ')' if !powershell && self.within.is_empty() => {
                    self.word = None;
                    self.words.clear();
                }
                ')' => {
                    self.end_command();
                    self.within.pop();
                    if let Some(start) = self.outer_starts.pop() {
                        self.list_start = start;
                    }
                }
                '{' if powershell => {
                    self.end_command();
                    self.opened += 1;
                    self.blocks.push(self.opened);
                }
                '}' if powershell => {
                    self.end_command();
                    self.blocks.pop();
                }
                _ if c.is_whitespace() => self.end_word(),
                _ => self.push(c),
            }
        }
        self.end_command();
    }

    fn sent_off(&mut self) {
        // `&>` sends output somewhere.
        if self.chars.peek() != Some(&'>') {
            self.apart += 1;
            for command in &mut self.commands[self.list_start..] {
                command.apart = Some(self.apart);
            }
        }
        self.list_start = self.commands.len();
    }

    fn word(&mut self) -> &mut Word {
        self.word.get_or_insert_default()
    }

    fn push(&mut self, c: char) {
        self.word().text.push(c);
    }

    fn start_quoted(&mut self) {
        let quoted = self.word.is_none();
        self.word().quoted |= quoted;
    }

    fn at_argument(&self) -> bool {
        let before = self.words.first().or(self.word.as_ref());
        let more = self.words.len() + usize::from(self.word.is_some()) > 1;
        before.is_some_and(|first| {
            more || !KEYWORDS.contains(&&*first.text.to_lowercase()) || first.quoted
        })
    }

    /// PowerShell's `(…)` and `@(…)` in an argument, which stand for the output as `$(…)` does.
    fn bracketed(&mut self) {
        let word = self.word();
        if word.text.ends_with('@') {
            word.text.pop();
        }
        let inner = self.until_closed('(', ')');
        self.output_of(&inner);
    }

    /// Bash's brackets that hold no command, read to their end: of `name()`, `name=(…)` and
    /// `((…))`.
    fn runs_nothing(&mut self) -> bool {
        if self.chars.peek() == Some(&')') {
            let Some(name) = self.word.as_mut().or(self.words.last_mut()) else {
                return false;
            };
            name.text.push_str("()");
            self.chars.next();
            self.end_command();
            return true;
        }
        let is_list = self
            .word
            .as_ref()
            .is_some_and(|word| word.text.ends_with('='));
        if !is_list && (self.word.is_some() || self.chars.peek() != Some(&'(')) {
            return false;
        }
        let mut ahead = self.chars.clone();
        let inner = closed(&mut ahead, '(', ')');
        let runs = inner.contains("$(") || inner.contains('`') || inner.contains("<(");
        if runs || (!is_list && !is_bracketed(&inner)) {
            return false;
        }
        self.chars = ahead;
        if !is_list {
            self.sums.push((self.words.len(), inner));
        }
        true
    }

    fn output_of(&mut self, inner: &str) {
        let commands = split(inner, self.shell);
        self.take_in(commands);
        let word = self.word();
        word.open = true;
        word.text.push_str(&format!("$({inner})"));
    }

    fn single_quoted(&mut self) {
        self.start_quoted();
        while let Some(c) = self.chars.next() {
            if c != '\'' {
                self.push(c);
            } else if self.shell == Shell::PowerShell && self.chars.next_if_eq(&'\'').is_some() {
                self.push('\'');
            } else {
                break;
            }
        }
    }

    fn double_quoted(&mut self, escape: char) {
        self.start_quoted();
        let powershell = self.shell == Shell::PowerShell;
        while let Some(c) = self.chars.next() {
            match c {
                '"' if powershell && self.chars.next_if_eq(&'"').is_some() => self.push('"'),
                '"' => break,
                _ if c == escape => match self.chars.next() {
                    Some(next) if powershell || "\\\"$`\n".contains(next) => {
                        if next != '\n' {
                            self.push(next);
                        }
                    }
                    next => {
                        self.push(c);
                        self.word().text.extend(next);
                    }
                },
                '$' | '`' => self.dollar(c),
                _ => self.push(c),
            }
        }
    }

    /// A variable, or a command whose output is meant, which is always written as `$(…)`.
    fn dollar(&mut self, c: char) {
        let command = if c == '`' {
            Some(self.chars.by_ref().take_while(|c| *c != '`').collect())
        } else if self.chars.next_if_eq(&'(').is_some() {
            Some(self.until_closed('(', ')'))
        } else {
            None
        };
        if let Some(inner) = command {
            let is_sum = is_bracketed(&inner) && !inner.contains("$(") && !inner.contains('`');
            if is_sum && self.shell == Shell::Bash {
                let word = self.word();
                word.open = true;
                word.text.push_str(&format!("$({inner})"));
            } else {
                self.output_of(&inner);
            }
            return;
        }
        self.word().open = true;
        self.push('$');
        if self.chars.next_if_eq(&'{').is_some() {
            let name = self.until_closed('{', '}');
            self.word().text.push_str(&format!("{{{name}}}"));
        }
    }

    fn until_closed(&mut self, open: char, close: char) -> String {
        closed(&mut self.chars, open, close)
    }

    /// Adds the commands of a text inside this one, as a subshell's.
    fn take_in(&mut self, commands: Vec<Command>) {
        let base = self.commands.iter().map(|command| command.pipeline).max();
        let base = base.unwrap_or(0).max(self.pipeline) + 1;
        self.subshells += 1;
        let outer = self.subshells;
        let (opened, sent) = (self.opened, self.apart);
        for command in commands {
            let inner = command.within.iter().map(|subshell| outer + subshell);
            let within: Vec<usize> = self
                .within
                .iter()
                .copied()
                .chain([outer])
                .chain(inner)
                .collect();
            self.subshells = self
                .subshells
                .max(within.iter().copied().max().unwrap_or(0));
            let blocks = command.blocks.iter().map(|block| opened + block);
            let blocks: Vec<usize> = self.blocks.iter().copied().chain(blocks).collect();
            let apart = command.apart.map(|apart| sent + apart);
            self.opened = self.opened.max(blocks.iter().copied().max().unwrap_or(0));
            self.apart = self.apart.max(apart.unwrap_or(0));
            self.commands.push(Command {
                pipeline: command.pipeline + base,
                within,
                blocks,
                apart,
                ..command
            });
        }
    }

    fn redirection(&mut self, c: char) {
        // The number before it says what is redirected.
        let number = |word: &Word| word.text.chars().all(|c| c.is_ascii_digit());
        if !self.word.as_ref().is_some_and(number) {
            self.end_word();
        }
        let is_errors = self.word.as_ref().is_some_and(|word| word.text == "2");
        self.word = None;
        let mut sign = String::from(c);
        while let Some(c) = self.chars.next_if(|c| "<>&|".contains(*c)) {
            sign.push(c);
        }
        if self.shell == Shell::Bash && sign == "<<" {
            self.chars.next_if_eq(&'-');
            while self.chars.next_if(|c| *c == ' ').is_some() {}
            let mut end = String::new();
            while let Some(c) = self
                .chars
                .next_if(|c| !c.is_whitespace() && !";&|<>()".contains(*c))
            {
                if !"'\"\\".contains(c) {
                    end.push(c);
                }
            }
            self.heredocs.push((end, None));
        } else {
            self.redirected = true;
            self.way = match sign.as_str() {
                _ if is_errors => None,
                ">" | ">|" => Some(Way::Into),
                ">>" => Some(Way::After),
                "<" => Some(Way::From),
                _ => None,
            };
            self.here_word = self.shell == Shell::Bash && sign == "<<<";
        }
    }

    /// Reads past the heredocs of the line that ended. Their text is only read as commands when a
    /// shell gets it.
    fn heredoc_texts(&mut self) {
        let run = self
            .commands
            .iter()
            .filter(|command| command.pipeline == self.pipeline)
            .any(|command| command.words.first().is_some_and(|w| is_shell(&program(w))));
        for (end, reads) in std::mem::take(&mut self.heredocs) {
            let mut text = String::new();
            while self.chars.peek().is_some() {
                let line: String = self.chars.by_ref().take_while(|c| *c != '\n').collect();
                if line.trim() == end {
                    break;
                }
                text.push_str(&line);
                text.push('\n');
            }
            if run {
                let commands = split(&text, self.shell);
                self.take_in(commands);
            }
            if let Some(command) = reads.and_then(|at| self.commands.get_mut(at)) {
                command.input.push_str(&text);
            }
        }
    }

    /// PowerShell's `@'…'@`, which only ends at the start of a line.
    fn here_string(&mut self) {
        let quote = self.chars.next().unwrap_or('\'');
        while self.chars.next_if(|c| *c != '\n').is_some() {}
        self.chars.next();
        let end = format!("{quote}@");
        let mut text = String::new();
        let mut line = String::new();
        for c in self.chars.by_ref() {
            line.push(c);
            if line == end {
                break;
            }
            if c == '\n' {
                text.push_str(&std::mem::take(&mut line));
            }
        }
        let open = quote == '"' && text.contains('$');
        self.start_quoted();
        let word = self.word();
        word.open |= open;
        word.text.push_str(&text);
    }

    fn end_word(&mut self) {
        let Some(word) = self.word.take() else {
            return;
        };
        if !std::mem::take(&mut self.redirected) {
            self.words.push(word);
        } else if self.here_word {
            self.input.push_str(&word.text);
            self.input.push('\n');
        } else if let Some(way) = self.way.take() {
            self.files.push((way, word));
        }
    }

    fn end_command(&mut self) {
        self.end_word();
        self.redirected = false;
        let input = std::mem::take(&mut self.input);
        let files = std::mem::take(&mut self.files);
        if let Some(first) = self.words.first_mut() {
            first.called = std::mem::take(&mut self.called);
            self.commands.push(Command {
                words: std::mem::take(&mut self.words),
                input,
                pipeline: self.pipeline,
                within: self.within.clone(),
                blocks: self.blocks.clone(),
                apart: None,
                sums: std::mem::take(&mut self.sums),
                files,
            });
        } else if let Some(last) = self.commands.last_mut() {
            // As after the bracket that ends a subshell.
            last.files.extend(files);
        }
        let last = self.commands.len().checked_sub(1);
        for (_, reads) in &mut self.heredocs {
            *reads = reads.or(last);
        }
    }

    fn next_pipeline(&mut self) {
        self.called = false;
        if self.blocks.is_empty() {
            let last = self.commands.iter().map(|command| command.pipeline).max();
            self.pipeline = last.map_or(0, |last| last + 1);
        }
    }
}

/// The folder and the new branch in a `git worktree add`.
pub fn worktree_added(words: &[Word]) -> Option<(Option<&Word>, Option<&Word>)> {
    let at = words
        .windows(2)
        .position(|pair| pair[0].text == "worktree" && pair[1].text == "add")?;
    if !words[..at].iter().any(|word| program(word) == "git") {
        return None;
    }
    let (mut folder, mut branch) = (None, None);
    let mut words = words[at + 2..].iter();
    while let Some(word) = words.next() {
        match word.text.as_str() {
            "-b" | "-B" => branch = words.next(),
            "--reason" => {
                words.next();
            }
            "--" => folder = folder.or(words.next()),
            option if option.starts_with('-') => {}
            _ => folder = folder.or(Some(word)),
        }
    }
    Some((folder, branch))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str, shell: Shell) -> Vec<Vec<String>> {
        split(line, shell)
            .into_iter()
            .map(|command| command.words.into_iter().map(|word| word.text).collect())
            .collect()
    }

    #[test]
    fn a_line_is_split_as_bash_would() {
        assert_eq!(
            words(
                "cd ../a && rm -rf \"b c\" 'd e' f\\ g 2>&1 >log; ls | wc # rm x\nx",
                Shell::Bash
            ),
            [
                vec!["cd", "../a"],
                vec!["rm", "-rf", "b c", "d e", "f g"],
                vec!["ls"],
                vec!["wc"],
                vec!["x"],
            ]
        );
        assert_eq!(
            words("a \\\n b \"\\$x \\d\" \"\"", Shell::Bash),
            [["a", "b", "$x \\d", ""]]
        );
        assert!(split("rm \"$W\"", Shell::Bash)[0].words[1].open);
        assert!(!split("rm '$W'", Shell::Bash)[0].words[1].open);
    }

    #[test]
    fn a_text_that_powershell_runs_is_told_from_one_it_prints() {
        let called = |line| {
            let commands = split(line, Shell::PowerShell);
            let firsts = commands.iter().map(|it| it.words[0].called);
            firsts.collect::<Vec<_>>()
        };
        assert_eq!(called("'a.exe'; & 'a.exe' x; $a"), [false, true, false]);
        assert_eq!(
            called("npm start &\n'a' && $b | & $c"),
            [false, false, false, true]
        );
    }

    #[test]
    fn a_line_is_split_as_powershell_would() {
        assert_eq!(
            words(
                "Remove-Item ..\\a -Recurse; & 'C:\\b c\\x.exe' \"it`\"s\" 'it''s'",
                Shell::PowerShell
            ),
            [
                vec!["Remove-Item", "..\\a", "-Recurse"],
                vec!["C:\\b c\\x.exe", "it\"s", "it's"],
            ]
        );
    }

    #[test]
    fn a_text_given_to_a_program_is_no_command_unless_a_shell_gets_it() {
        let note = "cat > a.md <<'EOF' && ls\nrm -rf ../x\nEOF\nwc a.md";
        assert_eq!(
            words(note, Shell::Bash),
            [vec!["cat"], vec!["ls"], vec!["wc", "a.md"]]
        );
        assert_eq!(
            words("bash <<EOF\nrm x\nEOF", Shell::Bash),
            [vec!["bash"], vec!["rm", "x"]]
        );
        assert_eq!(
            words("Set-Content a @'\nit's; rm x\n'@\nls", Shell::PowerShell),
            [vec!["Set-Content", "a", "it's; rm x\n"], vec!["ls"]]
        );
    }

    #[test]
    fn powershell_takes_a_bracket_in_an_argument_as_its_output() {
        assert_eq!(
            words(
                "Remove-Item (Join-Path a b).x -Recurse; $d = @('a', 'b')",
                Shell::PowerShell
            ),
            [
                vec!["Join-Path", "a", "b"],
                vec!["Remove-Item", "$(Join-Path a b).x", "-Recurse"],
                vec!["a,", "b"],
                vec!["$d", "=", "$('a', 'b')"],
            ]
        );
        assert_eq!(
            words("if (Test-Path a) { ls }", Shell::PowerShell),
            [vec!["if"], vec!["Test-Path", "a"], vec!["ls"]]
        );
    }

    #[test]
    fn commands_know_their_pipeline_and_subshell() {
        let within = |line: &str| -> Vec<Vec<usize>> {
            let commands = split(line, Shell::Bash).into_iter();
            commands.map(|command| command.within).collect()
        };
        assert_eq!(within("(a; (b)); (c)"), [vec![1], vec![1, 2], vec![3]]);
        assert_eq!(
            within("a $(b; (c)) $(d)"),
            [vec![1], vec![1, 2], vec![3], vec![]]
        );
        let places = |line: &str, shell: Shell| -> Vec<(String, usize, usize)> {
            let commands = split(line, shell).into_iter();
            commands
                .map(|c| (c.words[0].text.clone(), c.pipeline, c.within.len()))
                .collect()
        };
        let place = |name: &str, pipeline, depth| (name.to_owned(), pipeline, depth);
        assert_eq!(
            places("(cd a && ls) | wc || x", Shell::Bash),
            [
                place("cd", 0, 1),
                place("ls", 1, 1),
                place("wc", 1, 0),
                place("x", 2, 0)
            ]
        );
        assert_eq!(
            words("rm \"$(dirname \"$x\")/a\" `pwd`", Shell::Bash),
            [
                vec!["dirname", "$x"],
                vec!["pwd"],
                vec!["rm", "$(dirname \"$x\")/a", "$(pwd)"]
            ]
        );
        assert_eq!(
            places("gci | % { a; rm ${x} }; ls", Shell::PowerShell),
            [
                place("gci", 0, 0),
                place("%", 0, 0),
                place("a", 0, 0),
                place("rm", 0, 0),
                place("ls", 1, 0)
            ]
        );
    }

    #[test]
    fn commands_know_their_script_block_and_what_the_shell_does_not_wait_for() {
        let blocks = |line: &str| -> Vec<Vec<usize>> {
            let commands = split(line, Shell::PowerShell).into_iter();
            commands.map(|command| command.blocks).collect()
        };
        assert_eq!(
            blocks("while (a) { b; if (c) { d } }; e"),
            [
                vec![],
                vec![],
                vec![1],
                vec![1],
                vec![1],
                vec![1, 2],
                vec![]
            ]
        );
        let apart = |line: &str| -> Vec<String> {
            let commands = split(line, Shell::Bash).into_iter();
            let sent = commands.filter(|command| command.apart.is_some());
            sent.map(|command| command.words[0].text.clone()).collect()
        };
        assert_eq!(apart("a; b && c | d & e"), ["b", "c", "d"]);
        assert_eq!(apart("x; (a; b) 2>&1 & c"), ["a", "b"]);
        assert_eq!(apart("(a; b & c); d"), ["b"]);
        assert!(apart("a && b; c &>log").is_empty());
    }

    #[test]
    fn a_sum_in_bash_is_kept_beside_the_words() {
        let line = "for ((i=0; i<3; i++)) do a; ((n++)) && b; done";
        assert_eq!(
            words(line, Shell::Bash),
            [vec!["for", "do", "a"], vec!["b"], vec!["done"]]
        );
        let sums: Vec<_> = split(line, Shell::Bash)
            .into_iter()
            .map(|it| it.sums)
            .collect();
        let sum = |at, text: &str| vec![(at, text.to_owned())];
        assert_eq!(sums, [sum(1, "(i=0; i<3; i++)"), sum(0, "(n++)"), vec![]]);
    }
}
