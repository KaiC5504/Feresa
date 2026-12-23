//! Commands that end every program of a name, whoever started it.

use super::reader::Reader;
use crate::commands::{Command, Shell, program};

const BY_NAME: &str = "Feresa stopped this: it ends every program it finds by name, those of other sessions and of the owner too. Use list_programs and stop_program for what this session started. For one Feresa does not follow, name its process id.";

/// How a program is ended from its object, as in `$_.Kill()`.
const ENDS: [&str; 3] = [".kill", ".terminate", "-methodname terminate"];

/// Picks one of the programs a search found by its id.
const BY_ID: [&str; 2] = ["id -eq ", "id -in "];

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
            "pkill" | "killall" => !["l", "list", "p", "parent"].iter().any(|it| has(it)),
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
        let line = text(command);
        let kills = KILLS.contains(&name.as_str());
        let ends = kills || ENDS.iter().any(|it| has_call(&line, it));
        let within = ends && (kills && has_search(&line) || searches(line.trim_start_matches('(')));
        let found = found_by_name(&commands[..at]);
        let uses = |line: &str| found.iter().any(|name| has_variable(line, name));
        let before = commands[..at]
            .iter()
            .filter(|it| it.pipeline == command.pipeline);
        let before: Vec<_> = before.map(text).collect();
        let by_id = before
            .iter()
            .any(|it| BY_ID.iter().any(|id| it.contains(id)));
        let fed = !by_id && before.iter().any(|it| searches(it) || uses(it));
        let fed = ends && (fed || uses(&line));
        (direct || within || fed).then(|| BY_NAME.to_owned())
    }
}

fn text(command: &Command) -> String {
    let words = command.words.iter().map(|w| w.text.to_lowercase());
    words.collect::<Vec<_>>().join(" ")
}

/// The variables the commands fill with what a search for programs found.
fn found_by_name(commands: &[Command]) -> Vec<String> {
    let mut found = Vec::new();
    for (at, command) in commands.iter().enumerate() {
        let line = text(command);
        let words: Vec<&str> = line.split_whitespace().collect();
        let after = |mark: &str| line.split_once(mark).map(|(_, rest)| rest.trim_start());
        let search = |value: Option<&str>| {
            value.is_some_and(|it| searches(it.trim_start_matches('(')) || has_search(it))
        };
        match words[..] {
            ["for" | "foreach", name, "in", ..] | [name, "in", ..] if search(after(" in ")) => {
                found.push(name.to_owned())
            }
            [name, "=", ..] if search(after("=")) => found.push(name.to_owned()),
            [first, ..] if first.contains('=') && search(after("=")) => {
                found.extend(first.split('=').next().map(str::to_owned));
            }
            _ => {}
        }
        if let Some(read) = words.iter().position(|word| *word == "read") {
            let mut before = commands[..at].iter();
            if before.any(|it| it.pipeline == command.pipeline && searches(&text(it))) {
                let names = words[read + 1..].iter().filter(|it| !it.starts_with('-'));
                found.extend(names.map(|it| (*it).to_owned()));
            }
        }
    }
    found
}

fn has_variable(line: &str, name: &str) -> bool {
    let name = name.trim_start_matches('$');
    line.match_indices('$').any(|(at, _)| {
        let rest = line[at + 1..].trim_start_matches('{');
        let after = rest.strip_prefix(name);
        after.is_some_and(|it| !it.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
    })
}

fn has_call(line: &str, name: &str) -> bool {
    let mut after = line
        .match_indices(name)
        .map(|(at, _)| &line[at + name.len()..]);
    after.any(|it| !it.starts_with(char::is_alphanumeric))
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
            !words.any(|word| matches!(word, "-id" | "-p" | "--pid" | "-pid" | "--ppid"))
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
            "for pid in $(ps aux | grep vite | awk '{print $2}'); do kill -9 $pid; done",
            "pids=$(pgrep node); kill $pids",
            "pgrep node | while read -r pid; do kill \"$pid\"; done",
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
            "$p = Get-Process node; $p | Stop-Process",
            "$p = Get-Process node; Stop-Process -Id $p.Id",
            "foreach ($p in Get-Process node) { Stop-Process -Id $p.Id }",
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
            "tasklist | grep terminate",
            "pkill -P 4711",
            "ps --ppid 4711 -o pid= | xargs kill",
            "npm run dev & pid=$!; sleep 5; kill $pid",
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
            "Get-Process | Where-Object Id -eq 4711 | Stop-Process",
            "$p = Start-Process node -PassThru; Stop-Process -Id $p.Id",
            "Stop-Process -Id $server.Id",
        ] {
            assert!(!refused(line, Shell::PowerShell), "{line}");
        }
    }
}
