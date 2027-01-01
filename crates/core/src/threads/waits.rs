//! Holds a command that can wait for a minute or more, as the owner's messages go unread until it
//! ends. What it can wait is worked out from its text: what a script does goes unseen.

use std::collections::HashMap;

use feresa_agents::driver::HookAsk;

use crate::commands::{Command, Shell, Word, given_to_shell, is_shell, program, split};

const LONG: f64 = 60.0;
const LONG_WAIT: &str = "Feresa held this command; nothing is wrong with it. It can wait for a minute or more, and until it ends the owner's messages go unread. If it waits for something you run in the background, leave it out: you are told when that ends. Else make this call again with run_in_background and a description, and go on with other work or end your turn; you are told when it ends. Or limit the wait to less than a minute.";

/// What to hold a command with that would keep the chat busy with waiting. Nobody writes to a
/// subagent, so one may wait.
pub(super) fn too_long(ask: &HookAsk) -> Option<String> {
    let limited = ask.input["timeout"]
        .as_f64()
        .is_some_and(|ms| ms < LONG * 1000.0);
    let runs_on = ask.input["run_in_background"] == true || ask.tool == "Monitor";
    if ask.agent_id.is_some() || runs_on || limited {
        return None;
    }
    let line = ask.input["command"].as_str()?;
    (seconds(line, Shell::of(&ask.tool)) >= LONG).then(|| LONG_WAIT.to_owned())
}

/// The longest a line can wait, infinite for one that waits until something happens.
fn seconds(line: &str, shell: Shell) -> f64 {
    Line::new(line, shell, HashMap::new()).seconds()
}

pub(super) struct Line {
    pub(super) text: String,
    pub(super) shell: Shell,
    pub(super) commands: Vec<Command>,
    /// What each variable is first set to.
    variables: HashMap<String, String>,
}

/// What a loop ends after at the latest.
#[derive(Clone, Copy)]
enum Limit {
    Rounds(f64),
    Seconds(f64),
}

/// A command of Bash, or a word of its grammar in front of one.
struct Step<'a> {
    /// Empty for a command.
    key: &'a str,
    words: &'a [Word],
    apart: Option<usize>,
    /// What it is given to read.
    input: &'a str,
    /// The `((…))` in it or right before it.
    sums: Vec<&'a str>,
}

pub(super) const KEYS: [&str; 14] = [
    "while", "until", "for", "do", "done", "if", "then", "elif", "else", "fi", "{", "}", "!",
    "time",
];
const LOOPS: [&str; 6] = ["while", "for", "foreach", "foreach-object", "%", "do"];
/// They run the program that follows them and its options.
const WRAPPERS: [&str; 7] = ["timeout", "nohup", "env", "exec", "command", "nice", "sudo"];
const COMPARES: [&str; 6] = ["-lt", "-le", "-gt", "-ge", "-eq", "-ne"];
/// The options of `ssh` without a value of their own.
const SSH_FLAGS: &str = "46AaCfGgKkMNnqsTtVvXxYy";

fn ends_after(once: f64, limit: Option<Limit>) -> f64 {
    match limit {
        _ if once == 0.0 => 0.0,
        None => f64::INFINITY,
        Some(Limit::Rounds(rounds)) => once * rounds.max(1.0),
        Some(Limit::Seconds(seconds)) => seconds.max(once),
    }
}

/// The flags in one option of `ssh`, without one that takes a value.
pub(super) fn ssh_flags(option: &str) -> &str {
    let flags = option.strip_prefix('-').unwrap_or_default();
    let end = flags.find(|flag| !SSH_FLAGS.contains(flag));
    &flags[..end.unwrap_or(flags.len())]
}

/// The host and what follows it.
pub(super) fn after_ssh_options<'a, 'b>(texts: &'b [&'a str]) -> &'b [&'a str] {
    let mut rest = texts;
    while let Some(option) = rest.first().filter(|it| it.starts_with('-')) {
        let valued = ssh_flags(option).len() + 2 == option.len();
        rest = rest.get(if valued { 2 } else { 1 }..).unwrap_or_default();
    }
    rest
}

