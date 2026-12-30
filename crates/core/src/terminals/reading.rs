//! A terminal's output read as commands and what they said, for a phone. The marks of the shell's
//! hook say where a command starts and ends; what is between them goes through an emulator, so it
//! reads as it looks on the PC.

use std::collections::VecDeque;

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::{Dimensions, Row};
use alacritty_terminal::index::Line;
use alacritty_terminal::term::cell::Cell;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::Processor;
use feresa_phone_protocol::{
    Command, Cursor, MOST_COMMANDS, MOST_LINES, TermLine, TerminalPage, TerminalScreen,
};

use super::cells;
use super::hook::{self, MARK, Mark};

/// Rows kept above the screen. They are let go of here, where they are counted, so the emulator
/// has room for all that one `CHUNK` can add before it would drop any itself.
const ROWS_KEPT: usize = 1_000;
const ROWS_ROOM: usize = 4_000;
const CHUNK: usize = 2_000;
/// The longest mark that is waited for.
const MOST_MARK: usize = 256 << 10;
const MOST_COMMAND: usize = 20_000;
/// What the lines of one command, and of a whole page, may take of a frame.
const COMMAND_WEIGHT: usize = 512 << 10;
const PAGE_WEIGHT: usize = 1_500 << 10;

/// Sequences that wipe the screen. The emulator would lose count of its rows with some of them.
const WIPES: [(&str, Wipe); 5] = [
    ("\x1b[3J", Wipe::Kept),
    ("\x1b[2J", Wipe::Screen),
    ("\x1b[J", Wipe::Below),
    ("\x1b[0J", Wipe::Below),
    ("\x1bc", Wipe::All),
];

#[derive(Clone, Copy)]
enum Wipe {
    Kept,
    Screen,
    Below,
    All,
}

pub(super) struct Reading {
    term: Term<VoidListener>,
    parser: Processor,
    nonce: String,
    /// The start of a sequence whose end has not come yet.
    held: String,
    /// Rows let go of so far, so a row keeps its number while others scroll.
    gone: u64,
    ended: VecDeque<Command>,
    running: Option<Running>,
    folder: Option<String>,
    /// The shell has said where a command starts or can start.
    speaks: bool,
}

struct Running {
    command: Command,
    /// The row and column its output starts at.
    start: (u64, usize),
    /// Lines of it that were let go of.
    gone: u32,
    /// When the next prompt came, after which nothing more is its own.
    over: Option<i64>,
}

#[derive(PartialEq)]
struct Size(usize, usize);

impl Size {
    fn of((cols, rows): (u16, u16)) -> Size {
        Size(cols.clamp(2, 1_000).into(), rows.clamp(1, 500).into())
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.1
    }

    fn screen_lines(&self) -> usize {
        self.1
    }

    fn columns(&self) -> usize {
        self.0
    }
}

impl Reading {
    /// `size` is that of output from before the first mark that says it.
    pub fn new(nonce: String, size: (u16, u16)) -> Reading {
        let size = Size::of(size);
        let config = Config {
            scrolling_history: ROWS_ROOM,
            ..Config::default()
        };
        Reading {
            term: Term::new(config, &size, VoidListener),
            parser: Processor::new(),
            nonce,
            held: String::new(),
            gone: 0,
            ended: VecDeque::new(),
            running: None,
            folder: None,
            speaks: false,
        }
    }

    pub fn take(&mut self, output: &str) {
        #[cfg(test)]
        assert!(!output.contains(tests::BREAKS), "as a test wants it");
        let joined;
        let mut rest = output;
        if !self.held.is_empty() {
            self.held.push_str(output);
            joined = std::mem::take(&mut self.held);
            rest = &joined;
        }
        let mut from = 0;
        while let Some(at) = rest[from..].find('\x1b').map(|at| from + at) {
            let here = &rest[at..];
            if let Some(mark) = here.strip_prefix(MARK) {
                match hook::end_of(mark) {
                    Some((end, whole)) => {
                        self.feed(&rest[..at]);
                        if let Some(mark) = hook::read(&mark[..end], &self.nonce) {
                            self.mark(mark);
                        }
                        rest = &mark[whole..];
                        from = 0;
                        continue;
                    }
                    None if here.len() < MOST_MARK => {
                        self.feed(&rest[..at]);
                        self.held = here.to_owned();
                        return;
                    }
                    None => {}
                }
            }
            if let Some((text, wipe)) = WIPES.iter().find(|(text, _)| here.starts_with(text)) {
                self.feed(&rest[..at]);
                self.wipe(*wipe, text);
                rest = &here[text.len()..];
                from = 0;
                continue;
            }
            let mut known = WIPES.iter().map(|(text, _)| *text).chain([MARK]);
            if known.any(|known| known.starts_with(here)) {
                self.feed(&rest[..at]);
                self.held = here.to_owned();
                return;
            }
            from = at + 1;
        }
        self.feed(rest);
    }

