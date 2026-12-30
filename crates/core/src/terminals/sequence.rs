/// Follows output only as far as to know whether it stands within an escape sequence.
#[derive(Default, Clone, Copy, PartialEq)]
pub(super) enum Sequence {
    #[default]
    Over,
    Escape,
    /// `ESC [` up to its last letter.
    Control,
    /// A title and the like, up to `BEL` or the next `ESC`.
    Text,
}

impl Sequence {
    pub fn is_over(self) -> bool {
        self == Sequence::Over
    }

    pub fn take(&mut self, output: &str) {
        let mut rest = output;
        while !rest.is_empty() {
            if self.is_over() {
                let Some(at) = rest.find('\x1b') else {
                    return;
                };
                rest = &rest[at + 1..];
                *self = Sequence::Escape;
                continue;
            }
            let mut chars = rest.chars();
            let Some(next) = chars.next() else { return };
            rest = chars.as_str();
            *self = match (*self, next) {
                (_, '\x1b') => Sequence::Escape,
                (_, '\x18' | '\x1a') | (Sequence::Text, '\x07') => Sequence::Over,
                (Sequence::Escape, '[') => Sequence::Control,
                (Sequence::Escape, ']' | 'P' | 'X' | '^' | '_') => Sequence::Text,
                // Between them can be more, such as the `(` of `ESC ( B`.
                (Sequence::Escape, '\0'..='/') => Sequence::Escape,
                (Sequence::Control, '\0'..='?') => Sequence::Control,
                (Sequence::Text, _) => Sequence::Text,
                _ => Sequence::Over,
            };
        }
    }
}
