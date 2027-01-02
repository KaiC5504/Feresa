//! Splits a script into its statements.

use std::collections::HashMap;

use super::super::{
    Frame, Item, MAX_NESTED, Open, Segment, Sub, Word, close, flatten, fold, is_invisible,
};
use super::Language;

/// Python's words that start a block, which may go on in the same line.
const BLOCKS: [&str; 11] = [
    "with", "for", "if", "elif", "else", "while", "try", "except", "finally", "async", "def",
];

pub(super) fn lex(code: &str, language: Language) -> Vec<Segment> {
    let chars: Vec<char> = code
        .replace("\r\n", "\n")
        .chars()
        .filter(|&c| !is_invisible(c))
        .collect();
    let is_js = language == Language::Js;
    let is_python = language == Language::Python;
    let has_shell_quotes = matches!(language, Language::Ruby | Language::Perl | Language::Php);
    let joins_with_dot = matches!(language, Language::Perl | Language::Php);
    let mut stack = vec![Frame::default()];
    let mut texts = Texts {
        language,
        ends: HashMap::new(),
    };
    // The last sign that is not blank, which tells a pattern from a division.
    let mut last = '\n';
    let mut square = 0_usize;
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        let next = chars.get(at + 1).copied().unwrap_or('\n');
        let before = if at == 0 { '\n' } else { chars[at - 1] };
        let is_deep = stack.len() >= MAX_NESTED;
        let top = stack.len() - 1;
        let frame = &mut stack[top];
        at += 1;
        let is_after_value =
            last.is_alphanumeric() || matches!(last, '_' | '$' | ')' | ']' | '\'' | '"' | '`');
        let is_joined = last == '+';
        if !c.is_whitespace() {
            last = c;
        }
        match c {
            // Ruby and Perl have a `#` in names and patterns too.
            '#' if is_python || (!is_js && before.is_whitespace()) => at = line_end(&chars, at),
            '/' if (is_js || language == Language::Php) && next == '/' && before != '\\' => {
                at = line_end(&chars, at);
            }
            '/' if (is_js || language == Language::Php) && next == '*' => {
                let mut pairs = chars[at + 1..].windows(2);
                let length = pairs.position(|pair| pair == ['*', '/']);
                at = length.map_or(chars.len(), |length| at + length + 3);
            }
            '/' if is_js && (!is_after_value || follows_return(frame)) => {
                frame.end_word();
                at = texts
                    .find('/', at, || pattern_end(&chars, at))
                    .unwrap_or(at);
            }
            '`' if has_shell_quotes => match texts.read(&chars, at - 1, false) {
                Some((text, end)) => {
                    run_text(frame, &text, language);
                    at = end;
                }
                None => frame.end_word(),
            },
            '%' | 'q' if next == 'x' && !before.is_alphanumeric() && has_shell_quotes => {
                match command_quote(&chars, at + 1) {
                    Some((text, end)) => {
                        run_text(frame, &text, language);
                        at = end;
                    }
                    None if c == 'q' => frame.word().push(c),
                    None => frame.end_word(),
                }
            }
            '\'' | '"' => at = literal(&chars, at - 1, frame, &mut texts),
            '`' if is_js => at = literal(&chars, at - 1, frame, &mut texts),
            '\\' if next == '\n' => at += 1,
            '\n' => {
                at += chars[at..].iter().take_while(|c| c.is_whitespace()).count();
                let goes_on = is_js && chars.get(at) == Some(&'.');
                let waits = frame.now.sets.is_some() && frame.now.items.is_empty();
                let is_open = match frame.open {
                    Some(Open::Round) => true,
                    Some(_) => is_python,
                    None => is_python && square > 0,
                };
                if goes_on || is_open || is_joined || (waits && frame.word.is_none()) {
                    frame.end_word();
                    frame.after_sub = is_joined;
                } else {
                    frame.end_segment(false, false);
                    square = 0;
                }
            }
            ';' => frame.end_segment(false, false),
            '(' | '{' if !is_deep => {
                frame.end_word();
                let open = if c == '(' { Open::Round } else { Open::Brace };
                stack.push(Frame::within(open, false));
            }
            ')' | '}' => close(&mut stack, c),
            '[' if chars[at..].starts_with(&[':', ':', '-', '1', ']']) => {
                "[::-1]".chars().for_each(|c| frame.word().push(c));
                at += 5;
            }
            '[' | ']' => {
                frame.end_word();
                frame.after_sub = false;
                square = if c == '[' {
                    square + 1
                } else {
                    square.saturating_sub(1)
                };
            }
            '=' if is_js && next == '>' => {
                at += 1;
                arrow(frame);
            }
            '=' if matches!(before, '+' | '.') && next != '=' => assign(frame, language, true),
            '=' if !matches!(next, '=' | '>') && !"=!<>+-*/%|&^:".contains(before) => {
                assign(frame, language, false);
            }
            '=' if matches!(before, '=' | '!') => {
                frame.end_word();
                frame.after_sub = false;
                if let Some(Item::Word(word)) = frame.now.items.last_mut() {
                    word.compared = true;
                }
                frame.compares = true;
            }
            ':' if is_python || is_js => {
                frame.end_word();
                if let Some(end) = annotation(&chars, at, frame) {
                    at = end;
                } else if is_python && frame.open.is_none() && square == 0 && starts_block(frame) {
                    frame.end_segment(false, false);
                }
            }
            '+' => {
                frame.end_word();
                frame.after_sub = true;
            }
            '.' if joins_with_dot && (before.is_whitespace() || "\"'$)`".contains(before)) => {
                frame.end_word();
                frame.after_sub = true;
            }
            c if c.is_alphanumeric() || matches!(c, '_' | '.' | '$' | '@') => frame.word().push(c),
            c => {
                frame.end_word();
                if !c.is_whitespace() {
                    frame.after_sub = false;
                }
            }
        }
    }
    while stack.len() > 1 {
        fold(&mut stack);
    }
    let mut frame = stack.pop().unwrap_or_default();
    frame.end_segment(false, false);
    frame.done
}