    fn feed(&mut self, text: &str) {
        for chunk in text.as_bytes().chunks(CHUNK) {
            self.parser.advance(&mut self.term, chunk);
            self.let_go();
        }
    }

    fn mark(&mut self, mark: Mark) {
        // What a program draws in one go is held back until it is whole, which it now is.
        if self.parser.sync_bytes_count() > 0 {
            self.parser.stop_sync(&mut self.term);
            self.let_go();
        }
        self.speaks |= !matches!(mark, Mark::Ends { .. } | Mark::Size { .. });
        match mark {
            Mark::Prompt { ms } => {
                let end = self.cursor();
                if let Some(mut running) = self.running.take_if(|running| running.over.is_none()) {
                    self.read_lines(&mut running, Some(end));
                    running.over = Some(ms);
                    self.running = Some(running);
                }
            }
            Mark::Reads { ms, folder } => {
                self.finish(ms, None);
                self.folder = Some(folder);
            }
            Mark::Starts { ms, text } => {
                self.finish(ms, None);
                let before = self.ended.back().map_or(0, |command| command.number);
                self.running = Some(Running {
                    command: Command {
                        // The time it started, so it keeps its number when all is read again.
                        number: (before + 1).max(ms.max(0) as u64),
                        text: text.chars().take(MOST_COMMAND).collect(),
                        started_ms: ms,
                        ..Command::default()
                    },
                    start: self.cursor(),
                    gone: 0,
                    over: None,
                });
            }
            Mark::Ends { ms, code } => self.finish(ms, code),
            Mark::Size { cols, rows } => self.resize(&Size::of((cols, rows))),
        }
    }

    /// Wraps the lines anew, and finds the start of the running command's output again by how many
    /// lines are below it.
    fn resize(&mut self, size: &Size) {
        if *size == Size(self.term.columns(), self.term.screen_lines()) {
            return;
        }
        let resized = Size(size.0, size.1);
        if self.on_alt() {
            self.term.resize(resized);
            if let Some(running) = &mut self.running {
                // Its rows are out of reach: what the screen has afterwards is taken for its own.
                running.start = (u64::MAX, 0);
            }
            return;
        }
        let Some(mut running) = self.running.take() else {
            self.term.resize(resized);
            self.let_go();
            return;
        };
        self.find_start(&mut running);
        let (row, col) = running.start;
        let own = self.line_start(row);
        let within = (row - own) as usize * self.term.columns() + col;
        let below = (row + 1..=self.last_row())
            .filter(|&row| self.line_start(row) == row)
            .count();
        self.term.resize(resized);
        let mut start = self.line_start(self.last_row());
        for _ in 0..below {
            start = self.line_start(start.saturating_sub(1).max(self.gone));
        }
        let columns = self.term.columns();
        running.start = (start + (within / columns) as u64, within % columns);
        self.running = Some(running);
        self.let_go();
    }

    /// Something was drawn from the top since, over where the output began.
    fn find_start(&self, running: &mut Running) {
        if self.cursor().0 < running.start.0 {
            running.start = (self.top(), 0);
            running.gone = 0;
        } else if running.start.0 < self.gone {
            running.start = (self.gone, 0);
        }
    }

    /// The first row of the line that a row is of.
    fn line_start(&self, mut row: u64) -> u64 {
        let columns = self.term.columns();
        while row > self.gone && cells::wraps(self.row(row - 1), columns) {
            row -= 1;
        }
        row
    }

