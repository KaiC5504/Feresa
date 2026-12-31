//! Reads a script for an interpreter by the rules of its own language, so that its quotes, `|` and
//! names are not taken for a shell's.

use std::collections::HashMap;

use super::{
    Body, Command, Flow, Frame, INTERPRETERS, Item, MAX_NESTED, MAX_QUOTED, Open, SHELLS, Segment,
    Study, Sub, Value, close, flatten, fold, is_invisible, name_of, text_at,
};

fn is_js(name: &str) -> bool {
    matches!(name, "node" | "bun" | "deno")
}

/// The interpreter that reads what `command` is given, unless a shell reads it.
pub(super) fn interpreter<'a>(command: &Command<'a>) -> Option<&'a str> {
    let text = |at: usize| text_at(&command.words, at);
    let is_user = |at: usize| at > 0 && matches!(text(at - 1), "-u" | "--user");
    if INTERPRETERS.contains(&command.name) && !is_user(command.first) {
        return Some(command.name);
    }
    if command.has(&SHELLS) || command.has(&["iex", "invoke-expression", "eval"]) {
        return None;
    }
    // Further on, `node` may as well be a user, a computer or a file.
    let mut names = command.names.iter();
    let found = names.find(|(at, name)| {
        let is_started = matches!(text(at + 1), "-" | "-c" | "-e" | "--eval")
            || (*at > 0 && text(at - 1) == "run");
        INTERPRETERS.contains(name) && !is_user(*at) && is_started
    });
    found.map(|(_, name)| *name)
}

impl Study {
    pub(super) fn script(&mut self, name: &str, body: &Body, depth: usize) {
        let code = body.text.as_str();
        // The shell runs these before the interpreter sees the script.
        let is_filled_in = body.expands && (code.contains("$(") || code.contains('`'));
        // Perl, Ruby and the like have a shell's quotes and backticks of their own.
        let is_shell_like = !is_js(name) && !matches!(name, "python" | "py") && {
            let code = code.to_ascii_lowercase();
            let signs = [
                "exec", "eval", "system", "popen", "open3", "spawn", "shell", "passthru", "`",
                "%x", "qx",
            ];
            signs.iter().any(|sign| code.contains(sign))
                || (name == "perl" && code.contains("open") && code.contains('|'))
        };
        if is_filled_in || is_shell_like {
            self.nested(code, &Flow::default(), depth, true);
        } else if depth < MAX_QUOTED {
            let outer = std::mem::replace(&mut self.in_script, true);
            self.run(&lex(code, is_js(name)), &Flow::default(), depth + 1, false);
            self.in_script = outer;
        }
    }

    /// A call of the function at `at`, given `sub`, in which `flow` says what is not the script's own.
    pub(super) fn call(&mut self, command: &Command, at: usize, sub: &Sub, flow: &Flow) {
        let Some(Item::Word(function)) = command.items.get(at) else {
            return;
        };
        if function.quoted || !(flow.fetched || flow.veiled) {
            return;
        }
        let mut words = Vec::new();
        for segment in &sub.inside {
            flatten(&segment.items, &mut words);
        }
        let name = function.text.rsplit('.').next().unwrap_or("");
        let runs = match name {
            "system" | "popen" | "execsync" | "getoutput" | "runinthiscontext" => true,
            "exec" => function.text.contains("child_process"),
            "function" => at > 0 && text_at(&command.words, at - 1) == "new",
            "run" | "call" | "check_call" | "check_output" | "spawn" | "spawnsync" => words
                .iter()
                .any(|word| matches!(word.text.as_str(), "shell" | "-c" | "-command")),
            _ => false,
        };
        // In `'git tag ' + text` and `['curl', address]` the script itself says what runs.
        let names_program = words.first().is_some_and(|word| {
            let program = name_of(word.text.split_whitespace().next().unwrap_or(""));
            word.quoted && !SHELLS.contains(&program) && !INTERPRETERS.contains(&program)
        });
        if runs && !names_program {
            self.runs |= flow.fetched;
            self.hides |= flow.veiled;
        }
    }

    /// What one statement does with a text that it got online or decoded.
    pub(super) fn statement(&mut self, command: &Command, flow: &Flow) {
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
        if flow.fetched {
            let mut words = Vec::new();
            flatten(command.items, &mut words);
            self.runs |= words
                .iter()
                .any(|word| !word.quoted && name_of(&word.text) == "eval");
        }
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
    let mut open_ends = OpenEnds::default();
    // The last sign that is not blank, which tells a pattern from a division.
    let mut last = '\n';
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
        if !c.is_whitespace() {
            last = c;
        }
        match c {
            '#' if !is_js => at = line_end(&chars, at),
            '/' if is_js && next == '/' && before != '\\' => at = line_end(&chars, at),
            '/' if is_js && next == '*' => {
                let mut pairs = chars[at + 1..].windows(2);
                let length = pairs.position(|pair| pair == ['*', '/']);
                at = length.map_or(chars.len(), |length| at + length + 3);
            }
            '/' if is_js && (!is_after_value || follows_return(frame)) => {
                frame.end_word();
                at = open_ends
                    .find('/', at, || pattern_end(&chars, at))
                    .unwrap_or(at);
            }
            '\'' | '"' => at = literal(&chars, at - 1, frame, is_js, &mut open_ends),
            '`' if is_js => at = literal(&chars, at - 1, frame, is_js, &mut open_ends),
            '\\' if next == '\n' => at += 1,
            '\n' => {
                at += chars[at..].iter().take_while(|c| c.is_whitespace()).count();
                let goes_on = is_js && chars.get(at) == Some(&'.');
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

/// Up to where no end was found for each quote, so that the same signs are not searched again and
/// again.
#[derive(Default)]
struct OpenEnds(HashMap<char, usize>);

impl OpenEnds {
    /// `search` says where the end is, or else up to where there is none.
    fn find<T>(
        &mut self,
        quote: char,
        at: usize,
        search: impl FnOnce() -> Result<T, usize>,
    ) -> Option<T> {
        if self.0.get(&quote).is_some_and(|&until| at < until) {
            return None;
        }
        match search() {
            Ok(found) => Some(found),
            Err(until) => {
                self.0.insert(quote, until);
                None
            }
        }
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
fn literal(
    chars: &[char],
    at: usize,
    frame: &mut Frame,
    is_js: bool,
    open_ends: &mut OpenEnds,
) -> usize {
    let prefix = frame.word.as_ref().map_or("", |word| word.text.as_str());
    let is_prefix = !is_js && prefix.len() <= 2 && prefix.chars().all(|c| "rbfu".contains(c));
    let mut is_raw = is_prefix && prefix.contains('r');
    if is_prefix {
        frame.word = None;
    } else {
        frame.end_word();
    }
    let found = open_ends.find(chars[at], at, || quoted(chars, at, is_js, is_raw));
    let Some((text, mut end)) = found else {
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
        let found = open_ends.find(chars[from], from, || quoted(chars, from, is_js, is_raw));
        let Some((text, after)) = found else {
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

/// The text in the quotes at `at` and where they end, or else up to where they stay open: such a
/// quote is only an apostrophe, unless there are three.
fn quoted(chars: &[char], at: usize, is_js: bool, is_raw: bool) -> Result<(String, usize), usize> {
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
