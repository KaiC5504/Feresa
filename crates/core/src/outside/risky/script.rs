//! Reads a script for an interpreter by the rules of its own language, so that its quotes, `|` and
//! names are not taken for a shell's.

use super::{
    Body, Command, Flow, Frame, INTERPRETERS, Item, MAX_NESTED, MAX_QUOTED, Open, SHELLS, Segment,
    Study, Value, Word, close, flatten, fold, is_invisible, is_program, name_of, text_at,
};

/// Parts of a word that can start a program, or find something that does.
const CAN_RUN: [&str; 12] = [
    "exec",
    "eval",
    "system",
    "subprocess",
    "popen",
    "child_process",
    "spawn",
    "pty",
    "runin",
    "getattr",
    "__import__",
    "importlib",
];
/// These give their whole text to a shell.
const RUN_COMMANDS: [&str; 4] = ["os.system", "os.popen", "child_process", "execsync"];

fn is_js(name: &str) -> bool {
    matches!(name, "node" | "bun" | "deno")
}

/// The interpreter that reads what `command` is given, unless a shell reads it.
pub(super) fn interpreter<'a>(command: &Command<'a>) -> Option<&'a str> {
    if INTERPRETERS.contains(&command.name) {
        return Some(command.name);
    }
    if command.has(&SHELLS) || command.has(&["iex", "invoke-expression", "eval"]) {
        return None;
    }
    let mut names = command.names.iter();
    let (at, name) = names.find(|(_, name)| INTERPRETERS.contains(name))?;
    // The word after `ssh` may as well be the name of a computer.
    let is_sure = !command.has(&["ssh", "wsl"]) || text_at(&command.words, at + 1) == "-";
    is_sure.then_some(*name)
}

impl Study {
    pub(super) fn script(&mut self, name: &str, body: &Body, depth: usize, makes_program: bool) {
        let code = body.text.as_str();
        // The shell runs these before the interpreter sees the script.
        let is_filled_in = body.expands && (code.contains("$(") || code.contains('`'));
        // Perl, Ruby and the like have a shell's quotes and backticks of their own.
        let is_shell_like = !is_js(name) && !matches!(name, "python" | "py") && {
            let code = code.to_ascii_lowercase();
            let signs = ["`", "%x", "qx", "shell", "passthru", "open"];
            CAN_RUN.iter().chain(&signs).any(|sign| code.contains(sign))
        };
        if is_filled_in || is_shell_like {
            self.nested(code, &Flow::default(), depth, true);
            return;
        }
        if depth >= MAX_QUOTED {
            return;
        }
        let segments = lex(code, is_js(name));
        let mut words = Vec::new();
        for segment in &segments {
            flatten(&segment.items, &mut words);
        }
        let runs_texts = makes_program
            || words.iter().any(|word| {
                let text = word.text.as_str();
                let is_name = !word.quoted || !text.contains(' ');
                let can_run = text == "$" || CAN_RUN.iter().any(|part| text.contains(part));
                is_name && (can_run || (word.quoted && is_program(text)))
            });
        let outer = self.script.replace(runs_texts);
        self.run(&segments, &Flow::default(), depth + 1, false);
        self.script = outer;
    }

    /// A text in a script, which is a command only where the script can run one.
    pub(super) fn script_text(&mut self, word: &Word, depth: usize) {
        let text = word.text.as_str();
        // `ssh|python` is a pattern: a command gives its programs something to work on.
        let is_command =
            text.contains(char::is_whitespace) || text.contains("$ifs") || text.contains("://");
        if word.quoted && is_command && self.script == Some(true) {
            self.nested(&word.raw, &Flow::default(), depth, false);
        }
    }

    /// What one statement does with a text that it, or one before it, got online or decoded.
    pub(super) fn statement(&mut self, command: &Command, flow: &Flow) {
        if !(flow.fetched || flow.veiled) {
            return;
        }
        for pair in command.words.windows(2) {
            if let [Some(before), Some(name)] = pair
                && before.text == "as"
            {
                let value = Value {
                    flow: flow.quiet(),
                    text: String::new(),
                    by_shell: true,
                };
                self.values.insert(name.text.clone(), value);
            }
        }
        if !flow.fetched {
            return;
        }
        let mut inside = Vec::new();
        flatten(command.items, &mut inside);
        let takes_command = || {
            let mut words = inside.iter();
            words.any(|word| matches!(word.text.as_str(), "shell" | "-c" | "-command"))
        };
        self.runs |= inside
            .iter()
            .any(|word| !word.quoted && name_of(&word.text) == "eval")
            || command.known().any(|word| {
                let has = |part: &str| word.text.contains(part);
                !word.quoted
                    && (RUN_COMMANDS.iter().any(|part| has(part))
                        || ((has("subprocess") || has("spawn")) && takes_command()))
            });
    }
}