    /// The last row with anything on it, the cursor included.
    fn last_row(&self) -> u64 {
        let columns = self.term.columns();
        let rows = self.cursor().0 + 1..self.gone + self.term.total_lines() as u64;
        let last = rows
            .rev()
            .find(|&row| !cells::is_blank(self.row(row), columns, 0));
        last.unwrap_or(self.cursor().0)
    }

    fn finish(&mut self, ms: i64, code: Option<i32>) {
        let Some(mut running) = self.running.take() else {
            return;
        };
        if running.over.is_none() {
            // The prompt came unannounced: the command put another in place of the hook's.
            let row = self.line_start(self.cursor().0);
            self.read_lines(&mut running, Some((row, 0)));
        }
        let mut command = running.command;
        command.ended_ms = Some(running.over.unwrap_or(ms));
        command.exit_code = code;
        self.ended.push_back(command);
        if self.ended.len() > MOST_COMMANDS {
            self.ended.pop_front();
        }
    }

    fn wipe(&mut self, wipe: Wipe, text: &str) {
        // A full reset leaves the program's screen too.
        let on_alt = self.on_alt() && !matches!(wipe, Wipe::All);
        let from_top = self.term.grid().cursor.point.line == Line(0)
            && self.term.grid().cursor.point.column.0 == 0;
        match wipe {
            Wipe::Kept => {}
            Wipe::All => {
                self.gone += (self.term.history_size() + self.term.screen_lines()) as u64;
                self.feed(text);
            }
            Wipe::Screen | Wipe::Below => self.feed(text),
        }
        if on_alt || matches!(wipe, Wipe::Below) && !from_top {
            return;
        }
        let top = self.top();
        if let Some(running) = &mut self.running
            && running.over.is_none()
        {
            running.start = (top, 0);
            running.gone = 0;
        }
    }

