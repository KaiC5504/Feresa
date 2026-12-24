//! A text file's encoding and line ends, which an edit leaves as they were.

use std::collections::HashMap;

/// A file with a zero byte this early is no text, as git itself decides.
const SNIFFED: usize = 8_000;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    /// What Windows programs wrote before Unicode; every byte is some letter.
    Windows1252,
}

/// What Windows-1252 has for the bytes 0x80 to 0x9F; the five it leaves open stand for themselves.
const WINDOWS_1252: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
    '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

#[derive(Debug)]
pub(super) struct Decoded {
    /// With the line ends of the file.
    pub(super) text: String,
    encoding: Encoding,
}

impl Decoded {
    /// `None` for a file that is not text.
    pub(super) fn of(bytes: &[u8]) -> Option<Self> {
        let wide = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
            let (pairs, odd) = rest.as_chunks::<2>();
            let units: Vec<u16> = pairs.iter().map(|pair| unit(*pair)).collect();
            odd.is_empty().then(|| String::from_utf16(&units).ok())?
        };
        let (text, encoding) = match bytes {
            [0xEF, 0xBB, 0xBF, rest @ ..] => {
                (str::from_utf8(rest).ok()?.to_owned(), Encoding::Utf8Bom)
            }
            [0xFF, 0xFE, rest @ ..] => (wide(rest, u16::from_le_bytes)?, Encoding::Utf16Le),
            [0xFE, 0xFF, rest @ ..] => (wide(rest, u16::from_be_bytes)?, Encoding::Utf16Be),
            _ if bytes[..bytes.len().min(SNIFFED)].contains(&0) => return None,
            _ => match str::from_utf8(bytes) {
                Ok(text) => (text.to_owned(), Encoding::Utf8),
                Err(_) if bytes.contains(&0) => return None,
                Err(_) => (
                    bytes.iter().map(|byte| letter(*byte)).collect(),
                    Encoding::Windows1252,
                ),
            },
        };
        Some(Self { text, encoding })
    }

    /// The bytes of the file with `text`, whose lines end with `\n`, in its place; or why the
    /// file cannot hold it.
    pub(super) fn with(&self, text: &str) -> Result<Vec<u8>, String> {
        let text = with_ends_of(&self.text, text);
        let wide = |mark: [u8; 2], unit: fn(u16) -> [u8; 2]| {
            mark.into_iter()
                .chain(text.encode_utf16().flat_map(unit))
                .collect()
        };
        Ok(match self.encoding {
            Encoding::Utf8 => text.into_bytes(),
            Encoding::Utf8Bom => [b"\xEF\xBB\xBF", text.as_bytes()].concat(),
            Encoding::Utf16Le => wide([0xFF, 0xFE], u16::to_le_bytes),
            Encoding::Utf16Be => wide([0xFE, 0xFF], u16::to_be_bytes),
            Encoding::Windows1252 => text
                .chars()
                .map(|letter| {
                    byte(letter).ok_or_else(|| {
                        format!("This file is in an old encoding (Windows-1252) that has no “{letter}”. Take it out to save.")
                    })
                })
                .collect::<Result<_, _>>()?,
        })
    }
}

