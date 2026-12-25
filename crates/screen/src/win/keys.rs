//! Keys by their place on the keyboard, as the scan codes Windows knows them by.

/// The scan code of a `KeyboardEvent`'s `code`, and whether it is one of the extended ones.
pub(super) fn scan_of(code: &str) -> Option<(u16, bool)> {
    const LETTERS: [u16; 26] = [
        0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18,
        0x19, 0x10, 0x13, 0x1f, 0x14, 0x16, 0x2f, 0x11, 0x2d, 0x15, 0x2c,
    ];
    const PAD: [u16; 10] = [0x52, 0x4f, 0x50, 0x51, 0x4b, 0x4c, 0x4d, 0x47, 0x48, 0x49];
    let digit = |text: &str| match text.as_bytes() {
        [c @ b'0'..=b'9'] => Some(usize::from(c - b'0')),
        _ => None,
    };
    if let Some([c @ b'A'..=b'Z']) = code.strip_prefix("Key").map(str::as_bytes) {
        return Some((LETTERS[usize::from(c - b'A')], false));
    }
    if let Some(n) = code.strip_prefix("Digit").and_then(digit) {
        return Some((if n == 0 { 0x0b } else { n as u16 + 1 }, false));
    }
    if let Some(n) = code.strip_prefix("Numpad").and_then(digit) {
        return Some((PAD[n], false));
    }
    if let Some(n) = code.strip_prefix('F').and_then(|n| n.parse::<u16>().ok()) {
        return match n {
            1..=10 => Some((0x3a + n, false)),
            11 | 12 => Some((0x57 + n - 11, false)),
            13..=23 => Some((0x64 + n - 13, false)),
            24 => Some((0x76, false)),
            _ => None,
        };
    }
    Some(match code {
        "Escape" => (0x01, false),
        "Minus" => (0x0c, false),
        "Equal" => (0x0d, false),
        "Backspace" => (0x0e, false),
        "Tab" => (0x0f, false),
        "BracketLeft" => (0x1a, false),
        "BracketRight" => (0x1b, false),
        "Enter" => (0x1c, false),
        "ControlLeft" => (0x1d, false),
        "Semicolon" => (0x27, false),
        "Quote" => (0x28, false),
        "Backquote" => (0x29, false),
        "ShiftLeft" => (0x2a, false),
        "Backslash" | "IntlHash" => (0x2b, false),
        "Comma" => (0x33, false),
        "Period" => (0x34, false),
        "Slash" => (0x35, false),
        "ShiftRight" => (0x36, false),
        "NumpadMultiply" => (0x37, false),
        "AltLeft" => (0x38, false),
        "Space" => (0x39, false),
        "CapsLock" => (0x3a, false),
        "Pause" => (0x45, false),
        "ScrollLock" => (0x46, false),
        "NumpadSubtract" => (0x4a, false),
        "NumpadAdd" => (0x4e, false),
        "NumpadDecimal" => (0x53, false),
        "IntlBackslash" => (0x56, false),
        "NumpadEqual" => (0x59, false),
        "KanaMode" => (0x70, false),
        "IntlRo" => (0x73, false),
        "Convert" => (0x79, false),
        "NonConvert" => (0x7b, false),
        "IntlYen" => (0x7d, false),
        "NumpadEnter" => (0x1c, true),
        "ControlRight" => (0x1d, true),
        "NumpadDivide" => (0x35, true),
        "PrintScreen" => (0x37, true),
        "AltRight" => (0x38, true),
        "NumLock" => (0x45, true),
        "Home" => (0x47, true),
        "ArrowUp" => (0x48, true),
        "PageUp" => (0x49, true),
        "ArrowLeft" => (0x4b, true),
        "ArrowRight" => (0x4d, true),
        "End" => (0x4f, true),
        "ArrowDown" => (0x50, true),
        "PageDown" => (0x51, true),
        "Insert" => (0x52, true),
        "Delete" => (0x53, true),
        "MetaLeft" => (0x5b, true),
        "MetaRight" => (0x5c, true),
        "ContextMenu" => (0x5d, true),
        "AudioVolumeMute" => (0x20, true),
        "AudioVolumeDown" => (0x2e, true),
        "AudioVolumeUp" => (0x30, true),
        "MediaPlayPause" => (0x22, true),
        "MediaTrackNext" => (0x19, true),
        "MediaTrackPrevious" => (0x10, true),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::scan_of;

    #[test]
    fn keys_are_known_by_their_place() {
        for (code, scan) in [
            ("KeyA", (0x1e, false)),
            ("KeyZ", (0x2c, false)),
            ("Digit1", (0x02, false)),
            ("Digit0", (0x0b, false)),
            ("F1", (0x3b, false)),
            ("F10", (0x44, false)),
            ("F12", (0x58, false)),
            ("Numpad7", (0x47, false)),
            ("Home", (0x47, true)),
            ("ControlRight", (0x1d, true)),
        ] {
            assert_eq!(scan_of(code), Some(scan), "{code}");
        }
        for code in [
            "", "Key", "Keya", "KeyAB", "Digit12", "F0", "F25", "Fn", "Nonsense",
        ] {
            assert_eq!(scan_of(code), None, "{code}");
        }
    }
}