/// `x: str =` as `x =`: where the `=` is.
fn annotation(chars: &[char], at: usize, frame: &Frame) -> Option<usize> {
    let name = match frame.now.items.as_slice() {
        [Item::Word(name)] => name,
        [Item::Word(keyword), Item::Word(name)] if is_declaring(&keyword.text) => name,
        _ => return None,
    };
    if name.quoted || BLOCKS.contains(&name.text.as_str()) {
        return None;
    }
    let is_type = |c: &&char| c.is_alphanumeric() || "_.[]<>, |".contains(**c);
    let end = at + chars[at..].iter().take_while(is_type).count();
    (chars.get(end) == Some(&'=') && !matches!(chars.get(end + 1), Some('=' | '>'))).then_some(end)
}

fn starts_block(frame: &Frame) -> bool {
    matches!(frame.now.items.first(),
        Some(Item::Word(word)) if !word.quoted && BLOCKS.contains(&word.text.as_str()))
}

fn is_declaring(word: &str) -> bool {
    matches!(
        word,
        "const" | "let" | "var" | "my" | "our" | "local" | "static"
    )
}

/// `(a, b) =>` starts what a function does, as a statement of its own.
fn arrow(frame: &mut Frame) {
    frame.end_word();
    if frame.open != Some(Open::Round) {
        return;
    }
    let given = frame.now.items.pop();
    frame.end_segment(false, false);
    let mut words = Vec::new();
    flatten(given.as_slice(), &mut words);
    frame.now.takes = words.iter().map(|word| word.text.clone()).collect();
}

