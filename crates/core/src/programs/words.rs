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

/// Whether `line` is ssh connecting to `host`.
pub(super) fn is_ssh_to(line: &str, host: &str) -> bool {
    let (program, rest) = parts(line);
    if !program.eq_ignore_ascii_case("ssh") {
        return false;
    }
    let args = rest.split_whitespace().map(|arg| arg.trim_matches('"'));
    past_ssh_to(args, host).is_some()
}

/// How many of ssh's arguments come before the command it runs on `host`; `None` for another host.
pub(crate) fn past_ssh_to<'t>(args: impl Iterator<Item = &'t str>, host: &str) -> Option<usize> {
    const WITH_VALUE: &str = "BbcDEeFIiJLlmOoPpQRSWw";
    let mut args = args.enumerate();
    while let Some((at, arg)) = args.next() {
        match arg.strip_prefix('-') {
            Some(option) => {
                // The letter that takes a value has it behind it, or else in the next one.
                if option.find(|c| WITH_VALUE.contains(c)) == Some(option.len() - 1) {
                    args.next();
                }
            }
            None => {
                let name = arg.rsplit_once('@').map_or(arg, |(_, name)| name);
                return name.eq_ignore_ascii_case(host).then_some(at + 1);
            }
        }
    }
    None
}

/// Whether the line has Windows start a program, which then comes from Windows and not from it.
pub(super) fn hands_over(line: &str) -> bool {
    const WAYS: [&[&str]; 6] = [
        &["win32_process", "create"],
        &["wmic", "create"],
        &["schtasks", "/run"],
        &["schtasks", "-run"],
        &["start-scheduledtask"],
        &["shell.application"],
    ];
    let lower = line.to_lowercase();
    parts(line).0.eq_ignore_ascii_case("explorer")
        || WAYS
            .iter()
            .any(|way| way.iter().all(|word| lower.contains(word)))
        || lower.lines().any(opens)
}

/// Whether a line in lower case opens something the way a double click does. For a folder or an app
/// from the Store that is up to Windows.
fn opens(line: &str) -> bool {
    const FROM_HERE: [&str; 9] = [
        "/c",
        "//c",
        "/k",
        "-c",
        "-command",
        "-noprofile",
        "powershell",
        "pwsh",
        "=",
    ];
    const BREAKS: [char; 6] = [';', '|', '&', '(', '{', '`'];
    let mut begins = true;
    let mut words = line.split_whitespace().peekable();
    while let Some(word) = words.next() {
        let bare = |c: char| BREAKS.contains(&c) || matches!(c, '"' | '\'' | ')' | '}');
        let name = word.trim_matches(bare);
        if begins || word.starts_with(BREAKS) {
            match name {
                "start-process" | "saps" | "invoke-item" => return true,
                "ii" | "explorer" | "explorer.exe" if words.peek().is_some_and(|it| *it != "=") => {
                    return true;
                }
                "start" => {
                    // The title of the window, which can have more than one word.
                    let title = words.next_if(|it| it.starts_with('"'));
                    if title.is_some_and(|it| it == "\"" || !it.ends_with('"')) {
                        words.by_ref().find(|it| it.ends_with('"'));
                    }
                    // With `/b` it is a program in the same console, and with `=` a name in code.
                    let next = words.peek();
                    if next.map_or(title.is_some(), |it| !matches!(*it, "/b" | "//b" | "=")) {
                        return true;
                    }
                }
                _ => {}
            }
        }
        begins = FROM_HERE.contains(&word) || word.ends_with(BREAKS);
    }
    false
}

/// A command line without the folder of its program.
pub(super) fn short(line: &str) -> String {
    let (program, rest) = parts(line);
    if matches!(program.to_lowercase().as_str(), "java" | "javaw") {
        return one_line(&format!("{program} {}", of_java(rest)));
    }
    one_line(&format!("{program} {}", rest.trim()))
}

/// The program's name and what follows it.
fn parts(line: &str) -> (&str, &str) {
    let line = line.trim();
    let (program, rest) = match line.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
        None => line.split_once(' ').unwrap_or((line, "")),
    };
    (stem(program), rest)
}

