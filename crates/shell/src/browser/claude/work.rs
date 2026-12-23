//! What a page keeps while Claude works in it.

use std::collections::{HashSet, VecDeque};
use std::fmt::Write as _;

use serde_json::Value;

/// More would only cost Claude tokens; the newest count.
const REQUESTS: usize = 200;
const WORDS: usize = 200;
const NOTES: usize = 10;
const LONG: usize = 300;

struct Request {
    id: String,
    kind: String,
    what: String,
    /// The status, or why there is none.
    ended: Option<String>,
    failed: bool,
}

#[derive(Default)]
pub struct Work {
    pub is_on: bool,
    /// Counts the times Claude was sent away. What it began before that goes no further.
    pub turn: u64,
    /// Its window's events reach this already.
    pub is_heard: bool,
    /// A dialog that asks something gets a yes.
    pub says_yes: bool,
    /// CSS pixels to one of the last screenshot's.
    pub picture_scale: Option<f64>,
    /// Refs go on counting over documents, so that an old one never names something else.
    pub next_ref: u64,
    requests: VecDeque<Request>,
    waiting: HashSet<String>,
    words: VecDeque<String>,
    notes: Vec<String>,
}

impl Work {
    pub fn lose_view(&mut self) {
        *self = Self {
            next_ref: self.next_ref,
            turn: self.turn,
            ..Self::default()
        };
    }

    /// For Claude's next answer.
    pub fn note(&mut self, text: String) {
        if self.is_on && self.notes.len() < NOTES {
            self.notes.push(text);
        }
    }

    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    pub fn is_waiting_for_data(&self) -> bool {
        !self.waiting.is_empty()
    }

    pub fn new_document(&mut self) {
        self.waiting.clear();
    }

    pub fn network(&mut self, event: &str, told: &Value) {
        let Some(id) = told["requestId"].as_str() else {
            return;
        };
        let request = self.requests.iter_mut().rfind(|request| request.id == id);
        match (event, request) {
            ("Network.requestWillBeSent", request) => {
                if let Some(before) = request {
                    before.ended = Some(told["redirectResponse"]["status"].to_string());
                }
                let kind = told["type"].as_str().unwrap_or("Other");
                let method = told["request"]["method"].as_str().unwrap_or("GET");
                let url = told["request"]["url"].as_str().unwrap_or_default();
                if url.starts_with("data:") {
                    return;
                }
                if self.requests.len() == REQUESTS {
                    self.requests.pop_front();
                }
                self.requests.push_back(Request {
                    id: id.into(),
                    kind: kind.to_lowercase(),
                    what: format!("{method} {}", short(url, LONG)),
                    ended: None,
                    failed: false,
                });
                // These stay open for as long as the page does.
                if !matches!(kind, "EventSource" | "WebSocket" | "Media" | "Ping") {
                    self.waiting.insert(id.into());
                }
            }
            ("Network.responseReceived", Some(request)) => {
                let status = told["response"]["status"].as_u64().unwrap_or_default();
                request.failed = status >= 400;
                request.ended = Some(status.to_string());
            }
            ("Network.loadingFinished", _) => {
                self.waiting.remove(id);
            }
            ("Network.loadingFailed", request) => {
                self.waiting.remove(id);
                if let Some(request) = request
                    && told["canceled"] != true
                {
                    let why = told["errorText"].as_str().unwrap_or("failed");
                    request.failed = true;
                    request.ended = Some(why.into());
                }
            }
            _ => {}
        }
    }

    pub fn forget_words(&mut self) {
        self.words.clear();
    }

    /// A console message, or an error nobody caught.
    pub fn word(&mut self, event: &str, told: &Value) {
        let word = match event {
            "Runtime.consoleAPICalled" => {
                let kind = told["type"].as_str().unwrap_or("log");
                let words = told["args"].as_array().into_iter().flatten().map(said);
                format!("{kind}: {}", words.collect::<Vec<_>>().join(" "))
            }
            "Runtime.exceptionThrown" => {
                let thrown = &told["exceptionDetails"];
                let text = thrown["exception"]["description"].as_str();
                format!(
                    "uncaught: {}",
                    text.or(thrown["text"].as_str()).unwrap_or_default()
                )
            }
            _ => {
                let entry = &told["entry"];
                let of = |name: &str| entry[name].as_str().unwrap_or_default();
                format!("{}: {} {}", of("level"), of("text"), short(of("url"), LONG))
            }
        };
        if self.words.len() == WORDS {
            self.words.pop_front();
        }
        self.words.push_back(short(word.trim(), 1000));
    }

