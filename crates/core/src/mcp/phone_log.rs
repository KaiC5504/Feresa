//! `phone_log`: what Feresa's app on the owner's iPhone logged, as lines of text.

use feresa_protocol::{
    PairedPhone, PhoneLink, PhoneLogEntry, PhoneLogLevel, PhoneLogPage, PhoneLogParams,
};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::store::now_ms;

pub const NAME: &str = "phone_log";
/// Short, as Claude Code cuts a server's instructions off after 2048 characters.
pub const LINE: &str = "- iPhone app problems: phone_log.\n";
const LIMIT: u32 = 200;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Args {
    phone: Option<String>,
    minutes: Option<u32>,
    since: Option<String>,
    until: Option<String>,
    level: Option<PhoneLogLevel>,
    part: Option<String>,
    text: Option<String>,
    limit: Option<u32>,
}

pub fn described() -> Value {
    let text = |description: &str| json!({"type": "string", "description": description});
    json!({
        "name": NAME,
        "description": "Read the log of Feresa's app on the owner's iPhone, to look into a problem there: pages opened and closed, chats loaded and rows drawn, the link to this PC, answers, notifications, the Live card, errors and crashes. It holds ids, sizes, times and states, never what a chat says. The phone sends it by itself while on this PC's network. Without arguments, the newest lines.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "minutes": {"type": "integer", "description": "Only the last this many minutes."},
                "since": text("Only from this local time on: YYYY-MM-DD HH:MM[:SS]."),
                "until": text("Only up to this local time."),
                "level": {"type": "string", "enum": ["info", "warn", "error"], "description": "This one and the graver ones."},
                "part": text("One part of the app: app, page, chat, home, link, answer, push, note, card, notify, crash."),
                "text": text("Words the line has, such as a chat's id."),
                "phone": text("One phone's name, with more than one paired."),
                "limit": {"type": "integer", "description": "How many lines, the newest; default 200, at most 2000."},
            },
            "additionalProperties": false,
        },
    })
}

impl Args {
    pub fn asked(self) -> Result<PhoneLogParams, String> {
        let clock = Clock::new()?;
        let at = |time: Option<String>| time.map(|time| clock.read(&time)).transpose();
        let recent = self
            .minutes
            .map(|minutes| now_ms() - i64::from(minutes) * 60_000);
        Ok(PhoneLogParams {
            phone: self.phone,
            since_ms: at(self.since)?.max(recent),
            until_ms: at(self.until)?,
            level: self.level,
            part: self.part,
            text: self.text,
            limit: self.limit.unwrap_or(LIMIT),
        })
    }
}

pub fn told(phones: &[PairedPhone], page: &PhoneLogPage) -> Result<String, String> {
    let clock = Clock::new()?;
    let mut lines = Vec::new();
    for phone in phones {
        let link = match phone.link {
            PhoneLink::SameNetwork => "connected on this network, so its log is up to date".into(),
            PhoneLink::Internet | PhoneLink::Relay => {
                "connected from another network, so its log comes once it is back".into()
            }
            PhoneLink::Away => match phone.last_seen_ms {
                Some(seen) => format!("not connected since {}", clock.write(seen)?),
                None => "not connected".into(),
            },
        };
        lines.push(format!("{}: {link}.", phone.name));
    }
    if page.entries.is_empty() {
        lines.push("No line of the log matches.".into());
    } else if page.more {
        let shown = page.entries.len();
        lines.push(format!("The newest {shown} lines; older ones match too."));
    }
    let several = phones.len() > 1;
    let mut version = "";
    for entry in &page.entries {
        if entry.version != version {
            version = &entry.version;
            lines.push(format!("-- app {version}"));
        }
        let PhoneLogEntry {
            at_ms, part, text, ..
        } = entry;
        let level = match entry.level {
            PhoneLogLevel::Info => "",
            PhoneLogLevel::Warn => "WARN ",
            PhoneLogLevel::Error => "ERROR ",
        };
        let phone = match several {
            true => format!("{} ", entry.phone),
            false => String::new(),
        };
        let at = clock.write(*at_ms)?;
        lines.push(format!("{at} {phone}{level}{part}: {text}"));
    }
    Ok(lines.join("\n"))
}

/// This PC's time zone, which only SQLite's date functions reach from here.
struct Clock(Connection);

impl Clock {
    fn new() -> Result<Clock, String> {
        let db = Connection::open_in_memory().map_err(|err| err.to_string())?;
        Ok(Clock(db))
    }

    fn write(&self, ms: i64) -> Result<String, String> {
        const SQL: &str = "SELECT strftime('%Y-%m-%d %H:%M:%S', ?1, 'unixepoch', 'localtime')";
        let seconds = ms.div_euclid(1000);
        let mut asked = self.0.prepare_cached(SQL).map_err(|err| err.to_string())?;
        let time: String = asked
            .query_row([seconds], |row| row.get(0))
            .map_err(|err| err.to_string())?;
        Ok(format!("{time}.{:03}", ms.rem_euclid(1000)))
    }

    fn read(&self, time: &str) -> Result<i64, String> {
        const SQL: &str = "SELECT unixepoch(?1, 'utc') WHERE ?1 GLOB '[0-9]*-[0-9]*-[0-9]*'";
        let seconds: Option<i64> = self
            .0
            .query_row(SQL, [time.trim()], |row| row.get(0))
            .unwrap_or_default();
        seconds
            .map(|seconds| seconds * 1000)
            .ok_or_else(|| format!("{time} is not a time. Write it as YYYY-MM-DD HH:MM."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_is_read_as_it_is_written() {
        let clock = Clock::new().unwrap();
        let at = 1_800_000_000_250;
        let written = clock.write(at).unwrap();
        assert!(written.ends_with(".250"), "{written}");
        assert_eq!(clock.read(&written[..19]).unwrap(), at - 250);
        for wrong in ["yesterday", "", "12:30"] {
            assert!(clock.read(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn the_later_of_two_starts_counts() {
        let args = |value: Value| {
            serde_json::from_value::<Args>(value)
                .unwrap()
                .asked()
                .unwrap()
        };
        let old = args(json!({"since": "2001-01-01 00:00", "minutes": 5}));
        assert!(old.since_ms.unwrap() > now_ms() - 6 * 60_000);
        assert_eq!(args(json!({})).since_ms, None);
    }
}
