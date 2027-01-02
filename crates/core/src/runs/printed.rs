//! What a command prints, as far as the windows show it: its last lines, and how far it says it is.

use std::collections::VecDeque;

use feresa_protocol::{ProgressUnit, TaskProgress};

const LINES: usize = 8;
const MAX_LINE: usize = 200;
/// The most bytes of a line that has not ended yet.
const MAX_OPEN: usize = 4096;

pub(crate) struct Printed {
    /// How many lines are kept.
    most: usize,
    /// The line each of stdout and stderr is in the middle of.
    open: [Vec<u8>; 2],
    lines: VecDeque<String>,
    /// The last line ended in a bare return, so the next one is written over it.
    over: bool,
    progress: Option<TaskProgress>,
    sets_aside: Option<&'static str>,
    aside: Vec<String>,
}

impl Default for Printed {
    fn default() -> Self {
        Printed::of(LINES)
    }
}

impl Printed {
    pub fn of(most: usize) -> Printed {
        Printed {
            most,
            open: Default::default(),
            lines: VecDeque::new(),
            over: false,
            progress: None,
            sets_aside: None,
            aside: Vec::new(),
        }
    }

    /// Lines that start with `prefix` are for Feresa: none counts as a line, and none is cut.
    pub fn setting_aside(mut self, prefix: &'static str) -> Printed {
        self.sets_aside = Some(prefix);
        self
    }

    /// Answers how many lines ended in it.
    pub fn add(&mut self, err: bool, data: &[u8]) -> usize {
        let mut ended = 0;
        for &byte in data {
            let open = &mut self.open[usize::from(err)];
            if byte != b'\n' && byte != b'\r' {
                if open.len() < MAX_OPEN {
                    open.push(byte);
                }
                continue;
            }
            let line = std::mem::take(open);
            let prefix = self.sets_aside.map(str::as_bytes);
            if let Some(rest) = prefix.and_then(|it| line.strip_prefix(it)) {
                self.aside.push(String::from_utf8_lossy(rest).into_owned());
                continue;
            }
            let line = plain(&line);
            if !line.is_empty() {
                self.line(line);
                ended += 1;
                self.over = byte == b'\r';
            } else if byte == b'\n' {
                self.over = false;
            }
        }
        ended
    }

    pub fn lines(&self) -> Vec<String> {
        self.lines.iter().cloned().collect()
    }

    /// The last `many`, in order.
    pub fn newest(&self, many: usize) -> impl Iterator<Item = &String> {
        self.lines.range(self.lines.len().saturating_sub(many)..)
    }

    /// Those that started with the prefix of `setting_aside`, without it.
    pub fn take_aside(&mut self) -> Vec<String> {
        std::mem::take(&mut self.aside)
    }

    pub fn progress(&self) -> Option<TaskProgress> {
        self.progress
    }