    /// `earlier`: what the page itself knows of its requests.
    pub fn log(&self, earlier: &Value) -> String {
        let mut log = String::new();
        if self.words.is_empty() {
            log.push_str("Console: nothing.\n");
        } else {
            log.push_str("Console:\n");
            for word in &self.words {
                let _ = writeln!(log, "{word}");
            }
        }
        log.push_str("Requests (documents, data and what failed):\n");
        let told = |request: &&Request| {
            request.failed || matches!(request.kind.as_str(), "document" | "xhr" | "fetch")
        };
        for request in earlier.as_array().into_iter().flatten() {
            let of = |name: &str| request[name].as_str().unwrap_or_default();
            let url = short(of("url"), LONG);
            if !self.requests.iter().any(|known| known.what.ends_with(&url)) {
                let status = request["status"].as_u64().filter(|status| *status > 0);
                let status = status.map_or("ended".into(), |status| status.to_string());
                let _ = writeln!(log, "{status} {} {url}", of("kind"));
            }
        }
        for request in self.requests.iter().filter(told) {
            let ended = request.ended.as_deref().unwrap_or("no answer yet");
            let _ = writeln!(log, "{ended} {} {}", request.kind, request.what);
        }
        log
    }
}

/// A value of the console, as the protocol gives it.
fn said(value: &Value) -> String {
    if let Some(preview) = value["preview"]["properties"].as_array() {
        let parts = preview.iter().map(|part| {
            let of = |name: &str| part[name].as_str().unwrap_or_default();
            format!("{}: {}", of("name"), of("value"))
        });
        return format!("{{{}}}", parts.collect::<Vec<_>>().join(", "));
    }
    match (&value["value"], value["description"].as_str()) {
        (Value::String(text), _) => text.clone(),
        (Value::Null, Some(text)) => text.into(),
        (Value::Null, None) => value["type"].as_str().unwrap_or_default().into(),
        (value, _) => value.to_string(),
    }
}

pub fn short(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.into(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_log_keeps_data_and_failures_and_waits_only_for_what_ends() {
        let mut work = Work::default();
        let sent = |id: &str, kind: &str, url: &str| json!({ "requestId": id, "type": kind, "request": { "method": "GET", "url": url } });
        work.network(
            "Network.requestWillBeSent",
            &sent("1", "Fetch", "http://a/data"),
        );
        work.network(
            "Network.requestWillBeSent",
            &sent("2", "Image", "http://a/ok.png"),
        );
        work.network(
            "Network.requestWillBeSent",
            &sent("3", "Script", "http://a/gone.js"),
        );
        work.network(
            "Network.requestWillBeSent",
            &sent("4", "EventSource", "http://a/live"),
        );
        assert!(work.is_waiting_for_data());
        for (id, status) in [("1", 200), ("2", 200), ("3", 404)] {
            let answer = json!({ "requestId": id, "response": { "status": status } });
            work.network("Network.responseReceived", &answer);
            work.network("Network.loadingFinished", &json!({ "requestId": id }));
        }
        assert!(!work.is_waiting_for_data(), "the live one never ends");
        let earlier = json!([
            { "url": "http://a/first", "kind": "document", "status": 200 },
            { "url": "http://a/data", "kind": "fetch", "status": 200 },
        ]);
        let log = work.log(&earlier);
        assert!(log.contains("200 document http://a/first"), "{log}");
        assert_eq!(log.matches("http://a/data").count(), 1, "{log}");
        assert!(log.contains("200 fetch GET http://a/data"), "{log}");
        assert!(log.contains("404 script GET http://a/gone.js"), "{log}");
        assert!(!log.contains("ok.png") && !log.contains("live"), "{log}");
    }

    #[test]
    fn a_note_waits_for_an_answer_only_while_claude_works() {
        let mut work = Work::default();
        work.note("nobody".into());
        work.is_on = true;
        work.note("somebody".into());
        assert_eq!(work.take_notes(), ["somebody"]);
        assert!(work.take_notes().is_empty());
    }
}