fn letter(byte: u8) -> char {
    match byte {
        0x80..=0x9F => WINDOWS_1252[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}

fn byte(letter: char) -> Option<u8> {
    let special = WINDOWS_1252.iter().position(|known| *known == letter);
    match (special, u8::try_from(letter)) {
        (Some(at), _) => u8::try_from(0x80 + at).ok(),
        (None, Ok(0x80..=0x9F) | Err(_)) => None,
        (None, Ok(byte)) => Some(byte),
    }
}

/// The lines of `text`, each with what ends it: `\r\n`, `\n`, a lone `\r`, or nothing for the last.
fn lines(text: &str) -> Vec<(&str, &str)> {
    let mut lines = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(['\r', '\n']) {
        let end = if rest[at..].starts_with("\r\n") { 2 } else { 1 };
        lines.push((&rest[..at], &rest[at..at + end]));
        rest = &rest[at + end..];
    }
    lines.push((rest, ""));
    lines
}

/// `text` with every line end as `\n`.
pub(super) fn plain_ends(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Past this many pairs of lines to compare, those between the first and the last edit are not.
const MOST_COMPARED: usize = 4_000_000;

/// The lines `old` and `new` have in common, in order, each by its number in both.
fn common(old: &[&str], new: &[&str]) -> Vec<(usize, usize)> {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let most = old.len().min(new.len()) - head;
    let tail = old.iter().rev().zip(new.iter().rev()).take(most);
    let tail = tail.take_while(|(a, b)| a == b).count();
    let mut pairs: Vec<_> = (0..head).map(|at| (at, at)).collect();

    let (a, b) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);
    if a.len().saturating_mul(b.len()) <= MOST_COMPARED {
        let width = b.len() + 1;
        // How many lines are in common from line `i` of `a` and `j` of `b` on.
        let mut longest = vec![0_u32; (a.len() + 1) * width];
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                longest[i * width + j] = if a[i] == b[j] {
                    longest[(i + 1) * width + j + 1] + 1
                } else {
                    longest[(i + 1) * width + j].max(longest[i * width + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < a.len() && j < b.len() {
            if a[i] == b[j] {
                pairs.push((head + i, head + j));
                (i, j) = (i + 1, j + 1);
            } else if longest[(i + 1) * width + j] >= longest[i * width + j + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    pairs.extend((1..=tail).rev().map(|n| (old.len() - n, new.len() - n)));
    pairs
}

/// `new`, whose lines end with `\n`, with the line ends of `old`: a line that was there, or was
/// changed in place, keeps its own, and an added one gets what most lines of `old` have.
fn with_ends_of(old: &str, new: &str) -> String {
    let before = lines(old);
    let after: Vec<&str> = new.split('\n').collect();
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for (_, end) in before.iter().filter(|(_, end)| !end.is_empty()) {
        *counts.entry(end).or_default() += 1;
    }
    let usual = counts
        .into_iter()
        .max_by_key(|(end, count)| (*count, *end))
        .map_or("\n", |(end, _)| end);

    let mut ends = vec![usual; after.len()];
    if before
        .iter()
        .any(|(_, end)| !end.is_empty() && *end != usual)
    {
        let texts: Vec<&str> = before.iter().map(|(line, _)| *line).collect();
        let (mut i, mut j) = (0, 0);
        let last = (before.len(), after.len());
        for (to_i, to_j) in common(&texts, &after).into_iter().chain([last]) {
            if to_i - i == to_j - j {
                for (end, (_, own)) in ends[j..to_j].iter_mut().zip(&before[i..to_i]) {
                    *end = own;
                }
            }
            if let Some((_, own)) = before.get(to_i) {
                ends[to_j] = own;
            }
            (i, j) = (to_i + 1, to_j + 1);
        }
    }

    let mut out = String::with_capacity(new.len() + after.len());
    for (at, (line, end)) in after.iter().zip(ends).enumerate() {
        out.push_str(line);
        if at + 1 < after.len() {
            out.push_str(if end.is_empty() { usual } else { end });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edited(before: &[u8], change: impl FnOnce(String) -> String) -> Vec<u8> {
        let file = Decoded::of(before).unwrap();
        file.with(&change(plain_ends(&file.text))).unwrap()
    }

    #[test]
    fn a_save_keeps_the_encoding() {
        let wide = |mark: &[u8], unit: fn(u16) -> [u8; 2], text: &str| {
            [
                mark,
                &text.encode_utf16().flat_map(unit).collect::<Vec<_>>(),
            ]
            .concat()
        };
        for (before, after) in [
            (
                "é one\r\n".as_bytes().to_vec(),
                "é two\r\n".as_bytes().to_vec(),
            ),
            (b"\xEF\xBB\xBFone\n".to_vec(), b"\xEF\xBB\xBFtwo\n".to_vec()),
            (
                wide(b"\xFF\xFE", u16::to_le_bytes, "é one\r\n"),
                wide(b"\xFF\xFE", u16::to_le_bytes, "é two\r\n"),
            ),
            (
                wide(b"\xFE\xFF", u16::to_be_bytes, "one"),
                wide(b"\xFE\xFF", u16::to_be_bytes, "two"),
            ),
            (
                b"caf\xE9 \x93one\x94 \x81".to_vec(),
                b"caf\xE9 \x93two\x94 \x81".to_vec(),
            ),
        ] {
            assert_eq!(edited(&before, |text| text), before);
            assert_eq!(edited(&before, |text| text.replace("one", "two")), after);
        }
    }

    #[test]
    fn a_letter_the_encoding_lacks_is_refused() {
        let file = Decoded::of(b"caf\xE9").unwrap();
        assert!(file.with("café ✓").unwrap_err().contains('✓'));
        assert_eq!(file.with("café €").unwrap(), b"caf\xE9 \x80");
    }

    #[test]
    fn every_line_keeps_its_own_end() {
        let mixed = b"a\r\nb\nc\rd\r\ne";
        assert_eq!(edited(mixed, |text| text), mixed);
        let more = edited(mixed, |text| text.replace("c\n", "c\nnew\n"));
        assert_eq!(more, b"a\r\nb\nc\rnew\r\nd\r\ne");
        let two = edited(mixed, |text| {
            text.replace("a\n", "A\n").replace("d\n", "d\nD\n")
        });
        assert_eq!(two, b"A\r\nb\nc\rd\r\nD\r\ne");
        assert_eq!(edited(mixed, |text| text + "\n"), b"a\r\nb\nc\rd\r\ne\r\n");
        assert_eq!(edited(mixed, |_| String::new()), b"");
        assert_eq!(edited(b"a\r\na\r\n", |_| "a\n".into()), b"a\r\n");
        assert_eq!(edited(b"", |_| "a\nb".into()), b"a\nb");
    }

    #[test]
    fn what_is_not_text_is_not_opened_as_text() {
        assert!(Decoded::of(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR").is_none());
        assert!(Decoded::of(b"\xFF\xFEa").is_none());
    }
}
