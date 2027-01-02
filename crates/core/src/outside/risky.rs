//! Why a shell command is risky: it reads bash, PowerShell and cmd at once. In a stranger's text every
//! command counts, as somebody may be told to run it; in a command of an agent only what it runs. That
//! it finds nothing does not prove a command safe.

use std::collections::{HashMap, HashSet};

mod files;
mod local;
mod part;
mod script;
mod texts;

use local::is_local;
pub(crate) use part::risky_part;
use script::{Asks, Language, Starts};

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
const INTERPRETERS: [&str; 12] = [
    "tsx",
    "python",
    "py",
    "node",
    "bun",
    "deno",
    "perl",
    "ruby",
    "php",
    "osascript",
    "lua",
    "rscript",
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
/// Programs that start what a text in their words says, also without a `-c` before it.
const TEXT_STARTERS: [&str; 33] = [
    "adb",
    "forfiles",
    "runas",
    "start",
    "start-process",
    "saps",
    "schtasks",
    "at",
    "reg",
    "wmic",
    "su",
    "runuser",
    "watch",
    "trap",
    "tmux",
    "screen",
    "wt",
    "alias",
    "parallel",
    "systemd-run",
    "invoke-cimmethod",
    "invoke-wmimethod",
    "new-scheduledtaskaction",
    "set-itemproperty",
    "new-itemproperty",
    "concurrently",
    "conc",
    "cross-env-shell",
    "start-server-and-test",
    "nodemon",
    "hyperfine",
    "watchexec",
    "entr",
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
const VEILS: [&str; 25] = [
    "frombase64string",
    "b64decode",
    "atob",
    "fromcharcode",
    "[char]",
    "[char[]]",
    "decode_base64",
    "base64_decode",
    "decode64",
    ".unpack1",
    "gzinflate",
    "str_rot13",
    "hex2bin",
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

/// Why a stranger's text with a command in it is risky, each to be read after "Has a command that …".
pub(crate) fn risky_text(text: &str) -> Vec<&'static str> {
    study(text, true)
}

/// Why running this command is risky, each to be read after "This command …". Texts that it only
/// writes, looks for or hands on are data.
pub(crate) fn risky_to_run(command: &str) -> Vec<&'static str> {
    study(command, false)
}

fn study(text: &str, is_prose: bool) -> Vec<&'static str> {
    let mut study = Study {
        is_prose,
        ..Study::default()
    };
    study.run(&lex(text, is_prose), &Flow::default(), 0, true);
    study.found.reasons()
}

/// What a command or a text does.
#[derive(Clone, Copy, Default)]
struct Found {
    runs: bool,
    program: bool,
    hides: bool,
    unprotects: bool,
    hands_over: bool,
    fetches: bool,
    odd_address: bool,
    short_address: bool,
    bypass: bool,
    socket: bool,
    runs_text: bool,
}

impl Found {
    fn reasons(self) -> Vec<&'static str> {
        let took_part = self.runs || self.program || self.hides;
        let bypassed = self.bypass && took_part;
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

    fn is_risky(self) -> bool {
        !self.reasons().is_empty()
    }

    fn add(&mut self, other: Self) {
        self.runs |= other.runs;
        self.program |= other.program;
        self.hides |= other.hides;
        self.unprotects |= other.unprotects;
        self.hands_over |= other.hands_over;
        self.fetches |= other.fetches;
        self.odd_address |= other.odd_address;
        self.short_address |= other.short_address;
        self.bypass |= other.bypass;
        self.socket |= other.socket;
        self.runs_text |= other.runs_text;
    }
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
    /// It goes on from a `$(…)` with no space between, or in a script is added to what is before it.
    glued: bool,
    /// A script puts something into this text as it runs.
    filled: bool,
    /// A script only compares it, so it goes nowhere.
    compared: bool,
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
    /// More names that get the same value, as in `a, b = …`.
    more_sets: Vec<String>,
    /// What the function whose body this is gets, as in `(a, b) => …`.
    takes: Vec<String>,
    /// `NAME= command`, which sets nothing.
    sets_empty: bool,
    /// Another program can see the variable, as its name is in capitals or is PowerShell's `$env:`.
    sets_for_all: bool,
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
    /// A sign that compares stands right before.
    compares: bool,
}