/// `5`, `0.5s`, `10m`.
fn duration(text: &str) -> Option<f64> {
    if matches!(text, "infinity" | "inf") {
        return Some(f64::INFINITY);
    }
    let digits = text.trim_end_matches(['s', 'm', 'h', 'd']);
    let unit = match &text[digits.len()..] {
        "" | "s" => 1.0,
        "m" => 60.0,
        "h" => 3600.0,
        "d" => 86400.0,
        _ => return None,
    };
    let plain = digits.starts_with(|c: char| c.is_ascii_digit() || c == '.');
    let number: f64 = digits.parse().ok().filter(|_| plain)?;
    Some(number * unit)
}

fn is_name(text: &str) -> bool {
    !text.is_empty()
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !text.starts_with(|c: char| c.is_ascii_digit())
}

/// The variable a text is about: `$i`, `"${i}"`, `$((++i))`.
fn name_in(text: &str) -> &str {
    text.trim_matches(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
}

/// The names and numbers in a text.
fn parts(text: &str) -> impl DoubleEndedIterator<Item = &str> {
    let parts = text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'));
    parts.filter(|part| !part.is_empty())
}

/// How many `1..30` and `{1..30}` are.
fn range(text: &str) -> Option<f64> {
    let (from, to) = text.split_once("..")?;
    let start = from.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let end = to.find(|c: char| !c.is_ascii_digit()).unwrap_or(to.len());
    let (from, to): (f64, f64) = (from[start..].parse().ok()?, to[..end].parse().ok()?);
    Some((to - from).abs() + 1.0)
}

/// A sum of Bash that compares, as `[` would be given it.
fn compared(sum: &str) -> Option<Vec<String>> {
    let at = sum.find(['<', '>', '='].as_slice());
    let mut from = at?;
    loop {
        let rest = &sum[from..];
        let sign = ["<=", ">=", "==", "<", ">"]
            .iter()
            .find(|it| rest.starts_with(**it));
        if let Some(sign) = sign {
            let left = sum[..from].rsplit([';', '&', '|']).next()?;
            let right = rest[sign.len()..].split([';', '&', '|']).next()?;
            return Some(vec![left.into(), "-lt".into(), right.into()]);
        }
        from += 1 + sum[from + 1..].find(['<', '>', '='].as_slice())?;
    }
}

fn texts(words: &[Word]) -> Vec<String> {
    words.iter().map(|word| word.text.clone()).collect()
}

/// What steps compare and run, each `((…))` like a command of its own.
fn asked(steps: &[Step]) -> Vec<Vec<String>> {
    let of = |step: &Step| {
        let sums: Vec<_> = step.sums.iter().filter_map(|sum| compared(sum)).collect();
        sums.into_iter().chain([texts(step.words)])
    };
    steps.iter().flat_map(of).collect()
}

impl Line {
    pub(super) fn new(
        text: impl Into<String>,
        shell: Shell,
        mut variables: HashMap<String, String>,
    ) -> Line {
        let text = text.into();
        let commands = split(&text, shell);
        for command in &commands {
            let words = &command.words;
            if shell == Shell::PowerShell {
                let set: Vec<&str> = words.iter().map(|word| word.text.as_str()).collect();
                if let Some((name, value)) = set.join(" ").split_once('=')
                    && let Some(name) = name.trim().strip_prefix('$')
                    && is_name(name)
                {
                    variables.entry(name.into()).or_insert(value.into());
                }
                continue;
            }
            for word in words {
                match word.text.split_once('=') {
                    Some((name, value)) if is_name(name) && !word.quoted => {
                        variables.entry(name.into()).or_insert(value.into());
                    }
                    _ if KEYS.contains(&word.text.as_str()) => {}
                    _ if matches!(word.text.as_str(), "export" | "local" | "declare") => {}
                    _ => break,
                }
            }
        }
        Line {
            text,
            shell,
            commands,
            variables,
        }
    }

    fn seconds(&self) -> f64 {
        match self.shell {
            Shell::PowerShell => self.powershell(&self.commands),
            Shell::Bash => self.bash(),
        }
    }

    fn value<'b>(&'b self, text: &'b str) -> &'b str {
        let value = self.variables.get(name_in(text));
        value.map_or(text, String::as_str)
    }

    fn number(&self, text: &str) -> Option<f64> {
        let value = self.value(text);
        let unit = match value.to_lowercase() {
            it if it.contains("addminutes") => 60.0,
            it if it.contains("addhours") => 3600.0,
            _ => 1.0,
        };
        let known = |part: &str| {
            let set = self
                .variables
                .get(part)
                .map(|value| parts(value).next_back());
            part.parse::<u32>().ok().or_else(|| set??.parse().ok())
        };
        // The last one, as in `$((SECONDS + 50))`.
        let number = parts(value).rev().find_map(known)?;
        Some(f64::from(number) * unit)
    }

    fn bash(&self) -> f64 {
        let mut steps: Vec<Step> = Vec::new();
        for command in &self.commands {
            let mut words = &command.words[..];
            let first = steps.len();
            // Which step each `((…))` goes with is known by the words before it.
            let sums_at = |at: usize| -> Vec<&str> {
                let sums = command.sums.iter().filter(|(before, _)| *before == at);
                sums.map(|(_, sum)| sum.as_str()).collect()
            };
            while let Some(word) = words.first()
                && let Some(key) = KEYS.iter().find(|key| !word.quoted && **key == word.text)
            {
                let sums = sums_at(command.words.len() - words.len() + 1);
                let lists = *key == "for" && sums.is_empty();
                steps.push(Step {
                    key,
                    words: if lists { words } else { &[] },
                    apart: command.apart,
                    input: "",
                    sums,
                });
                words = if lists { &[] } else { &words[1..] };
            }
            if !words.is_empty() {
                steps.push(Step {
                    key: "",
                    words,
                    apart: command.apart,
                    input: &command.input,
                    sums: Vec::new(),
                });
            }
            if let Some(step) = steps.get_mut(first) {
                step.sums.splice(0..0, sums_at(0));
            }
        }
        let mut apart = Vec::new();
        while let Some(group) = steps.iter().find_map(|step| step.apart) {
            let range = sent_off(&steps, group);
            for step in &mut steps {
                step.apart = step.apart.filter(|it| *it != group);
            }
            apart.push(steps.drain(range).collect::<Vec<_>>());
        }
        let here = self.list(&steps, &mut 0, "");
        let waits = |step: &Step| step.words.first().is_some_and(|word| word.text == "wait");
        if !steps.iter().any(waits) {
            return here;
        }
        let there = apart.iter().map(|steps| self.list(steps, &mut 0, ""));
        there.fold(here, f64::max)
    }

    /// Goes on from `at` to behind the word `end`.
    fn list(&self, steps: &[Step], at: &mut usize, end: &str) -> f64 {
        let mut total = 0.0;
        while let Some(step) = steps.get(*at) {
            *at += 1;
            total += match step.key {
                "" => self.run(step.words, step.input),
                key if key == end => return total,
                "for" => {
                    self.list(steps, at, "do");
                    let once = self.list(steps, at, "done");
                    ends_after(once, self.items(step))
                }
                "while" | "until" => {
                    let start = *at;
                    let asking = self.list(steps, at, "do");
                    let middle = *at;
                    let once = asking + self.list(steps, at, "done");
                    let asks = asked(&steps[start - 1..middle]);
                    let does = asked(&steps[middle..*at]);
                    ends_after(once, self.limit(&asks, &does))
                }
                _ => 0.0,
            };
        }
        total
    }

    /// How often a `for` of Bash goes round. One whose list cannot be read counts as once.
    fn items(&self, step: &Step) -> Option<Limit> {
        if let Some(sum) = step.sums.last() {
            let endless = sum.replace(' ', "").contains(";;");
            let limit = compared(sum).and_then(|it| self.limit_in(&[it]));
            return (!endless).then_some(limit.unwrap_or(Limit::Rounds(1.0)));
        }
        let texts = step.words.iter().skip(3).map(|it| it.text.as_str());
        let of = |text: &str| range(text).or_else(|| self.sequence(text)).unwrap_or(1.0);
        Some(Limit::Rounds(texts.map(of).sum()))
    }

    /// How many numbers `$(seq 1 30)` gives.
    fn sequence(&self, text: &str) -> Option<f64> {
        let given = text.strip_prefix("$(seq ")?.strip_suffix(')')?;
        let is_option = |it: &&str| it.starts_with('-') && self.number(it).is_none();
        let given = given.split_whitespace().filter(|it| !is_option(it));
        let given = given.map(|it| self.number(it));
        match given.collect::<Option<Vec<f64>>>()?[..] {
            [to] => Some(to),
            [from, to] => Some(to - from + 1.0),
            [from, step, to] if step > 0.0 => Some(((to - from).abs() / step).floor() + 1.0),
            _ => None,
        }
    }

    /// When a loop ends that goes by what it asks, or by a `break` in what it does.
    fn limit(&self, asks: &[Vec<String>], does: &[Vec<String>]) -> Option<Limit> {
        let leaves = |texts: &Vec<String>| {
            let name = texts.first().map(|text| text.to_lowercase());
            name.is_some_and(|name| ["break", "exit", "return"].contains(&name.as_str()))
        };
        let reads = |texts: &Vec<String>| {
            let mut texts = texts.iter().skip_while(|text| text.contains('='));
            texts.next().is_some_and(|text| text == "read")
        };
        // It ends with what it is given to read.
        if asks.iter().any(reads) {
            return Some(Limit::Rounds(1.0));
        }
        let leaves = does.iter().any(leaves);
        let in_body = || leaves.then(|| self.limit_in(does)).flatten();
        self.limit_in(asks).or_else(in_body)
    }

    /// The limit in a comparison with a clock or with something the loop counts.
    fn limit_in(&self, commands: &[Vec<String>]) -> Option<Limit> {
        let mut before = String::new();
        for texts in commands {
            for (at, text) in texts.iter().enumerate() {
                if !COMPARES.contains(&text.to_lowercase().as_str()) {
                    continue;
                }
                let left = at.checked_sub(1).map_or(&before, |at| &texts[at]);
                let Some(right) = texts.get(at + 1) else {
                    continue;
                };
                let Some(most) = self.number(right) else {
                    continue;
                };
                if self.is_clock(left) || self.is_clock(right) {
                    // `end - SECONDS > 0` says nothing of how long it is.
                    return (most > 0.0).then_some(Limit::Seconds(most));
                }
                if self.counts(left) {
                    let start = self.number(left).unwrap_or(0.0);
                    return Some(Limit::Rounds(most.max(start)));
                }
            }
            before = texts.join(" ");
        }
        None
    }

    fn is_clock(&self, text: &str) -> bool {
        const CLOCKS: [&str; 7] = [
            "seconds",
            "totalseconds",
            "date",
            "elapsed",
            "addseconds",
            "addminutes",
            "addhours",
        ];
        let text = format!("{text} {}", self.value(text)).to_lowercase();
        parts(&text).any(|part| CLOCKS.contains(&part))
    }

    /// Whether the line changes this variable step by step.
    fn counts(&self, text: &str) -> bool {
        let name = name_in(text);
        let again = format!(" = ${name} ");
        let changes = ["++", "--", "+=", "-=", "=$((", " += ", " -= ", &again];
        let in_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
        is_name(name)
            && self.text.match_indices(name).any(|(at, _)| {
                let (before, after) = (&self.text[..at], &self.text[at + name.len()..]);
                !before.ends_with(in_name)
                    && !after.starts_with(in_name)
                    && (before.ends_with("++")
                        || before.ends_with("--")
                        || changes.iter().any(|change| after.starts_with(change)))
            })
    }

    fn powershell(&self, commands: &[Command]) -> f64 {
        let mut total = 0.0;
        let mut at = 0;
        while let Some(command) = commands.get(at) {
            let name = command.words[0].text.to_lowercase();
            let is_loop = !command.words[0].quoted && LOOPS.contains(&name.as_str());
            let Some((asks, does)) = is_loop.then(|| parts_of(commands, at)).flatten() else {
                total += self.run(&command.words, &command.input);
                at += 1;
                continue;
            };
            let words = |range: &std::ops::Range<usize>| -> Vec<Vec<String>> {
                commands[range.clone()]
                    .iter()
                    .map(|it| texts(&it.words))
                    .collect()
            };
            let (asked, done) = (words(&asks), words(&does));
            let once =
                self.powershell(&commands[asks.clone()]) + self.powershell(&commands[does.clone()]);
            let limit = match name.as_str() {
                "while" | "do" => self.limit(&asked, &done),
                "for" if asks.is_empty() => None,
                "for" => self.limit_in(&asked).or(Some(Limit::Rounds(1.0))),
                _ => {
                    let given = commands[..at]
                        .iter()
                        .filter(|it| it.pipeline == command.pipeline);
                    let given = given.flat_map(|it| &it.words).map(|word| &word.text);
                    let mut listed = asked.iter().flatten().chain(given);
                    let rounds = listed.find_map(|text| range(text));
                    Some(Limit::Rounds(rounds.unwrap_or(1.0)))
                }
            };
            total += ends_after(once, limit);
            at = asks.end.max(does.end);
        }
        total
    }

    /// How long one program waits.
    fn run(&self, words: &[Word], input: &str) -> f64 {
        let (words, most) = self.unwrapped(words);
        self.waits(words, input).min(most)
    }

    /// The program that `nohup`, `timeout` and the like run, and how long it may take.
    pub(super) fn unwrapped<'w>(&self, mut words: &'w [Word]) -> (&'w [Word], f64) {
        let mut most = f64::INFINITY;
        let mut wrapped = false;
        while let Some(first) = words.first() {
            let name = program(first);
            let sets = first
                .text
                .split_once('=')
                .is_some_and(|(name, _)| is_name(name));
            words = if name == "timeout" && self.shell == Shell::Bash {
                let valued = ["-k", "-s", "--signal", "--kill-after"];
                let mut rest = &words[1..];
                while let Some(option) = rest.first().filter(|it| it.text.starts_with('-')) {
                    let own = 1 + usize::from(valued.contains(&option.text.as_str()));
                    rest = rest.get(own..).unwrap_or_default();
                }
                let limit = rest.first().and_then(|it| duration(self.value(&it.text)));
                // 0 is no limit.
                let limit = limit.filter(|limit| *limit > 0.0);
                most = most.min(limit.unwrap_or(f64::INFINITY));
                rest.get(1..).unwrap_or_default()
            } else if sets
                || WRAPPERS.contains(&name.as_str())
                || wrapped && (first.text.starts_with('-') || duration(&first.text).is_some())
            {
                &words[1..]
            } else {
                break;
            };
            wrapped |= !sets;
        }
        (words, most)
    }

    /// The lines that a shell, `ssh` or another device is given to run.
    pub(super) fn handed(&self, words: &[Word], input: &str) -> Vec<Line> {
        let Some(first) = words.first() else {
            return Vec::new();
        };
        let texts: Vec<&str> = words[1..].iter().map(|it| it.text.as_str()).collect();
        let lines = match program(first).as_str() {
            "ssh" => {
                let rest = after_ssh_options(&texts);
                let line = rest.get(1..).unwrap_or_default().join(" ");
                let given = line.is_empty() || line.split(' ').next().is_some_and(is_shell);
                let given = given.then(|| input.to_owned());
                let lines = [Some(line), given].into_iter().flatten();
                lines.map(|line| (line, Shell::Bash)).collect()
            }
            // `feresa-core on <device> -- <line>`
            "feresa-core" => {
                let at = texts.iter().position(|it| *it == "--");
                at.map(|at| (texts[at + 1..].join(" "), Shell::Bash))
                    .into_iter()
                    .collect()
            }
            _ => given_to_shell(words).into_iter().collect::<Vec<_>>(),
        };
        let lines = lines.into_iter();
        lines
            .map(|(line, shell)| Line::new(line, shell, self.variables.clone()))
            .collect()
    }

    fn waits(&self, words: &[Word], input: &str) -> f64 {
        let Some((first, rest)) = words.split_first() else {
            return 0.0;
        };
        let name = program(first);
        let texts: Vec<&str> = rest.iter().map(|it| it.text.as_str()).collect();
        match name.as_str() {
            "start-sleep" | "sleep" if self.shell == Shell::PowerShell => {
                let in_ms = texts.iter().any(|it| it.to_lowercase().starts_with("-m"));
                let given = texts.iter().find(|it| !it.starts_with('-'));
                let number = given.and_then(|it| duration(self.value(it).trim()));
                number.unwrap_or(1.0) / if in_ms { 1000.0 } else { 1.0 }
            }
            "sleep" => {
                let given = texts.iter().map(|it| duration(self.value(it)));
                given.map(|it| it.unwrap_or(1.0)).sum()
            }
            "gh" => {
                let watches = texts.windows(2).any(|two| two == ["run", "watch"])
                    || texts.windows(2).any(|two| two == ["pr", "checks"])
                        && texts.contains(&"--watch");
                if watches { f64::INFINITY } else { 0.0 }
            }
            _ => {
                let lines = self.handed(words, input);
                lines.iter().map(Line::seconds).sum()
            }
        }
    }
}