/// Text in backticks, which Ruby, Perl and PHP give to a shell.
fn run_text(frame: &mut Frame, text: &str, language: Language) {
    let mut word = Word {
        quoted: true,
        ..Word::default()
    };
    let shown = filled(text, language, '`', false);
    shown.text.chars().for_each(|c| word.push(c));
    word.filled = shown.is_filled || text.contains('$');
    let mut system = Word::default();
    "system".chars().for_each(|c| system.push(c));
    frame.end_word();
    frame.now.items.push(Item::Word(system));
    frame.add(Sub {
        open: Open::Round,
        leads: false,
        glued: false,
        inside: vec![Segment {
            items: vec![Item::Word(word)],
            ..Segment::default()
        }],
    });
}

/// The text of `%x(…)` and `qx{…}`, whose first bracket is at `at`.
fn command_quote(chars: &[char], at: usize) -> Option<(String, usize)> {
    let open = *chars.get(at)?;
    let close = match open {
        '(' => ')',
        '{' => '}',
        '[' => ']',
        '/' | '|' | '!' | '`' => open,
        _ => return None,
    };
    let mut depth = 0_usize;
    for (length, &c) in chars[at + 1..].iter().take(LONGEST_COMMAND).enumerate() {
        if c == close && depth == 0 {
            let text = chars[at + 1..at + 1 + length].iter().collect();
            return Some((text, at + length + 2));
        }
        if c == close {
            depth -= 1;
        } else if c == open {
            depth += 1;
        }
    }
    None
}

const LONGEST_COMMAND: usize = 2_000;

/// The commands in a here-document that the shell runs to fill it in.
pub(super) fn filling(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        let command = match (c, chars.get(at + 1)) {
            ('$', Some('(')) => command_quote(&chars, at + 1),
            ('`', _) => command_quote(&chars, at),
            _ => None,
        };
        at += if c == '\\' { 2 } else { 1 };
        if let Some((command, end)) = command {
            found.push(command);
            at = end;
        }
    }
    found
}

struct Filled {
    text: String,
    is_filled: bool,
}

/// A text with `$name` for each part that the script fills in.
fn filled(text: &str, language: Language, quote: char, is_format: bool) -> Filled {
    let opener = match language {
        Language::Python if is_format => "{",
        Language::Js if quote == '`' => "${",
        Language::Ruby if quote != '\'' => "#{",
        Language::Php if quote != '\'' => "{$",
        _ => "",
    };
    let mut out = Filled {
        text: String::with_capacity(text.len()),
        is_filled: false,
    };
    if opener.is_empty() || !text.contains(opener) {
        out.text.push_str(text);
        return out;
    }
    let mut rest = text;
    while let Some(start) = rest.find(opener) {
        out.text.push_str(&rest[..start]);
        rest = &rest[start + opener.len()..];
        if let Some(after) = rest.strip_prefix('{').filter(|_| is_format) {
            out.text.push('{');
            rest = after;
            continue;
        }
        let mut depth = 0;
        let end = rest.char_indices().find(|&(_, c)| {
            depth += i32::from(c == '{') - i32::from(c == '}');
            depth < 0
        });
        let Some((end, _)) = end else {
            out.text.push_str(opener);
            break;
        };
        let filling = &rest[..end];
        out.is_filled = true;
        let is_part = |c: &char| c.is_alphanumeric() || *c == '_';
        let name: String = filling
            .trim_start_matches([' ', '$', '@'])
            .chars()
            .take_while(is_part)
            .collect();
        out.text.push('$');
        out.text.push_str(if name.is_empty() { "_" } else { &name });
        rest = &rest[end + 1..];
    }
    if is_format {
        out.text.push_str(&rest.replace("}}", "}"));
    } else {
        out.text.push_str(rest);
    }
    out
}

/// Reads texts in quotes.
struct Texts {
    language: Language,
    /// Up to where no end was found for each quote, so that the same signs are not searched again
    /// and again.
    ends: HashMap<char, usize>,
}

