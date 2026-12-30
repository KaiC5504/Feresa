use serde::{Deserialize, Serialize};

/// The most lines of one command's output the PC keeps for the phone.
pub const MOST_LINES: usize = 500;
/// The most commands of one terminal.
pub const MOST_COMMANDS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct TerminalTab {
    pub id: String,
    pub title: String,
    /// The SSH host it is on; absent is the PC itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Its shell has ended.
    #[serde(default)]
    pub ended: bool,
}

/// One terminal, as commands and what they said, or as its plain screen.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
#[serde(default)]
pub struct TerminalPage {
    pub terminal_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// Oldest first.
    pub commands: Vec<Command>,
    /// Present while a program fills the screen, and always for a shell that does not say where a
    /// command starts and ends. It is shown in place of the commands.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen: Option<TerminalScreen>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
#[serde(default)]
pub struct Command {
    /// Counts up within its terminal.
    pub number: u64,
    pub text: String,
    pub started_ms: i64,
    /// Absent while it runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<i64>,
    /// Absent too when the shell did not say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// How many of its first lines are left out.
    pub cut: u32,
    /// As the program wrote them, not as they wrapped on the PC.
    pub lines: Vec<TermLine>,
    /// A page of this PC it said it serves.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct TermLine {
    #[serde(default)]
    pub runs: Vec<TermRun>,
}

/// Text in one look. Swapped colours are swapped already, and the PC's palette is applied.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
#[serde(default)]
pub struct TermRun {
    pub text: String,
    /// `0xRRGGBB`; absent is the terminal's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub behind: Option<u32>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub bold: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub dim: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub underline: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct TerminalScreen {
    pub cols: u32,
    pub rows: u32,
    /// `rows` of them, without the blanks at their ends.
    pub lines: Vec<TermLine>,
    /// Absent while the program hides it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<Cursor>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Cursor {
    pub col: u32,
    pub row: u32,
}

impl TerminalPage {
    /// Puts `commands` in place of every one after `after`, or of all.
    pub fn take_commands(&mut self, after: Option<u64>, commands: Vec<Command>) {
        self.commands
            .retain(|have| after.is_some_and(|after| have.number <= after));
        self.commands.extend(commands);
        let over = self.commands.len().saturating_sub(MOST_COMMANDS);
        self.commands.drain(..over);
    }

    /// Puts `lines` in place of every line of a command from its line `from` on, counted with those
    /// left out. `false` when the command is not here or lacks the lines before.
    #[must_use]
    pub fn take_lines(&mut self, number: u64, from: u32, lines: Vec<TermLine>) -> bool {
        let command = self
            .commands
            .iter_mut()
            .rev()
            .find(|it| it.number == number);
        let Some(command) = command else {
            return false;
        };
        let Some(keep) = from.checked_sub(command.cut) else {
            return false;
        };
        if keep as usize > command.lines.len() {
            return false;
        }
        command.lines.truncate(keep as usize);
        command.lines.extend(lines);
        let over = command.lines.len().saturating_sub(MOST_LINES);
        command.lines.drain(..over);
        command.cut += over as u32;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: impl ToString) -> TermLine {
        let run = TermRun {
            text: text.to_string(),
            ..TermRun::default()
        };
        TermLine { runs: vec![run] }
    }

    #[test]
    fn lines_replace_those_from_where_they_start_and_the_oldest_go() {
        let mut page = TerminalPage::default();
        page.take_commands(
            None,
            vec![Command {
                number: 4,
                lines: vec![line("one"), line("50 %")],
                ..Command::default()
            }],
        );
        assert!(page.take_lines(4, 1, vec![line("100 %"), line("done")]));
        assert_eq!(
            page.commands[0].lines,
            [line("one"), line("100 %"), line("done")]
        );
        assert!(!page.take_lines(4, 5, vec![line("a gap")]));
        assert!(!page.take_lines(3, 0, vec![line("no such command")]));

        let many = (0..MOST_LINES).map(line).collect();
        assert!(page.take_lines(4, 3, many));
        let command = &page.commands[0];
        assert_eq!((command.cut, command.lines.len()), (3, MOST_LINES));
        assert!(!page.take_lines(4, 2, vec![line("left out by now")]));
        assert!(page.take_lines(4, 4, vec![line("last")]));
        assert_eq!(page.commands[0].lines, [line(0), line("last")]);
    }
}
