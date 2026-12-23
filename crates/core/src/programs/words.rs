//! What a program is called, from its command line and from what Claude said it runs.

/// The most characters of a command line that are shown.
const LONGEST: usize = 200;

/// Whether Claude Code started it to run a tool's command, and not for itself.
pub(super) fn is_tools_shell(line: &str) -> bool {
    line.contains("shell-snapshots") || line.contains("__claudeCode")
}

/// The command in Claude Code's own wrapping of it for Bash.
pub(super) fn unwrapped(line: &str) -> Option<String> {
    let (_, rest) = line.split_once("eval '")?;
    // Its own steps after the command, the last of which could also be in the command.
    let end = rest.rfind("' < /dev/null").or_else(|| rest.rfind("' && "));
    let command = &rest[..end.or_else(|| rest.rfind('\''))?];
    let command = command.replace("\\\"", "\"").replace("'\"'\"'", "'");
    Some(one_line(&command))
}

/// Whether the command is in the line, however each of the two is quoted.
pub(super) fn has(line: &str, command: &str) -> bool {
    let bare = |text: &str| -> String {
        let quoting = |c: char| c.is_whitespace() || matches!(c, '\'' | '"' | '\\');
        text.chars().filter(|c| !quoting(*c)).collect()
    };
    let command = bare(command);
    !command.is_empty() && bare(line).contains(&command)
}

/// A command line without the folder of its program.
pub(super) fn short(line: &str) -> String {
    let line = line.trim();
    let (program, rest) = match line.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
        None => line.split_once(' ').unwrap_or((line, "")),
    };
    one_line(&format!("{} {}", stem(program), rest.trim()))
}

/// A program's file by its bare name.
pub(super) fn stem(file: &str) -> &str {
    let name = file.rsplit(['\\', '/']).next().unwrap_or(file);
    let ending = name
        .len()
        .checked_sub(4)
        .filter(|&at| name.is_char_boundary(at));
    match ending.map(|at| name.split_at(at)) {
        Some((stem, end)) if end.eq_ignore_ascii_case(".exe") => stem,
        _ => name,
    }
}

pub(super) fn one_line(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let line = words.join(" ");
    match line.char_indices().nth(LONGEST) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WRAPPED: &str = r#""C:\Program Files\Git\bin\bash.exe" -c "source /c/Users/User/.claude/shell-snapshots/snapshot-bash-x.sh 2>/dev/null || true && { eval 'echo '\"'\"'a b'\"'\"' && npm run \"dev\"' < /dev/null; } && { pwd -P >| /tmp/claude-d522-cwd; }""#;

    #[test]
    fn a_command_is_found_in_what_claude_code_makes_of_it() {
        assert!(is_tools_shell(WRAPPED));
        let command = r#"echo 'a b' && npm run "dev""#;
        assert_eq!(unwrapped(WRAPPED).as_deref(), Some(command));
        assert!(has(WRAPPED, command));
        assert!(!has(WRAPPED, "npm run build"));
        assert!(!has(WRAPPED, " "));
    }

    #[test]
    fn a_line_is_shown_without_folders_and_on_one_line() {
        assert_eq!(
            short(r#""C:\Program Files\nodejs\node.exe"  vite --port 1"#),
            "node vite --port 1"
        );
        assert_eq!(
            short(r"C:\Windows\System32\PING.EXE -n 5 ::1"),
            "PING -n 5 ::1"
        );
        assert_eq!(short("a\nb"), "a b");
        assert_eq!(short(""), "");
        assert_eq!(stem("é.x"), "é.x");
    }
}