/// What Java runs, without the options before it, which are often longer than what is shown.
fn of_java(rest: &str) -> String {
    let mut quoted = false;
    let mut args = rest
        .split(|c: char| {
            quoted ^= c == '"';
            c.is_whitespace() && !quoted
        })
        .filter(|it| !it.is_empty())
        .peekable();
    while let Some(option) = args.next_if(|it| it.trim_start_matches('"').starts_with('-')) {
        let option = option.trim_matches('"');
        let apart = matches!(
            option,
            "-cp" | "-classpath" | "--class-path" | "-p" | "--module-path"
        ) || option.starts_with("--add-") && !option.contains('=');
        if apart {
            args.next();
        }
    }
    args.collect::<Vec<_>>().join(" ")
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
    fn an_ssh_to_the_mac_is_known_by_where_it_goes() {
        let to_mac = |line| is_ssh_to(line, "mac");
        assert!(to_mac("ssh mac"));
        assert!(to_mac(
            r#""C:\Windows\System32\OpenSSH\ssh.exe" -o BatchMode=yes -tp 22 mac "~/run sim""#
        ));
        assert!(to_mac(
            "ssh.exe -oBatchMode=yes -- me@Mac git-receive-pack x"
        ));
        assert!(!to_mac("ssh -l mac vps"));
        assert!(!to_mac("ssh vps mac"));
        assert!(!to_mac("scp a mac:b"));
        assert!(!to_mac("ssh"));
    }

    #[test]
    fn a_line_that_has_windows_start_a_program_is_known() {
        for line in [
            r"C:\Windows\explorer.exe D:\app\run.cmd",
            "powershell -Command Invoke-CimMethod Win32_Process -MethodName Create -Arguments @{}",
            "wmic process call create notepad",
            "schtasks /run /tn build",
            "schtasks -run -tn build",
            "powershell Start-ScheduledTask build",
            "powershell (New-Object -ComObject Shell.Application).ShellExecute('a.exe')",
            "cmd /c start notepad",
            "cmd //c \"start notes.txt\"",
            "start ms-settings:",
            "cd docs && start .",
            "cd docs && explorer .",
            "echo a; start \"\" notes.txt",
            "start \"my notes\" notes.txt",
            "start \"notes.txt\"",
            "cd /d d: && explorer \"my notes\"",
            "make\nstart notes.txt",
            "powershell -NoProfile -Command ii .",
            "Get-ChildItem *.png | % { Invoke-Item $_ }",
            "$it = Start-Process notes.txt -PassThru",
        ] {
            assert!(hands_over(line), "{line}");
        }
        for line in [
            "powershell Get-CimInstance Win32_Process",
            "schtasks /query",
            "powershell Get-ScheduledTask",
            r"D:\explorer\build.exe",
            "npm start --silent",
            "start = time.time()",
            "grep -rn start-process src",
            "start \"\" /b build",
            "start \"my build\" /b build",
            "npm run start -- --port 1",
            "cmd /c start /b build",
            "docker start db",
            "git commit -m \"we start here\"",
        ] {
            assert!(!hands_over(line), "{line}");
        }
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
        let opens = "--add-opens=java.base/java.util=ALL-UNNAMED --add-opens java.base/java.lang=ALL-UNNAMED";
        let gradle = format!(
            r#""C:\Program Files\Java\bin\java.exe" {opens} -Xmx2g "-Dfile.encoding=UTF-8" -cp "C:\My {}\gradle.jar" org.gradle.launcher.daemon.bootstrap.GradleDaemon 8.5"#,
            "x".repeat(LONGEST)
        );
        assert_eq!(
            short(&gradle),
            "java org.gradle.launcher.daemon.bootstrap.GradleDaemon 8.5"
        );
        assert_eq!(short("java -jar app.jar --port 1"), "java app.jar --port 1");
        assert_eq!(short("a\nb"), "a b");
        assert_eq!(short(""), "");
        assert_eq!(stem("é.x"), "é.x");
    }
}
