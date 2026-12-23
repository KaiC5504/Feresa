//! Commands that end every program of a name, whoever started it.

use super::reader::Reader;
use crate::commands::{Command, Shell, program};

const BY_NAME: &str = "Feresa stopped this: it ends every program it finds by name, those of other sessions and of the owner too. Use list_programs and stop_program for what this session started. For one Feresa does not follow, name its process id.";

const KILLS: [&str; 5] = ["kill", "stop-process", "spps", "taskkill", "tskill"];

impl Reader<'_> {
    pub(super) fn stops_by_name(&self, commands: &[Command], at: usize) -> Option<String> {
        let command = &commands[at];
        let words = self.without_prefix(&command.words);
        let (first, rest) = words.split_first()?;
        let name = program(first);
        let lower: Vec<String> = rest.iter().map(|w| w.text.to_lowercase()).collect();
        let has = |option: &str| {
            let is = |word: &String| word.trim_start_matches(['/', '-']) == option;
            lower
                .iter()
                .any(|word| word.starts_with(['/', '-']) && is(word))
        };
        let powershell = self.shell == Shell::PowerShell;
        let direct = match name.as_str() {
            "pkill" | "killall" => !has("l") && !has("list"),
            "taskkill" => has("im") || has("fi"),
            "tskill" => lower
                .first()
                .is_some_and(|word| word.parse::<u32>().is_err()),
            "stop-process" | "spps" => named(&lower),
            "kill" if powershell => named(&lower),
            "wmic" => {
                let says = |text: &str| lower.iter().any(|word| word.contains(text));
                says("process") && says("name") && (says("delete") || says("terminate"))
            }
            _ => false,
        };
        // As in `kill $(pgrep node)` and `(Get-Process node).Kill()`.
        let line = command.words.iter().map(|w| w.text.to_lowercase());
        let line = line.collect::<Vec<_>>().join(" ");
        let kills = KILLS.contains(&name.as_str());
        let ends = kills || line.contains(".kill") || line.contains("terminate");
        let within = ends && (kills && has_search(&line) || searches(line.trim_start_matches('(')));
        let mut before = commands[..at]
            .iter()
            .filter(|it| it.pipeline == command.pipeline);
        let fed = ends
            && before.any(|it| {
                let words = it.words.iter().map(|w| w.text.to_lowercase());
                searches(&words.collect::<Vec<_>>().join(" "))
            });
        (direct || within || fed).then(|| BY_NAME.to_owned())
    }
}

/// PowerShell takes an option by any beginning of its name.
fn named(words: &[String]) -> bool {
    let is_name = |word: &String| {
        word.strip_prefix('-')
            .is_some_and(|option| !option.is_empty() && "name".starts_with(option))
            || word.starts_with("-processn")
    };
    words.iter().any(is_name) || has_search(&words.join(" "))
}

/// Whether a search for programs is written inside brackets.
fn has_search(line: &str) -> bool {
    line.match_indices(['(', '`'])
        .any(|(at, _)| searches(line[at + 1..].trim_start()))
}

/// Whether the line starts with a search for programs by something else than their id.
fn searches(line: &str) -> bool {
    let mut words = line.split(|c: char| c.is_whitespace() || matches!(c, ')' | '`' | '|'));
    let first = words.next().unwrap_or_default();
    let first = first.rsplit(['/', '\\']).next().unwrap_or_default();
    match first.trim_end_matches(".exe") {
        "pgrep" | "pidof" | "tasklist" | "ps" | "gps" | "get-process" => {
            !words.any(|word| matches!(word, "-id" | "-p" | "--pid"))
        }
        "get-ciminstance" | "gcim" | "get-wmiobject" | "gwmi" => {
            line.contains("win32_process") && !line.contains("processid")
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::split;
    use crate::guard::Protected;

    fn refused(line: &str, shell: Shell) -> bool {
        let protected = Protected::default();
        let mut reader = Reader::new(shell, "Q:/x", &protected);
        reader.read(&split(line, shell)).as_deref() == Some(BY_NAME)
    }

    #[test]
    fn stopping_by_name_is_refused_however_it_is_written() {
        for line in [
            "taskkill /IM node.exe /F",
            "taskkill //F //IM node.exe",
            "cmd //c 'taskkill /im node.exe'",
            "taskkill /FI 'IMAGENAME eq node.exe'",
            "pkill -f vite",
            "sleep 1; killall node || true",
            "kill -9 $(pgrep node)",
            "kill `pidof node`",
            "pgrep -f vite | xargs kill -9",
            "ps aux | grep vite | awk '{print $2}' | xargs -r kill",
            "powershell -Command \"Stop-Process -Name node\"",
            "wmic process where \"name='node.exe'\" delete",
        ] {
            assert!(refused(line, Shell::Bash), "{line}");
        }
        for line in [
            "Stop-Process -Name node -Force",
            "Stop-Process -n node",
            "kill -Name node",
            "Get-Process node | Stop-Process -Force",
            "Get-Process | Where-Object { $_.Name -like 'node*' } | Stop-Process",
            "Get-Process node | ForEach-Object { $_.Kill() }",
            "(Get-Process node).Kill()",
            "Stop-Process -InputObject (Get-Process node)",
            "Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -match 'vite' } | ForEach-Object { Stop-Process -Id $_.ProcessId }",
        ] {
            assert!(refused(line, Shell::PowerShell), "{line}");
        }
    }

    #[test]
    fn stopping_by_id_and_looking_are_not() {
        for line in [
            "taskkill /PID 4711 /T /F",
            "taskkill //F //PID 4711",
            "kill -9 4711",
            "kill %1; kill $!",
            "kill $(cat server.pid)",
            "pgrep node",
            "ps aux | grep node",
            "tasklist | grep node",
            "echo 'taskkill /IM node.exe'",
            "git commit -m 'pkill node'",
        ] {
            assert!(!refused(line, Shell::Bash), "{line}");
        }
        for line in [
            "Stop-Process -Id 4711 -Force",
            "Stop-Process 4711 -NoNewWindow",
            "Get-Process -Id 4711 | Stop-Process",
            "Get-Process node | Select-Object Id",
            "Stop-Process -Id $server.Id",
        ] {
            assert!(!refused(line, Shell::PowerShell), "{line}");
        }
    }
}
