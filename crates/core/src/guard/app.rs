//! Apps whose windows belong in the session's app tab. What a script starts is not refused: the
//! window lays that over the tab by itself.

use feresa_protocol::AppKind;

use super::instead::Opened;
use super::reader::{Reader, UNKNOWN, is_text};
use crate::commands::{Shell, Word};
use crate::programs::app_of;

const GODOT: &str = "Feresa stopped this: Godot's window belongs in the session's app tab. Use app_open with the same project and arguments, then app_look and app_act. Runs with --headless go on as before.";

/// Godot's options with which it opens no window.
const NO_WINDOW: [&str; 23] = [
    "--headless",
    "--no-window",
    "--version",
    "--help",
    "-h",
    "/?",
    "--export",
    "--export-release",
    "--export-debug",
    "--export-pack",
    "--export-patch",
    "--import",
    "--doctool",
    "--gdextension-docs",
    "--check-only",
    "--build-solutions",
    "--dump-gdextension-interface",
    "--dump-gdextension-interface-json",
    "--dump-extension-api",
    "--dump-extension-api-with-docs",
    "--validate-extension-api",
    "--convert-3to4",
    "--validate-conversion-3to4",
];
/// Files named after an app that are scripts and not the app.
const SCRIPTS: [&str; 10] = [
    ".sh", ".py", ".ps1", ".bat", ".cmd", ".js", ".mjs", ".ts", ".rb", ".pl",
];
/// What `$(…)` holds when it asks where a program is.
const WHERE: [&str; 6] = ["which", "where", "where.exe", "command", "type", "cygpath"];

impl Reader<'_> {
    pub(super) fn runs_app(&self, first: &Word, rest: &[Word]) -> Option<String> {
        if !self.protected.instead.browser {
            return None;
        }
        let powershell = self.shell == Shell::PowerShell;
        let text = powershell && is_text(first) && !first.called;
        // As in `@{ godot = 1 }` and `godot() { … }`, whose parts read like commands.
        let part = rest.first().is_some_and(|it| it.text == "=")
            || rest.is_empty() && !first.open && !first.text.to_lowercase().ends_with(".exe");
        if text || part || self.functions.contains(&first.text) {
            return None;
        }
        let splits = !powershell && first.open && !first.quoted;
        self.filled(first, &[]).into_iter().find_map(|value| {
            // A variable may hold a program with its first arguments.
            let (program, held) = match value.split_once(' ') {
                Some((program, held)) if splits => (program, held),
                _ => (value.as_str(), ""),
            };
            let app = app_named(program).or_else(|| by_variable(first, program))?;
            let held = held.split_whitespace().map(str::to_owned);
            self.refuses(app, held.chain(self.given(rest, false)).collect())
        })
    }

    /// `program` is one that starts what it is given.
    pub(super) fn opens_app(&self, program: &str, words: &[Word]) -> Option<String> {
        if !self.protected.instead.browser {
            return None;
        }
        let starts = self.is_start_process(program);
        let option = |word: &Word| word.text.to_lowercase().starts_with("-f");
        let at = match words.iter().position(option).filter(|_| starts) {
            Some(option) => option + 1,
            None => match self.opened(program, words) {
                Opened::Word(at) => at,
                Opened::Elsewhere | Opened::Nothing => return None,
            },
        };
        let word = words.get(at)?;
        // Anything else may be a folder or a document of that name.
        let runs = |file: &str| {
            file.to_lowercase().ends_with(".exe")
                || program.starts_with('s') && !file.contains(['/', '\\', '.'])
        };
        let app = self.filled(word, &[]).into_iter().find_map(|value| {
            app_named(&value)
                .filter(|_| runs(&value))
                .or_else(|| by_variable(word, &value))
        })?;
        let mut args = self.given(&words[..at], starts);
        args.extend(self.given(&words[at + 1..], starts));
        self.refuses(app, args)
    }

    /// The arguments as the program gets them; `lists` when one may hold several.
    fn given(&self, words: &[Word], lists: bool) -> Vec<String> {
        let mut given = Vec::new();
        for word in words {
            let splatted = word.text.strip_prefix('@');
            let word = match splatted.filter(|_| self.shell == Shell::PowerShell) {
                Some(name) => &Word {
                    text: format!("${name}"),
                    open: true,
                    ..Word::default()
                },
                None => word,
            };
            let splits = lists || self.shell == Shell::Bash && word.open && !word.quoted;
            for value in self.values(std::slice::from_ref(word), &[]) {
                if splits {
                    given.extend(value.split_whitespace().map(str::to_owned));
                } else {
                    given.push(value);
                }
            }
        }
        given
    }

    fn refuses(&self, app: AppKind, args: Vec<String>) -> Option<String> {
        // What comes after is for the project.
        let own = args.iter().take_while(|it| !matches!(&***it, "--" | "++"));
        let own: Vec<&str> = own.map(String::as_str).collect();
        // It may hold any option, unless it is the value of the one before it.
        let unsure = own.iter().enumerate().any(|(at, it)| {
            let before = at.checked_sub(1).map_or("", |at| own[at]).to_lowercase();
            let of_option = before.starts_with('-') && !"-argumentlist".starts_with(&*before);
            it.chars().eq([UNKNOWN]) && !of_option
        });
        if unsure {
            return None;
        }
        match app {
            AppKind::Godot => {
                let headless = own
                    .windows(2)
                    .any(|it| it == ["--display-driver", "headless"]);
                let none = headless || own.iter().any(|it| NO_WINDOW.contains(it));
                (!none).then(|| GODOT.into())
            }
        }
    }
}

