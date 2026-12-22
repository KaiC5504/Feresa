//! Reads the text of a shell command far enough to tell which programs it runs on what.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    Bash,
    PowerShell,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Word {
    pub text: String,
    /// Holds a variable or a command's output, so the text is not what the program gets.
    pub open: bool,
}

/// The simple commands of a line, each its words without quotes. Redirections are left out.
pub fn split(line: &str, shell: Shell) -> Vec<Vec<Word>> {
    let mut commands = Vec::new();
    let mut words: Vec<Word> = Vec::new();
    let mut word: Option<Word> = None;
    let mut redirected = false;
    let mut chars = line.chars().peekable();
    let escape = match shell {
        Shell::Bash => '\\',
        Shell::PowerShell => '`',
    };
    while let Some(c) = chars.next() {
        match c {
            _ if c == escape => {
                let next = chars.next();
                // A line that ends in it goes on in the next one.
                if next == Some('\r') {
                    chars.next_if_eq(&'\n');
                } else if let Some(next) = next.filter(|next| *next != '\n') {
                    word.get_or_insert_default().text.push(next);
                }
            }
            '\'' => {
                let word = word.get_or_insert_default();
                while let Some(c) = chars.next() {
                    if c != '\'' {
                        word.text.push(c);
                    } else if shell == Shell::PowerShell && chars.next_if_eq(&'\'').is_some() {
                        word.text.push('\'');
                    } else {
                        break;
                    }
                }
            }
            '"' => {
                let word = word.get_or_insert_default();
                while let Some(c) = chars.next() {
                    match c {
                        '"' if shell == Shell::PowerShell && chars.next_if_eq(&'"').is_some() => {
                            word.text.push('"');
                        }
                        '"' => break,
                        _ if c == escape => match chars.next() {
                            Some(next)
                                if shell == Shell::PowerShell || "\\\"$`\n".contains(next) =>
                            {
                                if next != '\n' {
                                    word.text.push(next);
                                }
                            }
                            next => {
                                word.text.push(c);
                                word.text.extend(next);
                            }
                        },
                        _ => {
                            word.open |= c == '$' || c == '`';
                            word.text.push(c);
                        }
                    }
                }
            }
            '#' if word.is_none() => while chars.next_if(|c| *c != '\n').is_some() {},
            '<' | '>' => {
                // The number before it says what is redirected.
                let number = |word: &Word| word.text.chars().all(|c| c.is_ascii_digit());
                if !word.as_ref().is_some_and(number) {
                    end_word(&mut word, &mut words, &mut redirected);
                }
                word = None;
                while chars.next_if(|c| "<>&|".contains(*c)).is_some() {}
                redirected = true;
            }
            ';' | '\n' | '&' | '|' | '(' | ')' => {
                end_word(&mut word, &mut words, &mut redirected);
                redirected = false;
                if !words.is_empty() {
                    commands.push(std::mem::take(&mut words));
                }
            }
            _ if c.is_whitespace() => end_word(&mut word, &mut words, &mut redirected),
            _ => {
                let word = word.get_or_insert_default();
                word.open |= c == '$' || c == '`';
                word.text.push(c);
            }
        }
    }
    end_word(&mut word, &mut words, &mut redirected);
    if !words.is_empty() {
        commands.push(words);
    }
    commands
}

fn end_word(word: &mut Option<Word>, words: &mut Vec<Word>, redirected: &mut bool) {
    if let Some(word) = word.take()
        && !std::mem::take(redirected)
    {
        words.push(word);
    }
}

/// The worktree a `git worktree add` makes, as far as its text tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Added {
    /// The name of its folder.
    Folder(String),
    /// Its new branch, when the folder is not written out.
    Branch(String),
}

pub fn worktrees_added(line: &str, shell: Shell) -> Vec<Added> {
    if !line.contains("worktree") {
        return Vec::new();
    }
    split(line, shell)
        .iter()
        .filter_map(|words| {
            let at = words
                .windows(2)
                .position(|pair| pair[0].text == "worktree" && pair[1].text == "add")?;
            let git = words[..at].iter().any(|word| {
                let name = word.text.rsplit(['/', '\\']).next().unwrap_or_default();
                name.eq_ignore_ascii_case("git") || name.eq_ignore_ascii_case("git.exe")
            });
            git.then(|| added(&words[at + 2..])).flatten()
        })
        .collect()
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
    let folder = folder?;
    if folder.open {
        return branch
            .filter(|branch| !branch.open)
            .map(|branch| Added::Branch(branch.text.clone()));
    }
    let name = folder.text.trim_end_matches(['/', '\\']);
    let name = name.rsplit(['/', '\\', ':']).next()?;
    (!name.is_empty() && name != "." && name != "..").then(|| Added::Folder(name.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str, shell: Shell) -> Vec<Vec<String>> {
        split(line, shell)
            .into_iter()
            .map(|words| words.into_iter().map(|word| word.text).collect())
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
        assert!(split("rm \"$W\"", Shell::Bash)[0][1].open);
        assert!(!split("rm '$W'", Shell::Bash)[0][1].open);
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
    fn the_worktrees_a_line_adds_are_named() {
        let folder = |name: &str| Added::Folder(name.into());
        let branch = |name: &str| Added::Branch(name.into());
        let bash = |line: &str| worktrees_added(line, Shell::Bash);
        assert_eq!(bash("git worktree add ../x-core"), [folder("x-core")]);
        assert_eq!(
            bash("cd /d/r && git -C /d/r worktree add -b feat --no-track '/d/w/x y/' main && ls"),
            [folder("x y")]
        );
        assert_eq!(
            bash("git worktree add -b a \"$W/a\"; git worktree add -B b $(pwd)-b"),
            [branch("a"), branch("b")]
        );
        assert_eq!(
            bash("git worktree add 2>/dev/null ../x main"),
            [folder("x")]
        );
        assert_eq!(
            worktrees_added("git worktree add ..\\x-core -b x", Shell::PowerShell),
            [folder("x-core")]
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