    fn on_alt(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    fn top(&self) -> u64 {
        self.gone + self.term.history_size() as u64
    }

    /// The row and column it writes at next.
    fn cursor(&self) -> (u64, usize) {
        let point = self.term.grid().cursor.point;
        let row = self.gone + (self.term.history_size() as i32 + point.line.0) as u64;
        (row, point.column.0)
    }

    fn row(&self, number: u64) -> &Row<Cell> {
        let at = (number - self.gone) as i32 - self.term.history_size() as i32;
        &self.term.grid()[Line(at)]
    }

    fn let_go(&mut self) {
        let kept = self.term.history_size();
        if self.on_alt() || kept <= 2 * ROWS_KEPT {
            return;
        }
        let going = self.gone..self.gone + (kept - ROWS_KEPT) as u64;
        let columns = self.term.columns();
        let mut lines = 0;
        if let Some(running) = &self.running {
            let own = going.start.max(running.start.0)..going.end;
            lines = own
                .filter(|&row| !cells::wraps(self.row(row), columns))
                .count();
        }
        if let Some(running) = &mut self.running {
            running.gone += lines as u32;
            if running.start.0 < going.end {
                running.start = (going.end, 0);
            }
        }
        self.gone = going.end;
        let grid = self.term.grid_mut();
        grid.update_history(ROWS_KEPT);
        grid.update_history(ROWS_ROOM);
    }

    /// Reads what the command has said so far, up to `end` or the last row with anything on it.
    fn read_lines(&self, running: &mut Running, end: Option<(u64, usize)>) {
        if self.on_alt() {
            return;
        }
        self.find_start(running);
        let columns = self.term.columns();
        let all = self.gone + self.term.total_lines() as u64;
        let end = match end {
            Some((row, 0)) => row,
            Some((row, _)) => row + 1,
            None => all,
        };
        let (mut first, mut skip) = running.start;
        let mut end = end.clamp(first, all);
        // The console can send the end of the command's own line after its mark.
        if skip > 0 && end > first && cells::is_blank(self.row(first), columns, skip) {
            (first, skip) = (first + 1, 0);
        }
        while end > first && cells::is_blank(self.row(end - 1), columns, 0) {
            end -= 1;
        }
        let new_line = |row: &u64| *row == first || !cells::wraps(self.row(row - 1), columns);
        let starts: Vec<u64> = (first..end).filter(new_line).collect();

        let mut lines = VecDeque::new();
        let mut weight = 0;
        let mut line_end = end;
        for &start in starts.iter().rev().take(MOST_LINES) {
            let rows = (start..line_end).map(|row| self.row(row));
            let skip = if start == first { skip } else { 0 };
            let line = cells::line(rows, columns, skip);
            weight += cells::weight(&line);
            if weight > COMMAND_WEIGHT {
                break;
            }
            lines.push_front(line);
            line_end = start;
        }
        let command = &mut running.command;
        command.cut = running.gone + (starts.len() - lines.len()) as u32;
        command.lines = lines.into();
        if command.page.is_none() {
            // The line it still writes may name only the start of an address.
            let unfinished = usize::from(self.cursor().0 < end);
            let whole = command.lines.len().saturating_sub(unfinished);
            let mut lines = command.lines[..whole].iter();
            command.page = lines.find_map(|line| page_in(&cells::text(line)));
        }
    }

    /// All there is to show. `here` is a shell on this PC, which says where commands start.
    pub fn page(&mut self, terminal_id: &str, here: bool) -> TerminalPage {
        if let Some(mut running) = self.running.take() {
            if running.over.is_none() {
                self.read_lines(&mut running, None);
            }
            self.running = Some(running);
        }
        let plain = self.on_alt() || !self.speaks && !(here && self.is_blank());
        let mut left = PAGE_WEIGHT;
        let running = self.running.as_ref().map(|running| &running.command);
        let mut commands: Vec<Command> = running
            .into_iter()
            .chain(self.ended.iter().rev())
            .take(MOST_COMMANDS)
            .take_while(|command| {
                let lines = command.lines.iter().map(cells::weight).sum::<usize>();
                // Its text can be all characters that take six bytes.
                let weight = 300 + 6 * command.text.len() + lines;
                let fits = weight <= left;
                left = left.saturating_sub(weight);
                fits
            })
            .cloned()
            .collect();
        commands.reverse();
        TerminalPage {
            terminal_id: terminal_id.to_owned(),
            folder: self.folder.clone(),
            commands,
            screen: plain.then(|| self.screen()),
        }
    }

    fn is_blank(&self) -> bool {
        let rows = self.gone..self.gone + self.term.total_lines() as u64;
        let columns = self.term.columns();
        rows.into_iter()
            .all(|row| cells::is_blank(self.row(row), columns, 0))
    }

    fn screen(&self) -> TerminalScreen {
        let grid = self.term.grid();
        let (columns, rows) = (self.term.columns(), self.term.screen_lines());
        let mut lines: Vec<TermLine> = (0..rows as i32)
            .map(|row| cells::line([&grid[Line(row)]], columns, 0))
            .collect();
        if lines.iter().map(cells::weight).sum::<usize>() > PAGE_WEIGHT {
            lines = lines.iter().map(cells::plain).collect();
        }
        let point = grid.cursor.point;
        let shown = self.term.mode().contains(TermMode::SHOW_CURSOR);
        TerminalScreen {
            cols: columns as u32,
            rows: rows as u32,
            lines,
            cursor: shown.then_some(Cursor {
                col: point.column.0 as u32,
                row: point.line.0.max(0) as u32,
            }),
        }
    }
}

/// The first address of this PC in the text, as a browser on it takes it.
fn page_in(text: &str) -> Option<String> {
    text.match_indices("http").find_map(|(at, _)| {
        let address = &text[at..];
        let (scheme, rest) = address.split_once("://")?;
        if !["http", "https"].contains(&scheme) {
            return None;
        }
        let ends = |c: char| c.is_whitespace() || c.is_control() || "\"'`<>|\\^{}".contains(c);
        let rest = &rest[..rest.find(ends).unwrap_or(rest.len())];
        let hosts = ["localhost", "127.0.0.1", "[::1]", "0.0.0.0", "[::]"];
        let host = hosts.into_iter().find(|host| rest.starts_with(host))?;
        let after = &rest[host.len()..];
        let after = after.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '*']);
        if !(after.is_empty() || after.starts_with([':', '/', '?', '#'])) {
            return None;
        }
        // Where a server listens everywhere, this PC is one of the places.
        let host = match host {
            "0.0.0.0" | "[::]" => "localhost",
            host => host,
        };
        Some(format!("{scheme}://{host}{after}"))
    })
}

#[cfg(test)]
mod tests;