/// The steps a `&` sends off. It marks only the end of a loop, which goes with it.
fn sent_off(steps: &[Step], group: usize) -> std::ops::Range<usize> {
    let of_group = |step: &Step| step.apart == Some(group);
    let mut start = steps.iter().position(of_group).unwrap_or(0);
    let end = steps.iter().rposition(of_group).map_or(0, |last| last + 1);
    while start + 1 < end && ["do", "then", "else", "{"].contains(&steps[start].key) {
        start += 1;
    }
    let opened = |key: &str| match key {
        "while" | "until" | "for" | "if" | "{" => 1,
        "done" | "fi" | "}" => -1,
        _ => 0,
    };
    let mut open: i32 = steps[start..end].iter().map(|step| opened(step.key)).sum();
    while open < 0 && start > 0 {
        start -= 1;
        open += opened(steps[start].key);
    }
    start..end
}

type Parts = (std::ops::Range<usize>, std::ops::Range<usize>);

/// What a loop of PowerShell asks and does, or `None` for the `while` at the end of a `do`.
pub(super) fn parts_of(commands: &[Command], at: usize) -> Option<Parts> {
    let (depth, within) = (commands[at].blocks.len(), commands[at].within.len());
    let same = |from: usize, id: fn(&Command) -> &Vec<usize>, level: usize| {
        let from = from.min(commands.len());
        let first = commands.get(from).and_then(|it| id(it).get(level));
        let same = |it: &&Command| first.is_some() && id(it).get(level) == first;
        from..from + commands[from..].iter().take_while(same).count()
    };
    let asks = |from| same(from, |it| &it.within, within);
    let does = |from| same(from, |it| &it.blocks, depth);
    let name = commands[at].words[0].text.to_lowercase();
    let (asks, does) = match name.as_str() {
        "do" => {
            let does = does(at + 1);
            (asks(does.end + 1), does)
        }
        "%" | "foreach-object" => (at + 1..at + 1, does(at + 1)),
        _ => {
            let asks = asks(at + 1);
            let does = does(asks.end);
            (asks, does)
        }
    };
    (!does.is_empty()).then_some((asks, does))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bash(line: &str) -> f64 {
        seconds(line, Shell::Bash)
    }

    fn powershell(line: &str) -> f64 {
        seconds(line, Shell::PowerShell)
    }

    #[test]
    fn sleeps_add_up() {
        for (line, waits) in [
            ("sleep 90; tail -3 log", 90.0),
            ("cd a && sleep 40 && b; sleep 0.5m", 70.0),
            ("sleep 1m 5s", 65.0),
            ("sleep infinity", f64::INFINITY),
            ("D=75; ls; sleep $D", 75.0),
            ("if a; then sleep 70; fi", 70.0),
            ("nohup nice -n 5 sleep 70", 70.0),
            ("bash -c 'sleep 80; ls'", 80.0),
            ("ssh -o ConnectTimeout=5 -p 22 mac 'sleep 80'", 80.0),
            ("D:/a/feresa-core.exe on KAIC -- 'sleep 80; ls'", 80.0),
            ("powershell -Command \"Start-Sleep 80\"", 80.0),
        ] {
            assert_eq!(bash(line), waits, "{line}");
        }
        for (line, waits) in [
            ("Start-Sleep 90; ls", 90.0),
            ("Start-Sleep -Seconds 40; sleep 30", 70.0),
            ("Start-Sleep -Milliseconds 500", 0.5),
            ("if (Test-Path a) { Start-Sleep -s 70 }", 70.0),
            ("pwsh -c 'Start-Sleep 80'", 80.0),
        ] {
            assert_eq!(powershell(line), waits, "{line}");
        }
    }

    #[test]
    fn a_loop_waits_as_often_as_it_goes_round() {
        for (line, waits) in [
            (
                "for i in $(seq 1 20); do grep -q x f && break; sleep 5; done; cat f",
                100.0,
            ),
            ("N=30; for i in $(seq $N); do sleep 2; done", 60.0),
            ("for i in $(seq 0 5 60); do sleep 1; done", 13.0),
            (
                "for i in {1..12}; do\n  curl -s x && break\n  sleep 5\ndone",
                60.0,
            ),
            ("for ((i=0; i<30; i++)); do sleep 3; done", 90.0),
            ("for ((;;)); do sleep 3; done", f64::INFINITY),
            (
                "for f in a b c; do for i in 1 2; do sleep 10; done; done",
                60.0,
            ),
            ("for f in *.md; do sleep 1; done", 1.0),
            (
                "i=0; while ! a && [ $i -lt 3 ]; do sleep 2; i=$((i+1)); done",
                6.0,
            ),
            (
                "until grep -q x f || [ $((++n)) -gt 110 ]; do sleep 5; done",
                550.0,
            ),
            (
                "while true; do n=$((n+1)); [ $n -ge 40 ] && break; sleep 2; done",
                80.0,
            ),
            (
                "while true; do if (( i++ > 5 )); then break; fi; sleep 2; done",
                10.0,
            ),
            ("while read -r f; do sleep 2; done < list", 2.0),
            ("until curl -s x || (( ++n > 20 )); do sleep 2; done", 40.0),
            (
                "while true; do a && break; ((n++ >= 20)) && break; sleep 1; done",
                20.0,
            ),
            ("while ((k++ < 30)) do sleep 3; done", 90.0),
            ("for ((i=0; i<30; i++)) do sleep 3; done", 90.0),
            ("for i in $(seq -w 10 -1 1); do sleep 3; done", 30.0),
        ] {
            assert_eq!(bash(line), waits, "{line}");
        }
        for (line, waits) in [
            (
                "foreach ($i in 1..30) { if (a) { break }; Start-Sleep 2 }; ls",
                60.0,
            ),
            (
                "1..12 | ForEach-Object { (gci).Count; Start-Sleep 5 }",
                60.0,
            ),
            (
                "for ($i = 0; $i -lt 20; $i++) { Start-Sleep -Milliseconds 500 }",
                10.0,
            ),
            (
                "$i = 0; while (-not (Test-Path a) -and $i -lt 40) { sleep 2; $i++ }",
                80.0,
            ),
            (
                "$i = 0; do { sleep 2; $i++ } while ($i -lt 4); sleep 1",
                9.0,
            ),
        ] {
            assert_eq!(powershell(line), waits, "{line}");
        }
    }

    #[test]
    fn a_loop_without_a_limit_never_ends() {
        for line in [
            "until curl -s localhost:80; do sleep 1; done",
            "while sleep 5; do date; done",
            "while true; do sleep 1; done | head",
            // What it compares is nothing it counts.
            "until [ $(grep -c x f) -ge 2 ]; do sleep 5; done",
            "until [ $(grep -c updated f) -ge 2 ]; do sleep 5; done",
            "while true; do c=$(gh run list --commit $S); [ $c -ge 3 ] && break; sleep 5; done",
            "ssh mac 'bash -s' <<'EOF'\nuntil test -f a; do sleep 5; done\nEOF",
            "gh run watch 5 --exit-status",
            "cd a && gh pr checks 12 --watch",
        ] {
            assert_eq!(bash(line), f64::INFINITY, "{line}");
        }
        for line in [
            "while ($true) { gci; Start-Sleep 5 }",
            "do { Start-Sleep 5 } until (Test-Path a)",
            "gh run watch 5",
        ] {
            assert_eq!(powershell(line), f64::INFINITY, "{line}");
        }
    }

    #[test]
    fn a_wait_ends_with_its_time() {
        for (line, waits) in [
            ("timeout 50 bash -c 'until a; do sleep 2; done'", 50.0),
            ("timeout -k 5 5m gh run watch 1", 300.0),
            ("timeout 0 sleep 70", 70.0),
            (
                "T=50; end=$((SECONDS+T)); while [ $SECONDS -lt $end ]; do sleep 2; done",
                50.0,
            ),
            ("while [ $SECONDS -lt 40 ]; do sleep 2; done", 40.0),
            (
                "end=$((SECONDS+540)); while [ $SECONDS -lt $end ]; do sleep 2; done",
                540.0,
            ),
            (
                "t=$(($(date +%s) + 45)); until a || [ $(date +%s) -gt $t ]; do sleep 1; done",
                45.0,
            ),
        ] {
            assert_eq!(bash(line), waits, "{line}");
        }
        for (line, waits) in [
            (
                "$end = (Get-Date).AddMinutes(5); while ((Get-Date) -lt $end) { sleep 5 }",
                300.0,
            ),
            (
                "while ($sw.Elapsed.TotalSeconds -lt 40) { Start-Sleep 5 }",
                40.0,
            ),
        ] {
            assert_eq!(powershell(line), waits, "{line}");
        }
    }

    #[test]
    fn what_the_shell_sends_off_holds_nothing_up_until_it_is_waited_for() {
        for (line, waits) in [
            ("sleep 90 & ls", 0.0),
            ("(sleep 100; kill $P) & run", 0.0),
            ("while true; do sleep 5; done & run", 0.0),
            ("cd a; for i in 1 2; do sleep 50 & done; ls", 0.0),
            ("(sleep 100; kill $P) & run & wait $R", 100.0),
            ("sleep 40 & sleep 40 & wait", 40.0),
        ] {
            assert_eq!(bash(line), waits, "{line}");
        }
    }

    #[test]
    fn a_mere_mention_is_no_wait() {
        for line in [
            "echo sleep 100",
            "grep -rn 'while true; do sleep 60; done' src",
            "git commit -m \"sleep 90; gh run watch\"",
            "cat > a.sh <<'EOF'\nwhile true; do sleep 60; done\nEOF",
            "gh pr checks 12",
            "gh run list # gh run watch",
        ] {
            assert_eq!(bash(line), 0.0, "{line}");
        }
        for line in [
            "Set-Content a.ps1 @'\nwhile ($true) { Start-Sleep 60 }\n'@",
            "Select-String 'Start-Sleep 90' a.ps1",
        ] {
            assert_eq!(powershell(line), 0.0, "{line}");
        }
    }
}
