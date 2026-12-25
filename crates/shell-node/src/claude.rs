//! Claude's hands in a page: the script that finds things there, the keys, and what a page keeps
//! while Claude works in it.

use std::path::PathBuf;

use feresa_shell::browser::address;
use feresa_shell::browser::claude::{HAND, keys, work::Work};
use napi::Result;
use napi_derive::napi;
use serde_json::Value;

use crate::{aside, read, refused, value};

#[napi]
pub fn claude_hand() -> &'static str {
    HAND
}

/// The two events of pressing a key, as the DevTools protocol has them. Throws for one that is not
/// Claude's to press.
#[napi]
pub fn claude_keys(written: String) -> Result<Vec<Value>> {
    keys::press(&written).map(Vec::from).map_err(refused)
}

/// Whether a full path is of a file on this computer.
#[napi]
pub async fn file_is_here(path: String) -> Result<bool> {
    aside(move || address::is_file_here(&PathBuf::from(path))).await
}

#[napi]
pub struct ClaudeWork {
    work: Work,
}

#[napi]
impl ClaudeWork {
    /// `kept`: of the page's one before.
    #[napi(constructor)]
    pub fn new(kept: Option<Value>) -> Result<Self> {
        let work = kept.map(read).transpose()?.unwrap_or_default();
        Ok(Self { work })
    }

    #[napi]
    pub fn keep(&self) -> Result<Value> {
        value(&self.work)
    }

    /// Notes are taken only while it is on.
    #[napi]
    pub fn turn_on(&mut self, on: bool) {
        self.work.is_on = on;
    }

    #[napi]
    pub fn note(&mut self, text: String) {
        self.work.note(text);
    }

    #[napi]
    pub fn take_notes(&mut self) -> Vec<String> {
        self.work.take_notes()
    }

    #[napi]
    pub fn is_waiting_for_data(&self) -> bool {
        self.work.is_waiting_for_data()
    }

    #[napi]
    pub fn new_document(&mut self) {
        self.work.new_document();
    }

    #[napi]
    pub fn network(&mut self, event: String, told: Value) {
        self.work.network(&event, &told);
    }

    #[napi]
    pub fn word(&mut self, event: String, told: Value) {
        self.work.word(&event, &told);
    }

    #[napi]
    pub fn forget_words(&mut self) {
        self.work.forget_words();
    }

    #[napi]
    pub fn log(&self, earlier: Value) -> String {
        self.work.log(&earlier)
    }
}
