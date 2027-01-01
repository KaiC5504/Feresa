//! How a shell here says where a command starts and ends: `ESC ] 133 ; <mark> BEL`, which every
//! terminal skips. The marks are the usual ones with more in them: `A` before the prompt, `B` with
//! the folder before it reads a command, `C` with the command as it starts, and `D` with its exit
//! code. Feresa itself adds `S` where the console gets another size, as what a console sends only
//! reads right at its size. Each has the terminal's own word in it, so what a program prints is never taken for one.

use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_protocol::TerminalId;
use sha2::{Digest, Sha256};

use crate::moves::wire::hex;

pub(super) const MARK: &str = "\x1b]133;";
pub(super) const MARK_END: char = '\x07';
const POWERSHELL: &str = include_str!("hook.ps1");
/// Windows PowerShell can come without the module that keeps the history.
const KEEP_NO_HISTORY: &str = "try { Set-PSReadLineOption -HistorySaveStyle SaveNothing } catch {}";

#[derive(Debug, PartialEq)]
pub(super) enum Mark {
    Prompt {
        ms: i64,
    },
    Reads {
        ms: i64,
        folder: String,
    },
    Starts {
        ms: i64,
        text: String,
    },
    /// The code is absent when nobody knows it.
    Ends {
        ms: i64,
        code: Option<i32>,
    },
    Size {
        cols: u16,
        rows: u16,
    },
}

/// The same for every shell of a terminal, so marks in its kept output still count after a restart.
pub(super) fn nonce(id: &TerminalId) -> String {
    let digest = Sha256::digest(format!("feresa terminal marks {}", id.0));
    hex(&digest[..12])
}

/// What the shell runs before anything else, or `None` for one this has no words for. With `file`
/// that is what it runs next. Without `keeps_history` what is typed there does not come up in the
/// owner's other shells.
pub(super) fn script(
    shell: &str,
    nonce: &str,
    file: Option<&Path>,
    keeps_history: bool,
) -> Option<String> {
    let name = Path::new(shell).file_stem()?.to_str()?;
    if !["pwsh", "powershell"].contains(&name.to_ascii_lowercase().as_str()) {
        return None;
    }
    let first = file
        .and_then(Path::file_name)
        .map_or(String::new(), |name| {
            BASE64.encode(format!(".\\{}", name.to_string_lossy()))
        });
    let hook = format!("{} '{nonce}' '{first}'", POWERSHELL.trim_end());
    Some(match keeps_history {
        true => hook,
        false => format!("{KEEP_NO_HISTORY}\n{hook}"),
    })
}

/// The marks for a command that ended with its shell.
pub(super) fn ended(nonce: &str, code: i32, ms: i64) -> String {
    format!("{MARK}A;{nonce};{ms};{MARK_END}{MARK}D;{code};{nonce};{ms};{MARK_END}")
}

pub(super) fn size(nonce: &str, (cols, rows): (u16, u16)) -> String {
    format!("{MARK}S;{nonce};{cols};{rows}{MARK_END}")
}

/// Reads what is between `MARK` and its end.
pub(super) fn read(mark: &str, nonce: &str) -> Option<Mark> {
    let mut fields = mark.split(';');
    let kind = fields.next()?;
    let code = match kind {
        "D" => Some(fields.next()?.parse().ok()),
        _ => None,
    };
    if fields.next()? != nonce {
        return None;
    }
    if kind == "S" {
        let mut number = || fields.next()?.parse().ok();
        return Some(Mark::Size {
            cols: number()?,
            rows: number()?,
        });
    }
    let ms = fields.next()?.parse().ok()?;
    let mut text = || {
        let bytes = BASE64.decode(fields.next()?).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    };
    Some(match kind {
        "A" => Mark::Prompt { ms },
        "B" => Mark::Reads {
            ms,
            folder: text()?,
        },
        "C" => Mark::Starts { ms, text: text()? },
        "D" => Mark::Ends { ms, code: code? },
        _ => return None,
    })
}

/// How much of what follows `MARK` is the mark, and with its end; `None` when the end has not come.
/// Another shell's marks may end in `ESC \\`, and any other `ESC` cuts one short.
pub(super) fn end_of(rest: &str) -> Option<(usize, usize)> {
    let end = rest.find([MARK_END, '\x1b', '\x18', '\x1a'])?;
    let after = &rest[end..];
    match after {
        "\x1b" => None,
        _ if after.starts_with("\x1b\\") => Some((end, end + 2)),
        _ if after.starts_with('\x1b') => Some((end, end)),
        _ => Some((end, end + 1)),
    }
}

/// The marks of `output` that still count after it: the console's size, and the start of a command
/// that has not ended.
pub(super) fn still_count(output: &str, nonce: &str) -> String {
    let own = |at: usize| {
        let rest = &output[at + MARK.len()..];
        let (end, whole) = end_of(rest)?;
        let mark = read(&rest[..end], nonce)?;
        Some((mark, &output[at..at + MARK.len() + whole]))
    };
    let marks = || output.rmatch_indices(MARK).filter_map(|(at, _)| own(at));
    let is_size = |mark: &Mark| matches!(mark, Mark::Size { .. });
    let size = marks().find(|(mark, _)| is_size(mark));
    let last = marks().find(|(mark, _)| !is_size(mark));
    let runs = last.filter(|(mark, _)| matches!(mark, Mark::Starts { .. }));
    let text = |found: Option<(Mark, &str)>| found.map_or(String::new(), |(_, text)| text.into());
    text(size) + &text(runs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_of_the_owners_keeps_its_history() {
        let script = |keeps| script("pwsh.exe", "word", None, keeps).unwrap();
        assert!(!script(true).contains("HistorySaveStyle"));
        assert!(script(false).ends_with(&script(true)));
        assert!(script(false).starts_with(KEEP_NO_HISTORY));
    }

    #[test]
    fn only_marks_with_the_terminals_own_word_count() {
        let text = "echo 'a;b' |\n  sort # é中";
        let mark = format!("C;word;12;{}", BASE64.encode(text));
        let starts = Mark::Starts {
            ms: 12,
            text: text.into(),
        };
        assert_eq!(read(&mark, "word"), Some(starts));
        assert_eq!(read(&mark, "other"), None);
        assert_eq!(read("C", "word"), None);
        assert_eq!(read("D;0", "word"), None);
        let ended = ended("word", -1, 5);
        let last = ended.split(MARK).last().unwrap();
        let inside = last.trim_end_matches(MARK_END);
        let ends = Mark::Ends {
            ms: 5,
            code: Some(-1),
        };
        assert_eq!(read(inside, "word"), Some(ends));
    }
}
