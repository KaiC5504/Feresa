/// The `KeyboardEvent.code` of a key that is Feresa's while a page has the keyboard. Goes by the
/// key's place, as the interface's own shortcuts do.
pub fn feresas(scan_code: u32, ctrl: bool, shift: bool, alt: bool) -> Option<&'static str> {
    let code = match scan_code {
        0x14 => "KeyT",
        0x11 => "KeyW",
        0x26 => "KeyL",
        0x21 => "KeyF",
        0x31 => "KeyN",
        0x30 => "KeyB",
        0x0f => "Tab",
        0x29 => "Backquote",
        _ => return None,
    };
    is_feresas(code, ctrl, shift, alt).then_some(code)
}

/// The same by the key's `KeyboardEvent.code`.
pub fn is_feresas(code: &str, ctrl: bool, shift: bool, alt: bool) -> bool {
    // Alt Gr is Ctrl and Alt together, and types a character.
    ctrl && !alt
        && match code {
            "KeyT" | "KeyW" | "KeyL" | "KeyF" | "KeyN" | "Backquote" => !shift,
            "KeyB" | "Tab" => true,
            _ => false,
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_that_are_feresas_and_keys_that_are_the_pages() {
        for (scan_code, shift, code) in [
            (0x14, false, "KeyT"),
            (0x11, false, "KeyW"),
            (0x26, false, "KeyL"),
            (0x21, false, "KeyF"),
            (0x31, false, "KeyN"),
            (0x30, false, "KeyB"),
            (0x30, true, "KeyB"),
            (0x0f, false, "Tab"),
            (0x0f, true, "Tab"),
            (0x29, false, "Backquote"),
        ] {
            assert_eq!(feresas(scan_code, true, shift, false), Some(code));
            assert_eq!(feresas(scan_code, false, shift, false), None, "{code}");
            // Alt Gr is Ctrl and Alt together, and types a character.
            assert_eq!(feresas(scan_code, true, shift, true), None, "{code}");
        }
        let (r, t, plus, zero, c, f5, left) = (0x13, 0x14, 0x0d, 0x0b, 0x2e, 0x3f, 0x4b);
        for (scan_code, ctrl, shift, alt) in [
            (r, true, false, false),
            (t, true, true, false),
            (plus, true, false, false),
            (zero, true, false, false),
            (c, true, false, false),
            (f5, false, false, false),
            (left, false, false, true),
        ] {
            assert_eq!(feresas(scan_code, ctrl, shift, alt), None, "{scan_code:#x}");
        }
    }
}