fn app_named(program: &str) -> Option<AppKind> {
    let program = program.to_lowercase();
    let script = SCRIPTS.iter().any(|ending| program.ends_with(ending));
    app_of(&program)
        .filter(|app| !script && (program.ends_with(".exe") || is_plain(*app, &program)))
}

/// Whether it is the app's own name, with a version at most: `godot_tests` is somebody's helper.
fn is_plain(app: AppKind, program: &str) -> bool {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    match app {
        AppKind::Godot => {
            let rest = name.trim_start_matches("godot");
            let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit() || ".-".contains(c));
            matches!(rest, "" | "mono") || rest.starts_with("_v")
        }
    }
}

/// The app a variable is named after when its value is not told, as in `$GODOT`, or the one that
/// `$(which godot)` looks for.
fn by_variable(word: &Word, value: &str) -> Option<AppKind> {
    if !word.open || !value.contains([UNKNOWN, '*', '?']) {
        return None;
    }
    if let Some(inner) = word.text.strip_prefix("$(") {
        let words: Vec<&str> = inner.trim_end_matches(')').split_whitespace().collect();
        let (first, last) = (words.first()?, words.last()?);
        return app_named(last.trim_matches(['"', '\''])).filter(|_| WHERE.contains(first));
    }
    let name = word.text.rsplit(['/', '\\']).next()?.strip_prefix('$')?;
    let name = name.trim_start_matches('{').to_lowercase();
    app_of(name.strip_prefix("env:").unwrap_or(&name))
}

#[cfg(test)]
mod tests {
    use super::super::instead::Instead;
    use super::super::{Protected, judge};
    use super::*;

    fn told(command: &str, shell: Shell, browser: bool) -> Option<String> {
        let instead = Instead {
            browser,
            ..Instead::default()
        };
        let protected = Protected {
            instead,
            ..Protected::default()
        };
        judge(command, shell, r"Q:\Repos\game", &protected)
    }

    #[test]
    fn godot_with_a_window_belongs_in_its_tab() {
        for command in [
            "godot --path .",
            "/d/Apps/Godot_v4.7.1-stable_win64.exe",
            "/d/Apps/Godot_v4.7.1-stable_win64_console.exe --path . res://town.tscn",
            "'D:\\My Apps\\Godot_v4.7.1-stable_win64.exe' -e --path /d/game &",
            "cd game && timeout 20 godot4 --path . --quit-after 60 2>&1 | tail -20",
            "GODOT=/d/Apps/Godot_v4.7.1-stable_win64_console.exe; \"$GODOT\" --path .",
            "GODOT=$(ls /d/Apps/*.exe | head -1); $GODOT --path .",
            "\"$GODOT\" --path \"$W_UNSET\"",
            "${GODOT_BIN} --path .",
            "\"$(which godot)\" --path .",
            "G='godot --path .'; $G --verbose",
            "A='--path . --verbose'; godot $A",
            "nohup env A=1 godot --path . > a.log 2>&1 &",
            "godot --path . -- --headless",
            "godot --path . ++ --headless",
            "godot --display-driver windows --path .",
            "bash -c 'godot --path .'",
            "bash <<E\ngodot --path .\nE",
            "start godot --path .",
            "start \"Game\" /d/Apps/godot.exe --path .",
            "cmd //c start \"\" /wait godot.exe --path .",
            "cmd //c '\"D:\\Godot\\godot.exe\" --path .'",
            "cmd //c \"D:\\Godot\\godot.exe\" --path .",
            "powershell -Command \"& 'D:\\Godot\\godot.exe' --path .\"",
            "powershell -c \"Start-Process godot -ArgumentList '--path','.'\"",
        ] {
            let refusal = told(command, Shell::Bash, true);
            assert_eq!(refusal.as_deref(), Some(GODOT), "{command}");
            assert_eq!(told(command, Shell::Bash, false), None, "{command}");
        }
        for command in [
            r#"& "D:\My Apps\Godot_v4.7.1-stable_win64.exe" --path ."#,
            r"& 'D:\Godot\Godot_v4.7.1-stable_win64_console.exe'",
            r"D:\Godot\godot.exe -e --path .",
            r"$g = 'D:\My Apps\godot.exe'; & $g --path . 2>&1 | Select-Object -Last 20",
            r"$godot = (Get-ChildItem D:\Apps\*.exe)[0].FullName; & $godot --path .",
            r"& $env:GODOT4 --path .",
            r"$g = 'godot.exe'; $a = @('--path', '.'); & $g @a",
            r"Start-Process -FilePath 'D:\Godot\godot.exe' -ArgumentList '--path', '.' -PassThru",
            r"Start-Process -Wait D:\Godot\godot.exe '--path .'",
            r"$g = 'D:\Godot\godot.exe'; $p = Start-Process $g -ArgumentList '--path .' -PassThru",
            r"Start-Process -ArgumentList '--path', '.' -FilePath godot",
            r"ii D:\Godot\godot.exe",
            r"cmd /c start godot --path .",
            r#"iex "godot --path .""#,
        ] {
            let refusal = told(command, Shell::PowerShell, true);
            assert_eq!(refusal.as_deref(), Some(GODOT), "{command}");
            assert_eq!(told(command, Shell::PowerShell, false), None, "{command}");
        }
    }