    fn line(&mut self, line: String) {
        self.count(&line);
        if std::mem::take(&mut self.over) {
            self.lines.pop_back();
        }
        if self.lines.len() == self.most {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }

    fn count(&mut self, line: &str) {
        // One count for each test program: how many programs follow is not known.
        let of_program = line
            .strip_prefix("running ")
            .and_then(|rest| rest.strip_suffix(" tests").or(rest.strip_suffix(" test")));
        if let Some(total) = of_program.and_then(|total| total.parse().ok()) {
            self.progress = (total > 0).then_some(TaskProgress {
                done: 0,
                total,
                unit: ProgressUnit::Tests,
            });
        } else if line.starts_with("test ") && line.contains(" ... ") {
            if let Some(tests) = &mut self.progress
                && tests.unit == ProgressUnit::Tests
            {
                tests.done = (tests.done + 1).min(tests.total);
            }
        } else if let Some(said) = said_outright(line) {
            self.progress = Some(said);
        }
    }
}

/// `[12/540]` and `[ 45%]` before a build step, `PASS [ 0.01s] ( 12/540)` of cargo-nextest.
fn said_outright(line: &str) -> Option<TaskProgress> {
    if let Some(rest) = line.strip_prefix('[') {
        let (count, _) = rest.split_once(']')?;
        if let Some(percent) = count.trim().strip_suffix('%') {
            let done = percent.parse().ok().filter(|done| *done <= 100)?;
            return Some(TaskProgress {
                done,
                total: 100,
                unit: ProgressUnit::Percent,
            });
        }
        return part_of(count, ProgressUnit::Steps);
    }
    let of_nextest = ["PASS [", "FAIL [", "SLOW [", "LEAK ["];
    if !of_nextest.iter().any(|start| line.starts_with(start)) {
        return None;
    }
    let (_, rest) = line.split_once('(')?;
    part_of(rest.split_once(')')?.0, ProgressUnit::Tests)
}

fn part_of(count: &str, unit: ProgressUnit) -> Option<TaskProgress> {
    let (done, total) = count.split_once('/')?;
    let done: u64 = done.trim().parse().ok()?;
    let total: u64 = total.trim().parse().ok()?;
    (total > 1 && done <= total).then_some(TaskProgress { done, total, unit })
}

/// Without the colours and cursor moves of a terminal, and no longer than is shown.
fn plain(line: &[u8]) -> String {
    let text = String::from_utf8_lossy(line);
    let mut chars = text.chars();
    let mut plain = String::new();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                Some('[') => {
                    chars.find(|c| ('@'..='~').contains(c));
                }
                Some(']') => {
                    chars.find(|c| *c == '\u{7}' || *c == '\\');
                }
                _ => {}
            },
            '\t' => plain.push(' '),
            c if c.is_control() => {}
            c => plain.push(c),
        }
    }
    plain.trim().chars().take(MAX_LINE).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn printed(text: &str) -> Printed {
        let mut printed = Printed::default();
        printed.add(false, text.as_bytes());
        printed
    }

    fn progress(text: &str) -> Option<(u64, u64, ProgressUnit)> {
        printed(text)
            .progress()
            .map(|it| (it.done, it.total, it.unit))
    }

    #[test]
    fn the_last_lines_are_kept_as_plain_text() {
        let many: String = (1..=20)
            .map(|n| format!("\u{1b}[32mline {n}\u{1b}[0m\r\n"))
            .collect();
        let lines = printed(&many).lines();
        assert_eq!(lines.len(), LINES);
        assert_eq!(lines.first().unwrap(), "line 13");
        assert_eq!(lines.last().unwrap(), "line 20");
        assert_eq!(printed("open").lines(), [""; 0]);
        assert_eq!(
            printed(&format!("{}\n", "x".repeat(9000))).lines()[0].len(),
            MAX_LINE
        );
    }

    #[test]
    fn a_line_written_over_is_replaced() {
        assert_eq!(
            printed("start\n10 of 20\r20 of 20\rdone\n").lines(),
            ["start", "done"]
        );
        let mut cut = Printed::default();
        cut.add(false, b"one\r");
        cut.add(false, b"\ntwo\n");
        assert_eq!(cut.lines(), ["one", "two"]);
    }

    #[test]
    fn a_line_in_pieces_is_not_mixed_with_the_other_output() {
        let mut both = Printed::default();
        both.add(false, b"half ");
        both.add(true, b"warning\n");
        both.add(false, "caf\u{e9}\n".as_bytes());
        assert_eq!(both.lines(), ["warning", "half caf\u{e9}"]);
    }

    #[test]
    fn only_what_the_command_counts_itself_is_progress() {
        use ProgressUnit::*;
        assert_eq!(
            progress("   Compiling feresa-core v0.1.0\nFinished in 3/4 of the time\n"),
            None
        );
        assert_eq!(progress("running 0 tests\n"), None);
        assert_eq!(
            progress("running 3 tests\ntest a ... ok\ntest b ... FAILED\n"),
            Some((2, 3, Tests))
        );
        assert_eq!(
            progress("running 1 test\ntest a ... ok\n\ntest result: ok. 1 passed\n"),
            Some((1, 1, Tests))
        );
        assert_eq!(
            progress("running 1 test\ntest a ... ok\nrunning 40 tests\n"),
            Some((0, 40, Tests))
        );
        assert_eq!(progress("[12/540] CC a.o\n"), Some((12, 540, Steps)));
        assert_eq!(progress("[ 45%] Building\n"), Some((45, 100, Percent)));
        assert_eq!(progress("[2026/12] log\n"), None);
        assert_eq!(
            progress("        PASS [   0.004s] (  7/540) core a_test\n"),
            Some((7, 540, Tests))
        );
    }
}