impl Texts {
    /// `search` says where the end is, or else up to where there is none.
    fn find<T>(
        &mut self,
        quote: char,
        at: usize,
        search: impl FnOnce() -> Result<T, usize>,
    ) -> Option<T> {
        if self.ends.get(&quote).is_some_and(|&until| at < until) {
            return None;
        }
        match search() {
            Ok(found) => Some(found),
            Err(until) => {
                self.ends.insert(quote, until);
                None
            }
        }
    }

    fn read(&mut self, chars: &[char], at: usize, is_raw: bool) -> Option<(String, usize)> {
        let language = self.language;
        self.find(chars[at], at, || quoted(chars, at, language, is_raw))
    }

    fn add(&mut self, frame: &mut Frame, text: &str, quote: char, is_format: bool) {
        let shown = filled(text, self.language, quote, is_format);
        let word = frame.word();
        word.quoted = true;
        let has_names = matches!(self.language, Language::Perl | Language::Php) && quote == '"';
        word.filled |= shown.is_filled || (has_names && text.contains('$'));
        shown.text.chars().for_each(|c| word.push(c));
    }
}

fn follows_return(frame: &Frame) -> bool {
    let word = match (&frame.word, frame.now.items.last()) {
        (Some(word), _) | (None, Some(Item::Word(word))) => word,
        _ => return false,
    };
    !word.quoted && word.text == "return"
}

/// Where the pattern that starts before `at` ends, as in `/[/'"]+/`.
fn pattern_end(chars: &[char], at: usize) -> Result<usize, usize> {
    let mut from = at;
    let mut in_class = false;
    while let Some(&c) = chars.get(from) {
        match c {
            '\n' => return Err(from),
            '\\' => from += 1,
            '[' => in_class = true,
            ']' => in_class = false,
            '/' if !in_class => return Ok(from + 1),
            _ => {}
        }
        from += 1;
    }
    Err(chars.len())
}

fn line_end(chars: &[char], at: usize) -> usize {
    let length = chars[at..].iter().position(|&c| c == '\n');
    length.map_or(chars.len(), |length| at + length)
}

/// The names before an `=` get what comes after it, and with `adds` keep what they had. One that
/// starts with a dot is a part of that, as in `{ a } = …`.
fn assign(frame: &mut Frame, language: Language, adds: bool) {
    const MOST_NAMES: usize = 8;
    frame.end_word();
    // `f(name=value)` gives the value to `f`.
    let is_named = frame.open == Some(Open::Round) && language != Language::Js && !adds;
    if is_named || frame.now.sets.is_some() {
        return;
    }
    let is_part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '$' | '@');
    let mut names = Vec::new();
    let mut from = frame.now.items.len();
    while from > 0 && names.len() <= MOST_NAMES {
        match &frame.now.items[from - 1] {
            Item::Word(word) if !word.quoted && word.text.chars().all(is_part) => {
                if !is_declaring(&word.text) {
                    names.push(word.text.trim_start_matches(['$', '@']).to_string());
                }
            }
            Item::Group(sub) if sub.open == Open::Brace => {
                let words = sub.words();
                names.extend(words.iter().map(|word| format!(".{}", word.text)));
            }
            _ => break,
        }
        from -= 1;
    }
    if names.is_empty() || names.len() > MOST_NAMES {
        return;
    }
    frame.now.items.truncate(from);
    if !frame.now.items.is_empty() {
        let takes = std::mem::take(&mut frame.now.takes);
        frame.end_segment(false, false);
        frame.now.takes = takes;
    }
    if adds {
        let mut word = Word::default();
        names[0].chars().for_each(|c| word.push(c));
        frame.now.items.push(Item::Word(word));
    }
    frame.after_sub = adds;
    frame.now.sets = names.pop();
    frame.now.more_sets = names;
}

