//! The keys Claude may press in a page, as the DevTools protocol wants them.

use serde_json::{Value, json};

const ALT: u32 = 1;
const CTRL: u32 = 2;
const META: u32 = 4;
const SHIFT: u32 = 8;

/// The browser's own windows, which only the owner could close, and the owner's clipboard.
const REFUSED: [(u32, &str); 15] = [
    (CTRL, "p"),
    (CTRL, "s"),
    (CTRL, "o"),
    (CTRL, "u"),
    (CTRL, "j"),
    (CTRL, "c"),
    (CTRL, "x"),
    (CTRL, "v"),
    (CTRL, "Insert"),
    (SHIFT, "Insert"),
    (SHIFT, "Delete"),
    (CTRL | SHIFT, "i"),
    (CTRL | SHIFT, "j"),
    (CTRL | SHIFT, "v"),
    (0, "F12"),
];

/// The events of pressing `written`, like `Enter` or `Ctrl+Shift+A`.
pub fn press(written: &str) -> Result<[Value; 2], String> {
    let unknown = || format!("{written} is not a key. Keys are like Enter, Escape, a or Ctrl+A.");
    let mut held = 0;
    let mut rest = written.trim();
    while let Some((name, after)) = rest.split_once('+').filter(|(_, after)| !after.is_empty()) {
        held |= match name.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" => CTRL,
            "shift" => SHIFT,
            "alt" => ALT,
            "meta" | "win" | "cmd" => META,
            _ => return Err(unknown()),
        };
        rest = after.trim();
    }
    let (key, code, number) = named(rest).or_else(|| single(rest)).ok_or_else(unknown)?;
    let is_same = |(with, of): &(u32, &str)| *with == held && of.eq_ignore_ascii_case(&key);
    if held & META != 0 || REFUSED.iter().any(is_same) {
        return Err(format!("{written} is not for Claude to press."));
    }
    let text = match key.as_str() {
        _ if held & !SHIFT != 0 => None,
        "Enter" => Some("\r".to_string()),
        _ if key.chars().count() == 1 && held & SHIFT != 0 => Some(key.to_uppercase()),
        _ if key.chars().count() == 1 => Some(key.clone()),
        _ => None,
    };
    let key = match &text {
        Some(text) if key.chars().count() == 1 => text.clone(),
        _ => key,
    };
    let mut down = json!({
        "type": if text.is_some() { "keyDown" } else { "rawKeyDown" },
        "modifiers": held,
        "key": key,
        "code": code,
        "windowsVirtualKeyCode": number,
    });
    let mut up = down.clone();
    up["type"] = "keyUp".into();
    if let Some(text) = text {
        down["text"] = text.into();
    }
    Ok([down, up])
}

fn named(name: &str) -> Option<(String, String, u32)> {
    const NAMES: [(&str, &str, u32); 20] = [
        ("Enter", "Enter", 13),
        ("Return", "Enter", 13),
        ("Tab", "Tab", 9),
        ("Escape", "Escape", 27),
        ("Esc", "Escape", 27),
        ("Backspace", "Backspace", 8),
        ("Delete", "Delete", 46),
        ("Insert", "Insert", 45),
        ("Home", "Home", 36),
        ("End", "End", 35),
        ("PageUp", "PageUp", 33),
        ("PageDown", "PageDown", 34),
        ("ArrowUp", "ArrowUp", 38),
        ("ArrowDown", "ArrowDown", 40),
        ("ArrowLeft", "ArrowLeft", 37),
        ("ArrowRight", "ArrowRight", 39),
        ("Up", "ArrowUp", 38),
        ("Down", "ArrowDown", 40),
        ("Left", "ArrowLeft", 37),
        ("Right", "ArrowRight", 39),
    ];
    if name.eq_ignore_ascii_case("space") {
        return Some((" ".into(), "Space".into(), 32));
    }
    let function = name.strip_prefix(['F', 'f']);
    if let Some(at @ 1..=12) = function.and_then(|at| at.parse::<u32>().ok()) {
        let name = format!("F{at}");
        return Some((name.clone(), name, 111 + at));
    }
    let found = NAMES.iter().find(|(of, ..)| of.eq_ignore_ascii_case(name));
    found.map(|(_, key, number)| (key.to_string(), key.to_string(), *number))
}

fn single(name: &str) -> Option<(String, String, u32)> {
    let mut letters = name.chars();
    let key = letters.next().filter(|_| letters.next().is_none())?;
    let upper = key.to_ascii_uppercase();
    let (code, number) = match upper {
        'A'..='Z' => (format!("Key{upper}"), upper as u32),
        '0'..='9' => (format!("Digit{upper}"), upper as u32),
        _ => (String::new(), 0),
    };
    // As the key alone gives it; Shift makes it large.
    let key = if name.is_ascii() && key.is_ascii_uppercase() {
        key.to_string()
    } else {
        key.to_lowercase().to_string()
    };
    Some((key, code, number))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_types_its_letter_only_without_ctrl() {
        let [down, up] = press("a").unwrap();
        assert_eq!(
            (&down["text"], &down["code"]),
            (&json!("a"), &json!("KeyA"))
        );
        assert_eq!(up["type"], "keyUp");
        let [down, _] = press("Ctrl+A").unwrap();
        assert_eq!(
            (&down["text"], &down["modifiers"]),
            (&Value::Null, &json!(2))
        );
        assert_eq!(press("enter").unwrap()[0]["text"], "\r");
        assert_eq!(press("Shift+b").unwrap()[0]["key"], "B");
        assert_eq!(press("+").unwrap()[0]["text"], "+");
        assert_eq!(press("Ctrl++").unwrap()[0]["key"], "+");
        assert_eq!(press("F5").unwrap()[0]["windowsVirtualKeyCode"], 116);
    }

    #[test]
    fn a_key_that_opens_a_window_or_reaches_the_clipboard_is_refused() {
        for key in [
            "Ctrl+P",
            "control+v",
            "Ctrl+Shift+I",
            "F12",
            "Win+R",
            "Shift+Insert",
        ] {
            assert!(press(key).unwrap_err().contains("not for Claude"), "{key}");
        }
        for key in ["", "Hyper+A", "nothing"] {
            assert!(press(key).is_err(), "{key}");
        }
    }
}
