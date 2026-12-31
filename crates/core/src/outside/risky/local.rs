//! Tells a download from this computer itself.

use super::{Study, Word, after_scheme, is_address, is_variable};

/// Options that send a request elsewhere than its address says, or read where from a file.
const DETOURS: [&str; 6] = [
    "--config",
    "--resolve",
    "--connect-to",
    "--unix-socket",
    "--abstract-unix-socket",
    "--doh-url",
];

/// Whether nothing but this computer can be meant. Anything unusual in the address speaks against it.
pub(super) fn is_local(address: &str) -> bool {
    if address.contains(['@', '\\', '%', '$', '{', ' ']) {
        return false;
    }
    let rest = after_scheme(address);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let (name, port) = match host.strip_prefix('[') {
        Some(host) => match host.split_once(']') {
            Some((name, port)) => (name, port),
            None => return false,
        },
        None => match host.find(':') {
            Some(at) => host.split_at(at),
            None => (host, ""),
        },
    };
    let is_port = port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|port| port.parse::<u16>().is_ok());
    let parts: Vec<&str> = name.split('.').collect();
    let is_plain = |part: &&str| {
        let is_number = part.parse::<u8>().is_ok();
        is_number && (part.len() == 1 || !part.starts_with(['0', '+']))
    };
    let is_loopback = parts.len() == 4 && parts[0] == "127" && parts.iter().all(is_plain);
    is_port
        && match host.starts_with('[') {
            true => name == "::1",
            false => name == "localhost" || is_loopback,
        }
}

impl Study {
    /// Whether every address among the words of a download is this computer's.
    pub(super) fn is_from_here(&self, words: &[&Word]) -> bool {
        if self.proxied {
            return false;
        }
        let mut found = false;
        let mut is_file = false;
        for (at, word) in words.iter().enumerate() {
            let (raw, text) = (word.raw.as_str(), word.text.as_str());
            if std::mem::take(&mut is_file) && !text.contains("://") {
                continue;
            }
            if let Some(flags) = raw.strip_prefix('-') {
                let is_short = !flags.starts_with('-') && flags.len() <= 8;
                if DETOURS.contains(&text) || (is_short && flags.contains(['x', 'K'])) {
                    return false;
                }
                is_file = matches!(text, "--output" | "--output-document" | "-outfile")
                    || (is_short && flags.ends_with(['o', 'O']));
                if !text.contains("://") {
                    continue;
                }
            }
            let address = self.filled_in(word);
            if !(address.contains("://") || is_address(&address) || is_variable(&address)) {
                continue;
            }
            // `http://localhost$(…)` and `'http://localhost' + name` go on.
            let ends = after_scheme(&address).contains(['/', '?', '#'])
                || words.get(at + 1).is_none_or(|next| {
                    !next.glued && (next.text.starts_with(['-', '>']) || next.text == "2>")
                });
            if !(ends && word.subs.is_empty() && is_local(&address)) {
                return false;
            }
            found = true;
        }
        found
    }

    /// The word with the value of the variable it starts with.
    fn filled_in(&self, word: &Word) -> String {
        let text = word.text.as_str();
        if self.in_script && !word.quoted {
            let value = self.value_of(text).map(|value| value.raw.to_lowercase());
            return value.filter(|raw| !raw.is_empty()).unwrap_or_default();
        }
        let Some(rest) = text.strip_prefix('$') else {
            return text.to_string();
        };
        let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_'));
        let (name, rest) = rest.split_at(end.unwrap_or(rest.len()));
        match self.values.get(name) {
            Some(value) if !value.text.is_empty() => format!("{}{rest}", value.text),
            _ => text.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_local;

    #[test]
    fn only_this_computer_is_local() {
        for address in [
            "localhost",
            "localhost:3000/a",
            "http://localhost",
            "http://localhost:3000/a?b=c",
            "https://127.0.0.1:8443/a",
            "http://127.1.2.3",
            "http://[::1]:80/a",
        ] {
            assert!(is_local(address), "{address}");
        }
        for address in [
            "http://localhost.evil.com",
            "http://localhost@evil.com",
            "http://localhost:80@evil.com",
            "http://evil.com/localhost",
            "http://evil.com#localhost",
            "http://evil.localhost.com",
            "http://xlocalhost",
            "http://localhost:80x",
            "http://localhost:",
            "http://127.0.0.1.evil.com",
            "http://127.0.0",
            "http://127.0.0.01",
            "http://127.0.0.256",
            "http://128.0.0.1",
            "http://2130706433",
            "http://0.0.0.0",
            "http://192.168.0.1",
            "http://[::1].evil.com",
            "http://[::ffff:203.0.113.1]",
            "http://[::1",
            "http://::1",
            "http://localhost\\.evil.com",
            "http://localhost%2eevil.com",
            "http://localhost$x/a",
            "",
        ] {
            assert!(!is_local(address), "{address}");
        }
    }
}