/// Reads the text whose quote is at `at`, with those joined to it, and says where the code goes on.
fn literal(chars: &[char], at: usize, frame: &mut Frame, texts: &mut Texts) -> usize {
    let language = texts.language;
    let is_python = language == Language::Python;
    let prefix = frame.word.as_ref().map_or("", |word| word.text.as_str());
    let is_prefix = prefix.is_empty()
        || (is_python && prefix.len() <= 2 && prefix.chars().all(|c| "rbfu".contains(c)));
    let mut is_raw = is_prefix && prefix.contains('r');
    let mut is_format = is_prefix && prefix.contains('f');
    if is_prefix {
        if let Some(word) = frame.word.take() {
            (frame.after_sub, frame.compares) = (word.glued, word.compared);
        }
    } else {
        frame.end_word();
    }
    let Some((text, mut end)) = texts.read(chars, at, is_raw) else {
        return at + 1;
    };
    texts.add(frame, &text, chars[at], is_format);
    let in_brackets = frame.open == Some(Open::Round);
    let skip = |from: usize| {
        let is_blank = |c: &&char| **c == ' ' || (in_brackets && c.is_whitespace());
        from + chars[from..].iter().take_while(is_blank).count()
    };
    loop {
        let mut from = skip(end);
        if chars.get(from) == Some(&'+') {
            from = skip(from + 1);
        } else if !is_python {
            break;
        }
        if is_python {
            let letters = chars[from..].iter().take(3);
            let length = letters.take_while(|c| "rbfuRBFU".contains(**c)).count();
            let has = |wanted: &str| {
                let mut letters = chars[from..from + length].iter();
                letters.any(|c| wanted.contains(*c))
            };
            (is_raw, is_format) = (has("rR"), has("fF"));
            from += length;
        }
        if !matches!(chars.get(from), Some('\'' | '"' | '`')) {
            break;
        }
        let Some((text, after)) = texts.read(chars, from, is_raw) else {
            break;
        };
        frame.word().cut();
        texts.add(frame, &text, chars[from], is_format);
        end = after;
    }
    if is_python && chars[end..].starts_with(&['.', 'f', 'o', 'r', 'm', 'a', 't', '(']) {
        let word = frame.word();
        let shown = filled(&word.raw, language, '"', true);
        if shown.is_filled {
            word.clear();
            shown.text.chars().for_each(|c| word.push(c));
            word.filled = true;
        }
    }
    frame.end_word();
    if chars.get(end) == Some(&'.') && !matches!(language, Language::Perl | Language::Php) {
        // A method of the text, which `Study::word` knows by the quotes.
        frame.after_sub = true;
        frame.word().quoted = true;
    }
    end
}

/// The text in the quotes at `at` and where they end, or else up to where they stay open: such a
/// quote is only an apostrophe, unless there are three.
fn quoted(
    chars: &[char],
    at: usize,
    language: Language,
    is_raw: bool,
) -> Result<(String, usize), usize> {
    let quote = chars[at];
    let is_triple = language == Language::Python
        && quote != '`'
        && chars[at + 1..].starts_with(&[quote, quote]);
    let is_wide = quote == '"' && !matches!(language, Language::Python | Language::Js);
    let has_lines = is_triple || quote == '`' || is_wide;
    let mut from = at + if is_triple { 3 } else { 1 };
    let mut text = String::new();
    while let Some(&c) = chars.get(from) {
        let next = chars.get(from + 1).copied();
        if c == '\\' {
            match next {
                Some('\n') if !is_raw => {}
                Some('n' | 'r') if !is_raw => text.push('\n'),
                Some('t') if !is_raw => text.push(' '),
                Some(c) if !is_raw && !c.is_alphanumeric() => text.push(c),
                _ => {
                    text.push('\\');
                    text.extend(next);
                }
            }
            from += 2;
        } else if c == quote && !is_triple {
            return Ok((text, from + 1));
        } else if c == quote && chars[from + 1..].starts_with(&[quote, quote]) {
            return Ok((text, from + 3));
        } else if c == '\n' && !has_lines {
            return Err(from);
        } else {
            text.push(c);
            from += 1;
        }
    }
    if is_triple {
        Ok((text, chars.len()))
    } else {
        Err(chars.len())
    }
}