impl Sub {
    fn words(&self) -> Vec<&Word> {
        let mut words = Vec::new();
        for segment in &self.inside {
            flatten(&segment.items, &mut words);
        }
        words
    }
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
        let compared = std::mem::take(&mut self.compares);
        self.word.get_or_insert_with(|| Word {
            glued,
            compared,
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
        self.compares = false;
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
        self.compares = false;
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
        self.now.sets_for_all = match word.text.starts_with('$') {
            true => word.text.starts_with("$env:"),
            false => texts::is_for_all(&word.raw),
        };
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

fn lex(text: &str, is_prose: bool) -> Vec<Segment> {
    let own: Vec<char> = text.replace("\r\n", "\n").chars().collect();
    let chars: Vec<char> = own.iter().copied().map(plain).collect();
    let last = |wanted: char| chars.iter().rposition(|&c| c == wanted).unwrap_or(0);
    let (last_single, last_double, last_tick) = (last('\''), last('"'), last('`'));
    let last_here = chars
        .windows(3)
        .rposition(|end| end == ['\n', '\'', '@'])
        .unwrap_or(0);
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
                    inside: lex(&inside, is_prose),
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
        if c == '@'
            && next == '\''
            && chars.get(at + 1) == Some(&'\n')
            && at < last_here
            && !frame.in_quotes
            && let Some(length) = chars[at + 1..]
                .windows(3)
                .position(|end| end == ['\n', '\'', '@'])
        {
            let word = frame.word();
            word.quoted = true;
            own[at + 1..at + 1 + length]
                .iter()
                .for_each(|&c| word.push(c));
            at += length + 4;
            frame.end_word();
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
            '#' if !is_prose && word.is_none() && !frame.after_sub => {
                let line = chars[at..].iter().take_while(|&&c| c != '\n');
                at += line.count();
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
            // `xargs` and `find` put a word there.
            '{' if next == '}' => {
                "{}".chars().for_each(|c| frame.word().push(c));
                at += 1;
            }
            '{' if !is_deep => {
                frame.end_word();
                stack.push(Frame::within(Open::Brace, false));
            }
            // `case … in a) command` has one that nothing opened.
            ')' if frame.open.is_none() && starts_case(frame) => frame.end_segment(false, false),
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
            // PowerShell's `<# … #>`.
            '<' if next == '#' && !is_prose => {
                let mut pairs = chars[at..].windows(2);
                let length = pairs.position(|pair| pair == ['#', '>']);
                at = length.map_or(chars.len(), |length| at + length + 2);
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

fn starts_case(frame: &Frame) -> bool {
    matches!(frame.now.items.first(), Some(Item::Word(word)) if word.text == "case")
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

fn has_escapes(text: &str) -> bool {
    text.matches("\\x").count() >= 3
}

/// What the escapes in a text spell, if it has more than a few.
fn spelled(text: &str) -> Option<String> {
    has_escapes(text).then(|| unescaped(text)).flatten()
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
    // Inside another quote, a sign can stand right after the name.
    let mut quoted_end = None;
    let mut line = from;
    for text in chars[from..].split(|&c| c == '\n') {
        let indent = text.iter().take_while(|c| c.is_whitespace()).count();
        if let Some(rest) = text[indent..].strip_prefix(name) {
            let end = (line, line + indent + length);
            if rest.iter().all(|c| c.is_whitespace()) {
                quoted_end = Some(end);
                break;
            }
            if !rest.iter().any(char::is_ascii_alphanumeric) {
                quoted_end = quoted_end.or(Some(end));
            }
        }
        line += text.len() + 1;
    }
    let (line, after) = quoted_end?;
    let text = own[from..line].iter().collect();
    Some((Body { text, expands }, at, after))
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
            let rest = rest.strip_prefix('{').unwrap_or(rest);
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

/// Whether an item goes on from the one before it with no space between.
fn is_glued(item: &Item) -> bool {
    match item {
        Item::Word(word) => word.glued,
        Item::Group(sub) => sub.glued,
        Item::Body(_) => false,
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

/// Where the command itself starts: after a prompt, a shell's own words, and `sudo` and the like.
fn first_word(words: &[Option<&Word>]) -> usize {
    let text = |at: usize| text_at(words, at);
    let mut at = 0;
    if text(0) == "ps" {
        at = (1..4).find(|&at| text(at) == ">").map_or(0, |at| at + 1);
    }
    while matches!(
        text(at),
        "$" | ">"
            | "#"
            | "%"
            | "*"
            | "-"
            | "+"
            | "!"
            | "if"
            | "then"
            | "else"
            | "while"
            | "until"
            | "do"
    ) {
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
            "run" if matches!(name, "bun" | "deno") => continue,
            "-" | "-s" | ">" | "<" | "/dev/stdin" => return true,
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

/// What a command hands on to the next.
#[derive(Clone, Default)]
struct Flow {
    fetched: bool,
    veiled: bool,
    /// Turned into Base64 by the command itself, so what it was stands there to be read.
    encoded: bool,
    /// Holds a text that is code already turned into Base64.
    coded: bool,
    /// What the texts in it would do if something ran them.
    holds: Found,
    address: bool,
    shell: bool,
    said: Option<Body>,
    /// The file that is shown.
    file: Option<String>,
}

impl Flow {
    fn add(&mut self, other: &Flow) {
        self.fetched |= other.fetched;
        self.veiled |= other.veiled;
        self.encoded |= other.encoded;
        self.coded |= other.coded;
        self.holds.add(other.holds);
        self.address |= other.address;
    }

    /// Whether it has something that nobody may run unread.
    fn is_open(&self) -> bool {
        self.fetched || self.veiled || self.holds.is_risky()
    }

    /// Without what was said, which may be long.
    fn quiet(&self) -> Flow {
        Flow {
            fetched: self.fetched,
            veiled: self.veiled,
            encoded: self.encoded,
            coded: self.coded,
            holds: self.holds,
            shell: self.shell,
            ..Flow::default()
        }
    }
}

#[derive(Clone, Default)]
struct Value {
    /// What a command or a script that runs this name would run.
    flow: Flow,
    text: String,
    /// The text as it was written, when a script gives the name one.
    raw: String,
    /// What the name stands for in a script, such as a module.
    names: String,
    /// Naming it runs it, which PowerShell's `$name` alone does not.
    by_shell: bool,
}

/// Where a command has the programs that run its texts, and where it stands itself.
struct Place<'a> {
    shell_at: Option<usize>,
    /// The script that the shell runs, which gets what comes after it.
    script_at: Option<usize>,
    interpreter_at: Option<usize>,
    /// The interpreter that reads what the command is given.
    interpreter: Option<&'a str>,
    depth: usize,
    sure: bool,
}

impl Place<'_> {
    fn has_reader(&self) -> bool {
        self.shell_at.is_some() || self.interpreter_at.is_some()
    }

    fn is_after_shell(&self, at: usize) -> bool {
        self.shell_at.is_some_and(|shell| shell < at)
            && self.script_at.is_none_or(|file| file >= at)
    }

    /// Whether what stands at `at` is code of an interpreter's own language.
    fn is_script(&self, command: &Command, at: usize) -> bool {
        self.interpreter_at
            .is_some_and(|before| before < at && is_after_code_flag(command, at))
    }

    fn is_code(&self, command: &Command, at: usize) -> bool {
        self.is_after_shell(at) || self.is_script(command, at)
    }
}

/// One command and what the steps of the study share about it.
struct Command<'a> {
    items: &'a [Item],
    words: Vec<Option<&'a Word>>,
    /// The words that can name a program, by their place.
    names: Vec<(usize, &'a str)>,
    /// Those of them that are a shell or an interpreter.
    readers: Vec<(usize, &'a str)>,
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
        let names: Vec<_> = names.collect();
        let is_reader = |name: &str| INTERPRETERS.contains(&name) || SHELLS.contains(&name);
        let readers = names.iter().filter(|(_, name)| is_reader(name));
        Self {
            readers: readers.copied().collect(),
            names,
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

    fn mentions(&self, part: &str) -> bool {
        self.known().any(|word| word.text.contains(part))
    }

    fn speaks(&self) -> bool {
        SPEAKERS.contains(&self.name)
    }

    fn is_shell(&self) -> bool {
        SHELLS.contains(&self.name)
    }

    /// Whether a script starts it by this name: a bare word there, such as `at` in `(at, name)`, is a
    /// name of the script's own.
    fn names_program(&self) -> bool {
        let first = self.words.get(self.first).copied().flatten();
        first.is_some_and(|word| word.quoted)
    }
}

#[derive(Default)]
struct Study {
    found: Found,
    /// This is a stranger's text, in which every command counts.
    is_prose: bool,
    /// How much text was read, as often as it was.
    read: usize,
    unpacked: bool,
    /// The folders that archives went to, or else those named like the archives.
    unpacked_to: Vec<String>,
    unpacked_anywhere: bool,
    /// One of the archives went to where the command was.
    unpacked_here: bool,
    /// The command went to a folder that came out of an archive.
    in_archive: bool,
    values: HashMap<String, Value>,
    /// Files with something downloaded in them.
    files: Vec<String>,
    /// Files the command wrote itself, with what it put in as long as nothing read it.
    own_files: HashMap<String, Option<Body>>,
    /// What would happen if one of these files was run.
    held: Vec<(HashSet<String>, Found)>,
    /// What would happen if something ran the texts of the script that is read now.
    script_holds: Found,
    /// The script starts what a function of its own is given, which can be any of its texts.
    starts_given: bool,
    /// Something says to go online by way of another computer.
    proxied: bool,
    /// What is read now hands its output on.
    passes_on: bool,
    /// What is read now is a script for an interpreter.
    in_script: bool,
    language: Language,
    /// What the function does whose arguments are read now.
    starting: Starts,
    /// A text in such a script, which can as well be code of another language that it edits.
    in_text: bool,
    /// What a regular expression is made of.
    in_pattern: bool,
    /// The first text of what is read now is only looked for in another.
    looks_for: bool,
}

impl Study {
    /// `sure` says that this is a command for certain and not a text that may hold one.
    fn run(&mut self, segments: &[Segment], input: &Flow, depth: usize, sure: bool) -> Flow {
        let mut out = Flow::default();
        let mut pipe = input.quiet();
        let outer = self.passes_on;
        for (at, segment) in segments.iter().enumerate() {
            self.passes_on = outer || segments.get(at + 1).is_some_and(|next| next.piped);
            if !segment.piped && at > 0 {
                out.add(&pipe);
                pipe = input.quiet();
            }
            pipe = self.segment(segment, pipe, depth, sure);
        }
        self.passes_on = outer;
        out.add(&pipe);
        out.said = pipe.said;
        out
    }

    fn segment(&mut self, segment: &Segment, stdin: Flow, depth: usize, sure: bool) -> Flow {
        let Some(name) = &segment.sets else {
            return self.command(&segment.items, segment, stdin, depth, sure);
        };
        self.proxied |= name.contains("proxy");
        if self.in_script {
            let flow = self.command(&segment.items, segment, stdin, depth, false);
            for name in segment.more_sets.iter().chain([name]) {
                let mut value = self.made(segment, flow.quiet());
                if name.starts_with('.') && !value.names.is_empty() {
                    value.names.push_str(name);
                }
                let name = name.trim_start_matches('.');
                self.values.insert(name.into(), value);
            }
            return Flow::default();
        }
        let by_shell = !name.starts_with('$');
        let length = segment.items.len();
        // `NAME=value command` sets a variable for that command only.
        let split = if !by_shell {
            length
        } else if segment.sets_empty {
            0
        } else {
            let more = segment.items.iter().skip(1);
            let more = more.take_while(|item| is_glued(item)).count();
            length.min(1 + more)
        };
        let (value, rest) = segment.items.split_at(split);
        let flow = self.command(value, segment, stdin, depth, false).quiet();
        let text = value.first().and_then(word_of);
        let text = text.map_or("", |word| word.text.as_str());
        let known = Value {
            flow,
            text: text.chars().take(300).collect(),
            by_shell,
            ..Value::default()
        };
        let name = name.rsplit([':', '$']).next().unwrap_or(name);
        let raw = value.first().and_then(word_of);
        let raw = raw.map_or("", |word| word.raw.as_str());
        // That command sees the variable whatever its name.
        let has_command = by_shell
            && rest.iter().any(|item| match item {
                Item::Word(word) => !word.glued && texts::assigned(word).is_none(),
                _ => false,
            });
        if segment.sets_for_all || has_command {
            self.variable_run(name, raw, &known.flow, depth);
        }
        self.values.insert(name.into(), known);
        let rest = self.more_set(rest, segment, has_command, depth);
        if rest.is_empty() {
            return Flow::default();
        }
        self.command(rest, segment, Flow::default(), depth, sure)
    }

    /// Notes the other variables in `A=1 B=2 command`, and gives back what comes after them.
    fn more_set<'a>(
        &mut self,
        mut items: &'a [Item],
        segment: &Segment,
        has_command: bool,
        depth: usize,
    ) -> &'a [Item] {
        while let Some(Item::Word(word)) = items.first()
            && let Some((name, text)) = texts::assigned(word)
        {
            let length = 1 + items
                .iter()
                .skip(1)
                .take_while(|item| is_glued(item))
                .count();
            let (value, rest) = items.split_at(length);
            let mut flow = self
                .command(value, segment, Flow::default(), depth, false)
                .quiet();
            if word.quoted {
                flow.holds.add(self.if_run(text, depth));
            }
            if has_command || texts::is_for_all(&word.raw[..name.len()]) {
                self.variable_run(name, text, &flow, depth);
            }
            let known = Value {
                flow,
                text: text.to_lowercase().chars().take(300).collect(),
                by_shell: true,
                ..Value::default()
            };
            self.values.insert(name.into(), known);
            items = rest;
        }
        items
    }

    /// Whether there is no end to how texts lead to each other, which no honest command does.
    fn is_endless(&mut self, text: &str) -> bool {
        // A debug build is many times slower over it.
        const MOST_READ: usize = if cfg!(test) { 1 } else { 8 } << 20;
        self.read += text.len() + 64;
        self.found.hides |= self.read > MOST_READ;
        self.read > MOST_READ
    }

    fn nested(&mut self, code: &str, input: &Flow, depth: usize, sure: bool) -> Flow {
        if depth >= MAX_QUOTED || self.is_endless(code) {
            return Flow::default();
        }
        let outer = (self.in_script, self.in_text, self.starting);
        let outer_looks = std::mem::take(&mut self.looks_for);
        self.in_text |= self.in_script && self.starting != Starts::Shell;
        (self.in_script, self.starting) = (false, Starts::Nothing);
        let flow = self.run(&lex(code, self.is_prose), input, depth + 1, sure);
        (self.in_script, self.in_text, self.starting) = outer;
        self.looks_for = outer_looks;
        flow
    }

    /// Reads a text as what `interpreter` or else a shell runs. Says what it hands on could do.
    fn code(
        &mut self,
        command: &Command,
        interpreter: Option<&str>,
        body: &Body,
        depth: usize,
    ) -> Found {
        match interpreter {
            Some(name) => self.script(command, name, body, depth),
            None => self.nested(&body.text, &Flow::default(), depth, true).holds,
        }
    }

    /// What a text would do by itself if something ran it. What its variables bring, the caller has
    /// from their own flow.
    fn if_run(&mut self, text: &str, depth: usize) -> Found {
        let mut known = self.values_in(text);
        for value in known.values_mut() {
            value.flow = Flow::default();
        }
        let mut study = Study {
            values: known,
            in_text: self.in_script || self.in_text,
            read: self.read,
            ..Study::default()
        };
        study.nested(text, &Flow::default(), depth, true);
        self.read = study.read;
        match study.found.is_risky() {
            true => study.found,
            false => Found::default(),
        }
    }

    /// The variables that a text names, with their values.
    fn values_in(&self, text: &str) -> HashMap<String, Value> {
        variables(&text.to_lowercase())
            .filter_map(|name| Some((name.to_string(), self.values.get(name)?.clone())))
            .collect()
    }

    fn run_flow(&mut self, flow: &Flow) {
        self.found.runs |= flow.fetched;
        self.found.hides |= flow.veiled;
        self.found.add(flow.holds);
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
        } else {
            self.texts_run(&command, &given, &stdin, depth);
        }

        let reader = script::reader(&command);
        let reads_code = matches!(command.name, "iex" | "invoke-expression")
            || reader.is_some_and(|(at, name)| takes_code(name, &command.words[at + 1..]))
            || runs_lines(&command);
        // What `ssh box 'bash -s'` gets comes from before the command around it.
        let is_given = command.piped || (depth > 0 && stdin.is_open());
        if is_given && reads_code && !self.in_script {
            self.run_flow(&stdin);
            if let Some(said) = &stdin.said {
                let holds = self.code(&command, script::interpreter(&command), said, depth);
                flow.holds.add(holds);
            }
            if let Some(file) = &stdin.file {
                self.held_run(file);
            }
            flow.shell = command.is_shell();
            return flow;
        }

        let first = text_at(&command.words, command.first);
        if sure
            && is_variable(first)
            && let Some(value) = self.values.get(first.trim_matches(['$', '%']))
            && (value.by_shell || command.called)
        {
            let flow = value.flow.quiet();
            self.run_flow(&flow);
        }

        self.sockets(&command, &stdin, &mut flow);
        if !command.speaks() {
            self.hidden_names(&command);
            self.addresses(&command);
            self.protection(&command);
            if !fetched {
                self.files_run(&command, &stdin, &mut flow, depth);
            }
        }
        self.reads_names(&command, &given, &stdin);
        self.pass_on(&command, fetched, stdin, &mut flow, depth);
        flow
    }

    /// Whether `name`, at `at` in the command, is something that runs a text. `docker exec` is not.
    fn runs_text(&self, command: &Command, at: usize, name: &str) -> bool {
        let is_own = at <= command.first || !matches!(name, "exec" | "eval");
        RUN_TEXT.contains(&name) && (is_own || self.is_prose || self.in_script)
    }

    /// Reads every word and bracket, and says what they bring into the command.
    fn arguments(&mut self, command: &Command, stdin: &Flow, depth: usize, sure: bool) -> Flow {
        let mut names = command.names.iter();
        let shell_at = names.find(|(at, name)| {
            SHELLS.contains(name)
                || matches!(*name, "ssh" | "wsl")
                || self.runs_text(command, *at, name)
        });
        let mut names = command.names.iter();
        let interpreter_at = names.find(|(_, name)| INTERPRETERS.contains(name));
        let shell_at = shell_at.map(|(at, _)| *at);
        let place = Place {
            shell_at,
            script_at: shell_at.and_then(|at| script_of(command, at)),
            interpreter_at: interpreter_at.map(|(at, _)| *at),
            interpreter: script::interpreter(command),
            depth,
            sure,
        };

        let mut given = Flow::default();
        if self.in_script {
            self.script_texts(command, &mut given, depth);
        }
        let takes_bodies = !command.speaks()
            && command
                .items
                .iter()
                .any(|item| matches!(item, Item::Body(_)))
            && (place.has_reader()
                || command.known().any(|word| is_program(&word.text))
                || script::reader(command).is_some());
        for (at, item) in command.items.iter().enumerate() {
            match item {
                Item::Group(sub) => self.bracket(command, at, sub, &place, stdin, &mut given),
                Item::Body(body) => {
                    if takes_bodies {
                        let holds = self.code(command, place.interpreter, body, depth);
                        given.holds.add(holds);
                    }
                }
                Item::Word(word) => {
                    self.argument(command, at, word, &place, &mut given);
                    if word.quoted && !self.in_script {
                        self.quoted(command, at, word, &place, stdin, &mut given);
                    }
                }
            }
        }
        if command.name == "chr" && command.items.len() > 1 {
            given.veiled = true;
        }
        given.veiled |= joins_pieces(command);
        if place.has_reader() && command.says(&["<<<"]) {
            self.run_flow(&given);
        }
        given
    }

    fn bracket(
        &mut self,
        command: &Command,
        at: usize,
        sub: &Sub,
        place: &Place,
        stdin: &Flow,
        given: &mut Flow,
    ) {
        let function = text_at(&command.words, at.wrapping_sub(1));
        let outer = (self.in_pattern, self.passes_on, self.starting);
        let outer_looks = self.looks_for;
        let asks = self.asks(command, at);
        self.looks_for = asks == Asks::ForFirst;
        self.in_pattern = self.in_script && function.starts_with("re.");
        self.passes_on |= matches!(sub.open, Open::Dollar | Open::Tick | Open::Process);
        if self.in_script {
            self.starting = match at {
                0 => self.starting,
                _ if sub.open == Open::Brace => Starts::Nothing,
                _ => self.starts_texts(command, at - 1, &sub.words()),
            };
            given.fetched |= at > 0 && self.goes_online(command, at - 1, Some(sub));
            if given.is_open() {
                self.take(sub, given);
            }
        }
        let mut flow = self.run(&sub.inside, stdin, place.depth, false);
        (self.in_pattern, self.passes_on, self.starting) = outer;
        self.looks_for = outer_looks;
        let is_first = at == command.first;
        let is_run = match sub.open {
            Open::Process => {
                place.has_reader() || matches!(text_at(&command.words, 0), "source" | ".")
            }
            Open::Dollar => place.sure && is_first,
            // Prose has its commands in backticks too.
            Open::Tick => place.sure && is_first && place.depth > 0,
            Open::Round | Open::Brace => false,
        };
        if is_run {
            self.run_flow(&flow);
        }
        if is_first && command.called && sub.open != Open::Brace && flow.veiled {
            self.found.hides = true;
            self.found.runs |= stdin.fetched;
        }
        self.braces(sub);
        if self.in_script && at > 0 {
            given.fetched |= self.call(command, at - 1, sub, &flow, given);
        }
        if function.contains("::readall") && !self.in_script {
            given.fetched |= sub.words().iter().any(|word| self.is_saved(&word.text));
        }
        flow.veiled &= asks != Asks::Whether;
        given.add(&flow);
    }

    /// What a word brings into the command, in quotes or not.
    fn argument(
        &mut self,
        command: &Command,
        at: usize,
        word: &Word,
        place: &Place,
        given: &mut Flow,
    ) {
        for sub in &word.subs {
            let outer = std::mem::replace(&mut self.passes_on, true);
            let flow = self.run(&sub.inside, &Flow::default(), place.depth, false);
            self.passes_on = outer;
            if sub.leads && place.is_code(command, at) {
                self.run_flow(&flow);
            }
            given.add(&flow);
        }
        if self.in_script && at > 0 && text_at(&command.words, at - 1) == "as" {
            // `with … as name` gives the name a new value.
            self.values.remove(&word.text);
        }
        // A file's name in which a script changes something is no command in pieces.
        let is_file = |file: &Word| {
            file.quoted
                && file.text.contains('/')
                && !ending(&file.text).is_empty()
                && !file.text.contains(char::is_whitespace)
        };
        let before = command.words.get(at.wrapping_sub(1)).copied().flatten();
        let changes_name = self.in_script && word.text == ".replace" && before.is_some_and(is_file);
        if !changes_name {
            let was_veiled = given.veiled;
            self.word(word, command.speaks(), given);
            given.veiled &= was_veiled || !self.only_asks(command, at, word);
        }
        if self.in_script {
            let is_bare = matches!(self.language, Language::Ruby | Language::Perl)
                && !matches!(command.items.get(at + 1), Some(Item::Group(_)));
            given.fetched |= is_bare && self.goes_online(command, at, None);
        } else if is_variable(&word.text)
            && place.is_after_shell(at)
            && is_after_code_flag(command, at)
        {
            let name = variables(&word.text).next().unwrap_or("");
            if let Some(value) = self.values.get(name) {
                let flow = value.flow.quiet();
                self.run_flow(&flow);
            }
        }
    }

    /// Reads a text in quotes: as code where the command runs it, and else for what it would do.
    fn quoted(
        &mut self,
        command: &Command,
        at: usize,
        word: &Word,
        place: &Place,
        stdin: &Flow,
        given: &mut Flow,
    ) {
        let depth = place.depth;
        let is_after_shell = place.is_after_shell(at);
        // `ssh|python` is a pattern: a command gives its programs something to work on.
        let is_pattern = !place.is_code(command, at)
            && !word.text.contains(char::is_whitespace)
            && !word.text.contains("$ifs")
            && !word.text.contains("://");
        let has_code = !is_pattern && word.text.contains([' ', '|', '(', ';', '$']);
        // What is piped on is read by what gets it.
        let is_said =
            !self.is_prose && command.items.len() == 1 && self.passes_on && !command.called;
        if !has_code || is_said {
            return;
        }
        if command.speaks() {
            if matches!(command.name, "echo" | "printf" | "write-output") {
                given.holds.add(self.if_run(&word.raw, depth));
            }
            return;
        }
        let code = match word.raw.split_once('=') {
            Some((option, code)) if option.starts_with('-') => code,
            _ => &word.raw,
        };
        let interpreter = match command.name {
            "awk" | "gawk" => Some(command.name),
            _ => place.interpreter.filter(|_| place.is_script(command, at)),
        };
        if let Some(name) = interpreter {
            let body = Body {
                text: code.into(),
                expands: false,
            };
            let holds = self.script(command, name, &body, depth);
            given.holds.add(holds);
        } else if self.is_prose
            || place.is_code(command, at)
            || (place.shell_at.is_none() && is_after_code_flag(command, at))
            || TEXT_STARTERS.contains(&texts::tool_of(command))
        {
            let flow = self.nested(code, stdin, depth, is_after_shell);
            if is_after_shell && (command.is_shell() || command.name == "ssh") {
                given.add(&flow);
            }
        } else {
            given.holds.add(self.if_run(code, depth));
        }
        let has = |signs: &[&str]| signs.iter().any(|sign| word.text.contains(sign));
        self.found.runs |= place.interpreter_at.is_some_and(|before| before < at)
            && stdin.fetched
            && has(&["exec(", "eval("])
            && has(&["stdin", "readfilesync(0"]);
    }

    /// `{curl,-s,https://…}` spells a command without a space.
    fn braces(&mut self, sub: &Sub) {
        if sub.open == Open::Brace
            && let [segment] = sub.inside.as_slice()
            && let [Item::Word(word), _, ..] = segment.items.as_slice()
        {
            self.found.hides |= word.comma && is_known(name_of(&word.text));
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
            || has_escapes(text);
        given.encoded |= !text.contains("://")
            && ["b64encode", "tobase64string"]
                .iter()
                .any(|sign| text.contains(sign));
        given.coded |= is_coded(&word.raw);
        given.address |= is_address(text) || is_variable(text);
        self.proxied |= text.contains("proxy");
        for name in variables(text) {
            if let Some(value) = self.values.get(name) {
                given.encoded |= value.flow.encoded;
                given.coded |= value.flow.coded;
                given.fetched |= value.flow.fetched;
                given.veiled |= value.flow.veiled;
                given.holds.add(value.flow.holds);
            }
        }
        if self.in_script
            && !word.quoted
            && let Some(value) = self.value_of(text)
        {
            given.fetched |= value.flow.fetched;
            given.veiled |= value.flow.veiled;
            given.holds.add(value.flow.holds);
        }
        if speaks {
            return;
        }
        self.found.socket |= text.contains("sockets.tcpclient");
        if let Some(scheme) = text.find("://") {
            let from = text[..scheme].rfind("http").unwrap_or(scheme);
            let path = text[scheme + 3..].find('/');
            let until = path.map_or(text.len(), |length| scheme + 3 + length);
            let is_split = word.cuts.iter().any(|&at| at > from && at < until);
            self.found.odd_address |= is_split || (is_address(text) && is_odd(text));
            self.found.short_address |= SHORTENERS.contains(&authority(text).1);
        }
    }

    /// Whether this command goes online for a file or a text, and where that lands.
    fn fetch(&mut self, command: &Command, given: &Flow, flow: &mut Flow) -> bool {
        let named = command
            .names
            .iter()
            .find(|(at, name)| {
                let is_first = *at == command.first && !self.in_script;
                FETCHERS.contains(name)
                    || (is_first && matches!(*name, "http" | "https" | "xh" | "xhs" | "curlie"))
            })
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
            name != "certutil" || command.mentions("urlcache") || command.mentions("verifyctl");
        // A script has its address in a variable that looks like any other.
        let has_address = given.address || number || self.in_script;
        if !goes_online || !has_address {
            return false;
        }
        let mut words = Vec::new();
        flatten(&command.items[at + 1..], &mut words);
        if self.is_from_here(&words) {
            return false;
        }
        flow.fetched = true;
        if command.speaks() {
            return true;
        }
        self.found.fetches = true;
        self.found.odd_address |= number
            || command
                .after(at)
                .any(|word| is_address(&word.text) && is_odd(&word.text));
        self.found.short_address |= command
            .after(at)
            .any(|word| SHORTENERS.contains(&authority(&word.text).1));
        let address = words.iter().find(|word| is_address(&word.text));
        let address = address.map_or("", |word| word.text.as_str());
        // What `-o $(…)` names is not known.
        let is_plain = |item: &&Item| !matches!(item, Item::Group(sub) if matches!(sub.open, Open::Dollar | Open::Tick));
        let mut plain = Vec::new();
        for item in command.items[at + 1..].iter().filter(is_plain) {
            flatten(std::slice::from_ref(item), &mut plain);
        }
        match target(name, &plain) {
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
        let evaluates = if self.in_script {
            self.is_eval(command)
        } else {
            let mut names = command.names.iter();
            names.any(|(at, name)| self.runs_text(command, *at, name))
        };
        if !evaluates && !command.known().any(creates) {
            return;
        }
        self.found.runs_text = true;
        self.run_flow(given);
        if command.has(&["iex", "invoke-expression"]) {
            self.run_flow(stdin);
        }
    }

    fn hidden_names(&mut self, command: &Command) {
        let is_split = |word: &Word| !word.cuts.is_empty() && is_known(name_of(&word.text));
        self.found.hides |= command.known().any(is_split);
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
                let made = made.filter(|flow| flow.encoded && !flow.coded);
                self.found.runs |= made.is_some_and(|flow| flow.fetched);
                self.found.hides |= made.is_none_or(|flow| flow.veiled);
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
        self.found.hides |= renames || is_sliced || no_space;

        let Some(Item::Group(sub)) = command.items.get(command.first) else {
            let first = text_at(&command.words, command.first);
            let has_more = command.words.len() > command.first + 1;
            self.found.hides |= has_more
                && !self.in_text
                && !self.in_script
                && (is_pieces(first) || is_pattern(first));
            return;
        };
        // `&(gcm i*x)` finds the program by a pattern.
        let words = sub.words();
        let finds = ["gcm", "get-command", "gal", "get-alias"];
        self.found.hides |= command.called
            && words.iter().any(|word| finds.contains(&word.text.as_str()))
            && words.iter().any(|word| word.text.contains('*'));
    }

    /// Programs that take an address and run what is there.
    fn addresses(&mut self, command: &Command) {
        for (at, name) in &command.names {
            if RUN_ADDRESSES.contains(name) {
                for word in command.after(*at) {
                    let text = word.text.as_str();
                    self.found.hides |=
                        text.starts_with("javascript:") || text.starts_with("vbscript:");
                    if text.contains("://") {
                        self.found.runs |= is_address(text) && !is_local(text);
                        break;
                    }
                    if !is_flag(text) && !matches!(text, "run" | "os" | "process" | "get") {
                        break;
                    }
                }
            } else if STARTERS.contains(name) && *at == command.first {
                self.found.program |= command
                    .after(*at)
                    .filter(|word| word.text.contains("://") && !is_local(&word.text))
                    .any(|word| is_program(path_of(&word.text)));
            }
        }
        let starts = |name: &str| {
            SHELLS.contains(&name) || STARTERS.contains(&name) || RUN_ADDRESSES.contains(&name)
        };
        let is_started = command.names.iter().any(|(_, name)| starts(name));
        self.found.runs |= command.words.iter().enumerate().any(|(at, word)| {
            let Some(rest) = word.and_then(|word| word.text.strip_prefix("\\\\")) else {
                return false;
            };
            let computer = rest.split('\\').next().unwrap_or(rest);
            (at == command.first || is_started)
                && (computer.contains('@') || computer.trim_matches('.').contains('.'))
                && !computer.ends_with("localhost")
                && rest.contains('\\')
                && is_program(rest)
        });
    }

    fn protection(&mut self, command: &Command) {
        let has = |wanted: &[&str]| command.has(wanted);
        let says = |wanted: &[&str]| command.says(wanted);
        let mentions = |part: &str| command.mentions(part);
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
            && (mentions("smartscreen")
                || mentions("disableantispyware")
                || mentions("disablerealtimemonitoring")
                || mentions("enablelua"));
        let script_check = mentions("amsiutils") || mentions("amsiinitfailed");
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
                let removes = flags.contains('d') && mentions("quarantine");
                flags.len() <= 3 && (flags.contains('c') || removes)
            });
        let gatekeeper = has(&["spctl"]) && (mentions("-disable") || says(&["--add"]));
        self.found.unprotects |=
            defender || registry || script_check || service || firewall || quarantine || gatekeeper;

        let policy = has(&["set-executionpolicy"]) || flagged(&["-ex", "-ep"]);
        self.found.bypass |=
            (policy && says(&["bypass", "unrestricted"])) || has(&["unblock-file"]);
    }

    /// `read` and `mapfile` give names what they get.
    fn reads_names(&mut self, command: &Command, given: &Flow, stdin: &Flow) {
        let is_read = |name: &str| matches!(name, "read" | "mapfile" | "readarray");
        let mut names = command.names.iter();
        let Some((at, _)) = names.find(|(at, name)| is_read(name) && *at <= command.first + 2)
        else {
            return;
        };
        let mut flow = given.quiet();
        flow.add(stdin);
        if !flow.is_open() {
            return;
        }
        let words = command.after(*at).take_while(|word| word.text != "<");
        for word in words.filter(|word| !is_flag(&word.text)) {
            let value = Value {
                flow: flow.quiet(),
                by_shell: true,
                ..Value::default()
            };
            self.values.insert(word.text.clone(), value);
        }
    }

    fn sockets(&mut self, command: &Command, stdin: &Flow, flow: &mut Flow) {
        let name = match self.in_script && !command.names_program() {
            true => "",
            false => command.name,
        };
        let is_netcat = matches!(name, "nc" | "ncat" | "netcat");
        let has_socket = command.mentions("/dev/tcp/");
        let gives_shell = command.has(&SHELLS)
            && command.known().any(|word| {
                let flags = word.text.strip_prefix('-').unwrap_or("");
                flags.len() <= 5 && flags.ends_with(['e', 'c'])
            });
        self.found.hands_over |= (is_netcat && (stdin.shell || gives_shell))
            || (has_socket && command.has(&SHELLS) && command.says(&["-i"]))
            || (name == "socat" && command.mentions("exec:") && command.mentions("tcp"));
        flow.fetched |= is_netcat
            || has_socket
            || (name == "ssh" && !goes_to_known(command))
            || matches!(
                name,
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
            "rev" => stdin.said.is_some(),
            "tr" => stdin.said.is_some() && command.after(command.first).any(changes_letters),
            "python" | "py" => command.says(&["base64"]) && flagged('d'),
            "perl" | "awk" | "gawk" | "ruby" => command.mentions("chr("),
            "printf" | "echo" => command.known().any(|word| has_octal(&word.text)),
            _ => false,
        };
        self.found.hides |= command.name == "certutil"
            && command.mentions("decode")
            && command.known().any(|word| is_program(&word.text));

        let is_redirect = |at: &usize| text_at(&command.words, *at) == ">";
        let redirect = (command.first..command.words.len()).find(is_redirect);
        let put = put_by(command);
        let file = match redirect {
            Some(at) => command.after(at).find(|word| !is_flag(&word.text)),
            None => put.as_ref().and_then(|put| put.file),
        };
        let is_download = (fetched
            || stdin.fetched
            || (flow.fetched && puts_given(command, redirect, put.as_ref())))
            && !command.speaks();
        if let Some(file) = file
            && is_download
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
        flow.coded |= stdin.coded;
        flow.holds.add(stdin.holds);
        flow.said = match command.name {
            "echo" | "printf" | "write-output" => {
                let said = command.after(command.first).map(|word| word.raw.as_str());
                let mut text = said.collect::<Vec<_>>().join(" ");
                // Whether `echo` shows escapes as what they spell depends on the shell.
                if let Some(shown) = spelled(&text) {
                    text.push('\n');
                    text.push_str(&shown);
                }
                Some(Body {
                    text,
                    expands: false,
                })
            }
            "cat" | "gc" | "get-content" | "type" | "tee" => {
                let mut items = command.items.iter();
                let body = items.find_map(|item| match item {
                    Item::Body(body) => Some(body.clone()),
                    _ => None,
                });
                let shown = |study: &Self| match command.name {
                    "tee" => stdin.said.clone(),
                    _ => study.shown(command),
                };
                body.or_else(|| shown(self))
            }
            _ => match (put, command.items) {
                (Some(put), _) => put.text.map(said_by).or(stdin.said),
                (None, [Item::Word(word)]) if word.quoted && !command.called => Some(said_by(word)),
                _ => None,
            },
        };
        if matches!(command.name, "cat" | "gc" | "get-content" | "type") {
            let shown = command.after(command.first).next();
            flow.file = shown.map(|word| file_of(&word.text).to_string());
        }
        if let Some(file) = file
            && !is_download
            && !self.in_script
        {
            let said = flow.said.take();
            self.written(&file.text, said, depth);
            self.hold(&file.text, flow.holds);
        }
        // What goes into a cron table runs without anybody starting it.
        let is_started =
            !self.in_script || (command.names_program() && self.starting != Starts::Nothing);
        let is_timed = (is_started && matches!(command.name, "at" | "batch"))
            || (command.name == "crontab" && command.says(&["-"]));
        if is_timed {
            self.run_flow(flow);
        }
    }

    /// Reads the texts of a script's statement for commands.
    fn script_texts(&mut self, command: &Command, given: &mut Flow, depth: usize) {
        if command.speaks() || self.in_pattern {
            return;
        }
        // Bun's $`…` runs its text.
        let is_tag = |word: &Word| !word.quoted && (word.text == "$" || word.text.ends_with(".$"));
        let outer = self.starting;
        if self.language == Language::Js && command.known().any(is_tag) {
            self.starting = Starts::Shell;
        }
        // Ruby and Perl call without brackets too, as in `system "ls"`.
        let is_bare = |pair: &[Item]| {
            matches!(pair,
            [Item::Word(function), Item::Word(text)] if !function.quoted && text.quoted)
        };
        if let Some(at) = command.items.windows(2).position(is_bare) {
            let mut words = Vec::new();
            flatten(&command.items[at + 1..], &mut words);
            self.starting = self.starts_texts(command, at, &words);
        }
        let is_run = self.starting == Starts::Shell;
        let mut texts = self.texts(command.items);
        // A raw text keeps its escapes, and any other holds what they spell.
        let shown = texts
            .iter()
            .filter_map(|(text, is_filled)| Some((spelled(text)?, *is_filled)));
        let shown: Vec<_> = shown.collect();
        texts.extend(shown);
        for (text, is_filled) in texts {
            let has_space = text.contains(char::is_whitespace);
            let is_pattern = !has_space && !text.contains("$ifs") && !text.contains("://");
            if !text.contains([' ', '|', '(', ';', '$']) || (is_pattern && !is_run) {
                continue;
            }
            if self.starting == Starts::Nothing && !self.is_prose {
                let holds = self.if_run(&text, depth);
                given.holds.add(holds);
                self.script_holds.add(holds);
                continue;
            }
            let outer = self.in_text;
            self.in_text |= is_filled;
            // The text knows what the script filled in, and gives the script no names of its own.
            let known = self.values_in(&text);
            let names = std::mem::replace(&mut self.values, known);
            if text.contains(script::ENCODED) {
                let flow = Flow {
                    encoded: true,
                    ..Flow::default()
                };
                let value = Value {
                    flow,
                    ..Value::default()
                };
                self.values.insert(script::ENCODED.into(), value);
            }
            self.nested(&text, &Flow::default(), depth, is_run);
            self.values = names;
            self.in_text = outer;
        }
        self.starting = outer;
    }
}

/// Whether text handed to `command` in a pipe is run line by line, as `xargs sh -c` and
/// `. /dev/stdin` do.
fn runs_lines(command: &Command) -> bool {
    if command.says(&["/dev/stdin"]) && matches!(text_at(&command.words, 0), "." | "source") {
        return true;
    }
    let mut before = command.words[..command.first].iter().flatten();
    if !(command.is_shell() && before.any(|word| word.text == "xargs")) {
        return false;
    }
    let mut after = command.after(command.first);
    let has_code = after.any(|word| is_code_flag(command.name, &word.text));
    let given = ["{}", "$0", "$1", "$@", "$*", "eval "];
    has_code
        && after.next().is_none_or(|code| {
            given
                .iter()
                .any(|start| code.text.trim_start().starts_with(start))
        })
}

/// Where the script stands that the shell at `shell` runs, unless it runs code from its flags.
fn script_of(command: &Command, shell: usize) -> Option<usize> {
    let name = name_of(text_at(&command.words, shell));
    let is_file = |text: &str| is_program(text) || SCRIPT_FILES.contains(&ending(text));
    let is_end = |at: &usize| {
        let text = text_at(&command.words, *at);
        is_code_flag(name, text) || is_file(text)
    };
    let end = (shell + 1..command.words.len()).find(is_end)?;
    (SHELLS.contains(&name) && is_file(text_at(&command.words, end))).then_some(end)
}

/// Whether `program` takes what comes after `flag` for code, as in `bash -lc` and `node --print`.
fn is_code_flag(program: &str, flag: &str) -> bool {
    let ends: &[char] = match INTERPRETERS.contains(&program) {
        true => &['c', 'e', 'r', 'p'],
        false => &['c'],
    };
    let letters = flag.strip_prefix('-').unwrap_or("");
    let is_short = letters.len() <= 3 && letters.chars().all(|c| c.is_ascii_alphabetic());
    (is_short && letters.ends_with(ends))
        || matches!(
            flag,
            "-command" | "--command" | "--eval" | "--print" | "--run" | "/c" | "/k"
        )
}

/// Whether the word before `at` says that code comes, by the last program before that.
fn is_after_code_flag(command: &Command, at: usize) -> bool {
    let before = command.readers.partition_point(|(by, _)| *by + 1 < at);
    let program = command.readers[..before].last();
    let program = program.map_or(command.name, |(_, name)| *name);
    at > 0 && is_code_flag(program, text_at(&command.words, at - 1))
}

fn said_by(word: &Word) -> Body {
    Body {
        text: word.raw.clone(),
        expands: false,
    }
}

/// What a command that writes a file is given for it.
struct Put<'a> {
    file: Option<&'a Word>,
    text: Option<&'a Word>,
    /// The text comes from a bracket.
    is_made: bool,
}

fn is_bracket(item: &Item) -> bool {
    matches!(item, Item::Group(sub) if matches!(sub.open, Open::Round | Open::Dollar))
}

/// The file that `tee` or a command of PowerShell's writes, and the text that it is given for it.
fn put_by<'a>(command: &Command<'a>) -> Option<Put<'a>> {
    let by_method = command.items.windows(2).find_map(|pair| match pair {
        [Item::Word(method), Item::Group(sub)]
            if ["::writealltext", "::writeallbytes", "::appendalltext"]
                .iter()
                .any(|end| method.text.ends_with(end)) =>
        {
            Some(sub)
        }
        _ => None,
    });
    if let Some(sub) = by_method {
        let words = sub.words();
        let mut items = sub
            .inside
            .iter()
            .flat_map(|segment| segment.items.iter().skip(1));
        return Some(Put {
            file: words.first().copied(),
            text: words.get(1).copied(),
            is_made: items.any(is_bracket),
        });
    }
    let writes = [
        "tee",
        "out-file",
        "set-content",
        "add-content",
        "sc",
        "new-item",
        "ni",
    ];
    if !writes.contains(&command.name) {
        return None;
    }
    let (mut file, mut text, mut plain) = (None, None, Vec::new());
    let mut items = command.items.iter().skip(command.first + 1);
    while let Some(item) = items.next() {
        match word_of(item).map_or("", |word| word.text.as_str()) {
            "-path" | "-filepath" | "-literalpath" => file = items.next(),
            "-value" | "-inputobject" => text = items.next(),
            "-encoding" | "-itemtype" | "-width" => {
                items.next();
            }
            flag if is_flag(flag) => {}
            _ if is_glued(item) => {}
            _ => plain.push(item),
        }
    }
    let mut plain = plain.into_iter();
    let file = file.or_else(|| plain.next());
    let text = text.or_else(|| plain.next());
    Some(Put {
        file: file.and_then(|item| word_of(item).or_else(|| file_in_bracket(item))),
        text: text.and_then(word_of),
        is_made: text.is_some_and(|item| word_of(item).is_none() && is_bracket(item)),
    })
}

/// The file's name in `(Join-Path $folder 'a.txt')`.
fn file_in_bracket(item: &Item) -> Option<&Word> {
    let mut words = Vec::new();
    flatten(std::slice::from_ref(item), &mut words);
    words
        .into_iter()
        .rfind(|word| !ending(&word.text).is_empty())
}

/// Whether a command puts into its file what a bracket or a variable gives it as it is, as in
/// `Set-Content a (irm …)` and `(irm …) > a`, and not only in a text of its own.
fn puts_given(command: &Command, redirect: Option<usize>, put: Option<&Put>) -> bool {
    let is_plain = |word: &Word| is_variable(&word.text) && !word.text.contains(' ');
    if redirect.is_some() {
        let first = command.items.first();
        return first.is_some_and(|item| is_bracket(item) || word_of(item).is_some_and(is_plain));
    }
    put.is_some_and(|put| put.is_made || put.text.is_some_and(is_plain))
}

/// Whether two or more texts become one, as in `'i','ex' -join ''`.
fn joins_pieces(command: &Command) -> bool {
    let is_join = |item: &Item| matches!(item, Item::Word(word) if !word.quoted && word.text.starts_with("-join"));
    let Some(at) = command.items.iter().position(is_join) else {
        return false;
    };
    let mut words = Vec::new();
    flatten(&command.items[..at], &mut words);
    // What comes after `-join` is only put between, unless nothing comes before it.
    let is_between = !words.is_empty();
    let rest = &command.items[at + 1..];
    let rest = match rest.first() {
        Some(Item::Word(_)) if is_between => &rest[1..],
        _ => rest,
    };
    flatten(rest, &mut words);
    let is_piece = |word: &&&Word| word.quoted && !word.text.is_empty();
    words.iter().filter(is_piece).count() >= 2
}

/// Whether a text is a script already in Base64 as PowerShell takes it: every other byte of that is
/// zero, which makes many an `A`.
fn is_coded(text: &str) -> bool {
    const SHORTEST: usize = 16;
    let is_part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=');
    let mut runs = text.split(|c| !is_part(c));
    runs.any(|run| run.len() >= SHORTEST && run.matches('A').count() * 6 >= run.len())
}

/// Whether `tr` takes or gives letters for this, and not only lines and signs.
fn changes_letters(word: &Word) -> bool {
    let text = ["\\n", "\\r", "\\t"]
        .iter()
        .fold(word.text.clone(), |text, blank| text.replace(blank, ""));
    !is_flag(&text) && text.contains(char::is_alphanumeric)
}

/// Whether a text spells three or more letters as `\150`.
fn has_octal(text: &str) -> bool {
    let is_octal = |part: &&str| {
        let digits = part.chars().take_while(|c| c.is_digit(8)).count();
        digits >= 2
    };
    text.split('\\').skip(1).filter(is_octal).count() >= 3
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
mod tests;
