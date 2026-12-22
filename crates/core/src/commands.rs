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
}

/// One program and its arguments, without quotes. Redirections are left out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Command {
    pub words: Vec<Word>,
    /// The same for the commands of one pipeline.
    pub pipeline: usize,
    /// How many subshells it is in.
    pub depth: usize,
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
    /// The next word is where output goes or input comes from.
    redirected: bool,
    pipeline: usize,
    depth: usize,
    /// Open PowerShell script blocks, which belong to the pipeline they are in.
    blocks: usize,
    /// What ends each heredoc whose text starts at the next line.
    heredocs: Vec<String>,
}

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

impl<'a> Splitter<'a> {
    fn new(line: &'a str, shell: Shell) -> Splitter<'a> {
        Splitter {
            chars: line.chars().peekable(),
            shell,
            commands: Vec::new(),
            words: Vec::new(),
            word: None,
            redirected: false,
            pipeline: 0,
            depth: 0,
            blocks: 0,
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
                }
                ';' => {
                    self.end_command();
                    self.next_pipeline();
                }
                '&' | '|' => {
                    self.end_command();
                    let twice = self.chars.next_if_eq(&c).is_some();
                    if c == '|' && !twice {
                        self.chars.next_if_eq(&'&');
                    } else {
                        self.next_pipeline();
                    }
                }
                '(' => {
                    self.end_command();
                    self.depth += 1;
                }
                ')' => {
                    self.end_command();
                    self.depth = self.depth.saturating_sub(1);
                }
                '{' if powershell => {
                    self.end_command();
                    self.blocks += 1;
                }
                '}' if powershell => {
                    self.end_command();
                    self.blocks = self.blocks.saturating_sub(1);
                }
                _ if c.is_whitespace() => self.end_word(),
                _ => self.push(c),
            }
        }
        self.end_command();
    }

    fn word(&mut self) -> &mut Word {
        self.word.get_or_insert_default()
    }

    fn push(&mut self, c: char) {
        self.word().text.push(c);
    }

    fn single_quoted(&mut self) {
        self.word();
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
        self.word();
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
            let mut inner = String::new();
            for c in self.chars.by_ref().take_while(|c| *c != '`') {
                inner.push(c);
            }
            Some(inner)
        } else if self.chars.next_if_eq(&'(').is_some() {
            Some(self.until_closed('(', ')'))
        } else {
            None
        };
        self.word().open = true;
        self.push('$');
        if let Some(inner) = command {
            let commands = split(&inner, self.shell);
            self.take_in(commands);
            self.word().text.push_str(&format!("({inner})"));
        } else if self.chars.next_if_eq(&'{').is_some() {
            let name = self.until_closed('{', '}');
            self.word().text.push_str(&format!("{{{name}}}"));
        }
    }

    fn until_closed(&mut self, open: char, close: char) -> String {
        let mut inner = String::new();
        let mut depth = 1;
        for c in self.chars.by_ref() {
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

    /// Adds the commands of a text inside this one, as a subshell's.
    fn take_in(&mut self, commands: Vec<Command>) {
        let base = self.commands.iter().map(|command| command.pipeline).max();
        let base = base.unwrap_or(0).max(self.pipeline) + 1;
        let depth = self.depth + 1;
        self.commands
            .extend(commands.into_iter().map(|command| Command {
                pipeline: command.pipeline + base,
                depth: command.depth + depth,
                ..command
            }));
    }

    fn redirection(&mut self, c: char) {
        // The number before it says what is redirected.
        let number = |word: &Word| word.text.chars().all(|c| c.is_ascii_digit());
        if !self.word.as_ref().is_some_and(number) {
            self.end_word();
        }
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
            self.heredocs.push(end);
        } else {
            self.redirected = true;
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
        for end in std::mem::take(&mut self.heredocs) {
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
        let word = self.word();
        word.open |= open;
        word.text.push_str(&text);
    }

    fn end_word(&mut self) {
        if let Some(word) = self.word.take()
            && !std::mem::take(&mut self.redirected)
        {
            self.words.push(word);
        }
    }

    fn end_command(&mut self) {
        self.end_word();
        self.redirected = false;
        if !self.words.is_empty() {
            self.commands.push(Command {
                words: std::mem::take(&mut self.words),
                pipeline: self.pipeline,
                depth: self.depth,
            });
        }
    }

    fn next_pipeline(&mut self) {
        if self.blocks == 0 {
            let last = self.commands.iter().map(|command| command.pipeline).max();
            self.pipeline = last.map_or(0, |last| last + 1);
        }
    }
}

/// The worktree a `git worktree add` makes, as far as its text tells.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Added {
    /// The name of its folder.
    pub folder: Option<String>,
    /// The branch it makes.
    pub branch: Option<String>,
}

pub fn worktrees_added(line: &str, shell: Shell) -> Vec<Added> {
    if !line.contains("worktree") {
        return Vec::new();
    }
    split(line, shell)
        .iter()
        .filter_map(|Command { words, .. }| {
            let at = words
                .windows(2)
                .position(|pair| pair[0].text == "worktree" && pair[1].text == "add")?;
            let git = words[..at].iter().any(|word| program(word) == "git");
            git.then(|| added(&words[at + 2..])).flatten()
        })
        .collect()
}

/// What the program gets, when the text says.
fn written(word: Option<&Word>) -> Option<&str> {
    word.filter(|word| !word.open).map(|word| &*word.text)
}

fn added(words: &[Word]) -> Option<Added> {
    let mut branch = None;
    let mut folder = None;
    let mut words = words.iter();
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
    let folder = written(folder).and_then(|path| {
        path.trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\', ':'])
            .next()
    });
    let added = Added {
        folder: folder
            .filter(|name| !matches!(*name, "" | "." | ".."))
            .map(str::to_owned),
        branch: written(branch).map(str::to_owned),
    };
    (added != Added::default()).then_some(added)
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
    fn commands_know_their_pipeline_and_subshell() {
        let places = |line: &str, shell: Shell| -> Vec<(String, usize, usize)> {
            let commands = split(line, shell).into_iter();
            commands
                .map(|c| (c.words[0].text.clone(), c.pipeline, c.depth))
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
    fn the_worktrees_a_line_adds_are_named() {
        let added = |folder: &str, branch: &str| {
            let given = |name: &str| (!name.is_empty()).then(|| name.to_owned());
            Added {
                folder: given(folder),
                branch: given(branch),
            }
        };
        let bash = |line: &str| worktrees_added(line, Shell::Bash);
        assert_eq!(bash("git worktree add ../x-core"), [added("x-core", "")]);
        assert_eq!(
            bash("cd /d/r && git -C /d/r worktree add -b feat --no-track '/d/w/x y/' main && ls"),
            [added("x y", "feat")]
        );
        assert_eq!(
            bash("git worktree add -b a \"$W/a\"; git worktree add -B b $(pwd)-b"),
            [added("", "a"), added("", "b")]
        );
        assert_eq!(
            bash("git worktree add 2>/dev/null ../x main"),
            [added("x", "")]
        );
        assert_eq!(
            worktrees_added("git worktree add ..\\x-core -b x", Shell::PowerShell),
            [added("x-core", "x")]
        );
        for nothing in [
            "git worktree list",
            "git worktree add \"$W\"",
            "git worktree add .",
            "echo \"git worktree add ../x\"",
            "./add-worktrees.sh ../x",
            "git worktree remove ../x",
        ] {
            assert_eq!(bash(nothing), [], "{nothing}");
        }
    }
}