    #[test]
    fn godot_without_a_window_and_what_is_no_godot_go_on() {
        for command in [
            "godot --headless --path . --quit",
            "godot --path . --headless -s tests/run.gd -- --verbose",
            "godot --display-driver headless --path .",
            "\"$GODOT\" --version",
            "godot -h | head",
            "timeout 300 godot --path . --export-release Windows build/game.exe",
            "godot --export-debug Web a.html; godot --export-pack Web a.pck; godot --export-patch Web a.pck",
            "godot --import && godot --doctool docs && godot --path . --build-solutions --quit",
            "godot --check-only -s a.gd",
            "A='--headless --path .'; godot $A",
            "G='godot --headless'; $G --path .",
            "godot --path . \"$@\"",
            "godot() { /d/Godot/godot.exe --headless \"$@\"; }; godot --path . -s tests/run.gd",
            "function godot { /d/Godot/godot.exe --headless \"$@\"; }; godot --path .",
            "godot_headless --path .",
            "godot-tests unit",
            "ls -la /d/Apps/Godot_v4.7.1-stable_win64.exe",
            "cp /d/Apps/godot.exe /d/b/godot.exe && file /d/b/godot.exe",
            "which godot; command -v godot4",
            "echo godot --path .",
            "grep -rn 'godot --path .' docs",
            "git commit -m 'godot --path .'",
            "./godot-tests.sh --path .",
            "python tools/godot_run.py",
            "godotenv -f .env npm test",
            "/d/Godot/blender.exe a.blend",
            "$W_UNSET --path .",
            "explorer D:\\\\Godot",
            "start godot-notes.txt",
            "ssh vps godot --path .",
        ] {
            assert_eq!(told(command, Shell::Bash, true), None, "{command}");
        }
        for command in [
            r"& 'D:\Godot\godot.exe' --headless --path .",
            r"$g = 'D:\Godot\godot.exe'; & $g --headless --path .",
            r"$g = 'godot.exe'; $a = @('--headless', '--path', '.'); & $g @a",
            r"Start-Process godot -ArgumentList '--headless','--path','.' -Wait",
            r"Start-Process godot -ArgumentList '--headless --path .' -Wait",
            r"$a = '--path . --headless'; Start-Process godot $a",
            r"Start-Process godot -ArgumentList $W_UNSET",
            r"function godot { & 'D:\Godot\godot.exe' --headless @args }; godot --path .",
            r"Get-Item D:\Godot\godot.exe | Select-Object VersionInfo",
            r"Test-Path 'D:\Godot\godot.exe'",
            r"'D:\Godot\godot.exe', 'D:\b.exe' | ForEach-Object { Test-Path $_ }",
            r"$godot = 'D:\Godot\godot.exe'; $godot; $godot -replace 'a', 'b'",
            r"$paths = @{ godot = 'D:\Godot\godot.exe' }",
            r"Copy-Item D:\Godot\godot.exe D:\b",
            r"explorer D:\Apps\Godot",
            r"ii D:\Apps\Godot",
            r"Start-Process notepad D:\Godot\godot.exe",
        ] {
            assert_eq!(told(command, Shell::PowerShell, true), None, "{command}");
        }
    }
}