/// The statements of a script, each as a segment.
fn lex(code: &str, is_js: bool) -> Vec<Segment> {
    let chars: Vec<char> = code
        .replace("\r\n", "\n")
        .chars()
        .filter(|&c| !is_invisible(c))
        .collect();
    let mut stack = vec![Frame::default()];
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        let next = chars.get(at + 1).copied().unwrap_or('\n');
        let before = if at == 0 { '\n' } else { chars[at - 1] };
        let is_deep = stack.len() >= MAX_NESTED;
        let top = stack.len() - 1;
        let frame = &mut stack[top];
        at += 1;
        match c {
            '#' if !is_js => at = line_end(&chars, at),
            '/' if is_js && next == '/' && before != '\\' => at = line_end(&chars, at),
            '\'' | '"' | '`' => at = literal(&chars, at - 1, frame, is_js),
            '\\' if next == '\n' => at += 1,
            '\n' => {
                let mut rest = chars[at..].iter();
                let goes_on = is_js && rest.find(|c| !c.is_whitespace()) == Some(&'.');
                let waits = frame.now.sets.is_some() && frame.now.items.is_empty();
                if goes_on || (waits && frame.word.is_none()) {
                    frame.end_word();
                } else {
                    frame.end_segment(false, false);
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
            '=' if !matches!(next, '=' | '>') && !"=!<>+-*/%|&^:".contains(before) => {
                assign(frame);
            }
            c if c.is_alphanumeric() || matches!(c, '_' | '.' | '$' | '@') => frame.word().push(c),
            _ => frame.end_word(),
        }
    }
    while stack.len() > 1 {
        fold(&mut stack);
    }
    let mut frame = stack.pop().unwrap_or_default();
    frame.end_segment(false, false);
    frame.done
}

fn line_end(chars: &[char], at: usize) -> usize {
    let length = chars[at..].iter().position(|&c| c == '\n');
    length.map_or(chars.len(), |length| at + length)
}

fn assign(frame: &mut Frame) {
    frame.end_word();
    // `f(name=value)` gives the value to `f`.
    if frame.open == Some(Open::Round) || frame.now.sets.is_some() {
        return;
    }
    let is_keyword = |item: &Item| matches!(item, Item::Word(word) if matches!(word.text.as_str(), "const" | "let" | "var"));
    let name = match frame.now.items.as_slice() {
        [Item::Word(name)] => name,
        [keyword, Item::Word(name)] if is_keyword(keyword) => name,
        _ => return,
    };
    if !name.quoted && name.text.chars().all(|c| c.is_alphanumeric() || c == '_') {
        frame.now.sets = Some(name.text.clone());
        frame.now.items.clear();
    }
}

/// Reads the text whose quote is at `at`, with those joined to it, and says where the code goes on.
fn literal(chars: &[char], at: usize, frame: &mut Frame, is_js: bool) -> usize {
    let prefix = frame.word.as_ref().map_or("", |word| word.text.as_str());
    let is_prefix = !is_js && prefix.len() <= 2 && prefix.chars().all(|c| "rbfu".contains(c));
    let mut is_raw = is_prefix && prefix.contains('r');
    if is_prefix {
        frame.word = None;
    } else {
        frame.end_word();
    }
    let Some((text, mut end)) = quoted(chars, at, is_js, is_raw) else {
        return at + 1;
    };
    let word = frame.word();
    word.quoted = true;
    text.chars().for_each(|c| word.push(c));
    let in_brackets = frame.open == Some(Open::Round);
    let skip = |from: usize| {
        let is_blank = |c: &&char| **c == ' ' || (in_brackets && c.is_whitespace());
        from + chars[from..].iter().take_while(is_blank).count()
    };
    loop {
        let mut from = skip(end);
        if chars.get(from) == Some(&'+') {
            from = skip(from + 1);
        } else if is_js {
            break;
        }
        if !is_js {
            let letters = chars[from..].iter().take(3);
            let length = letters.take_while(|c| "rbfuRBFU".contains(**c)).count();
            is_raw = chars[from..from + length].iter().any(|c| "rR".contains(*c));
            from += length;
        }
        if !matches!(chars.get(from), Some('\'' | '"' | '`')) {
            break;
        }
        let Some((text, after)) = quoted(chars, from, is_js, is_raw) else {
            break;
        };
        let word = frame.word();
        word.cut();
        text.chars().for_each(|c| word.push(c));
        end = after;
    }
    frame.end_word();
    if chars.get(end) == Some(&'.') {
        // A method of the text, which `Study::word` knows by the quotes.
        frame.word().quoted = true;
    }
    end
}

/// The text in the quotes at `at` and where they end. One that stays open is only an apostrophe,
/// unless it may go over several lines.
fn quoted(chars: &[char], at: usize, is_js: bool, is_raw: bool) -> Option<(String, usize)> {
    let quote = chars[at];
    let is_triple = !is_js && quote != '`' && chars[at + 1..].starts_with(&[quote, quote]);
    let has_lines = is_triple || quote == '`';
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
            return Some((text, from + 1));
        } else if c == quote && chars[from + 1..].starts_with(&[quote, quote]) {
            return Some((text, from + 3));
        } else if c == '\n' && !has_lines {
            return None;
        } else {
            text.push(c);
            from += 1;
        }
    }
    has_lines.then_some((text, chars.len()))
}
