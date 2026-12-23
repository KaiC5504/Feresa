/// Whether a key is Feresa's while a page has the keyboard. Goes by the key's place (`KeyboardEvent.code`), as the
/// interface's own shortcuts do.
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
        for (code, shift) in [
            ("KeyT", false),
            ("KeyW", false),
            ("KeyL", false),
            ("KeyF", false),
            ("KeyN", false),
            ("KeyB", false),
            ("KeyB", true),
            ("Tab", false),
            ("Tab", true),
            ("Backquote", false),
        ] {
            assert!(is_feresas(code, true, shift, false), "{code}");
            assert!(!is_feresas(code, false, shift, false), "{code}");
            // Alt Gr is Ctrl and Alt together, and types a character.
            assert!(!is_feresas(code, true, shift, true), "{code}");
        }
        for (code, ctrl, shift, alt) in [
            ("KeyR", true, false, false),
            ("KeyT", true, true, false),
            ("Equal", true, false, false),
            ("Digit0", true, false, false),
            ("KeyC", true, false, false),
            ("F5", false, false, false),
            ("ArrowLeft", false, false, true),
        ] {
            assert!(!is_feresas(code, ctrl, shift, alt), "{code}");
        }
    }
}
