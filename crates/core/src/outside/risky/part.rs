use super::{is_invisible, risky_to_run};

const LONGEST: usize = 200;

/// The shortest run of the command's lines and steps that is risky for the same reason, on one
/// line for a card.
pub(crate) fn risky_part(command: &str, reason: &str) -> String {
    let is_risky = |text: &str| risky_to_run(text).contains(&reason);
    let mut ends = vec![0];
    for (at, c) in command.char_indices() {
        let is_second = command[..at].ends_with(c);
        if matches!(c, '\n' | ';') || (matches!(c, '&' | '|') && is_second) {
            ends.push(at + 1);
        }
    }
    ends.push(command.len());
    // What `last` ends is always risky, and what `first` starts, so both end where it still is.
    let (mut none, mut last) = (0, ends.len() - 1);
    while last - none > 1 {
        let middle = usize::midpoint(none, last);
        match is_risky(&command[..ends[middle]]) {
            true => last = middle,
            false => none = middle,
        }
    }
    let (mut first, mut none) = (0, last);
    while none - first > 1 {
        let middle = usize::midpoint(first, none);
        match is_risky(&command[ends[middle]..ends[last]]) {
            true => first = middle,
            false => none = middle,
        }
    }
    shown(&command[ends[first]..ends[last]])
}

fn shown(part: &str) -> String {
    let words: Vec<&str> = part.split_whitespace().collect();
    let words = words.join(" ");
    let words = words.trim_end_matches([';', '&', '|', ' ']);
    let clean = words
        .chars()
        .filter(|c| !c.is_control() && !is_invisible(*c));
    let mut shown: String = clean.clone().take(LONGEST).collect();
    if clean.count() > LONGEST {
        shown.push('…');
    }
    shown
}
