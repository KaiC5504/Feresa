//! The files that keep the pages' sign-ins. Cookies go to the window's main program and no
//! further: nothing here may reach the interface or a log.

use std::sync::mpsc::{Sender, channel};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::thread;

use feresa_shell::browser::cookies::{self, Cookie, Kept};
use feresa_shell::browser::sign_ins::{self, Around, Job, SignIns};
use feresa_shell::places;
use napi::Result;
use napi_derive::napi;
use serde_json::{Value, json};

use crate::{aside, refused};

struct OnThreads;

impl Around for OnThreads {
    type Told = Sender<bool>;

    fn aside(&self, job: Job) {
        thread::spawn(move || {
            let ran = job.run();
            sign_ins().ran(ran);
        });
    }

    fn tell(&self, told: Self::Told, saved: bool) {
        let _ = told.send(saved);
    }
}

fn kept() -> Kept {
    let data = places::data_dir();
    Kept::new(&data, &places::backup_dir(&data))
}

fn sign_ins() -> MutexGuard<'static, SignIns<OnThreads>> {
    static SIGN_INS: LazyLock<Mutex<SignIns<OnThreads>>> =
        LazyLock::new(|| Mutex::new(SignIns::new(kept(), OnThreads)));
    SIGN_INS.lock().unwrap()
}

/// What was found and is not in the browser yet.
static FOUND: Mutex<Vec<Cookie>> = Mutex::new(Vec::new());

/// Reads the files. `has_profile`: the browser has a folder from an earlier run.
#[napi]
pub async fn sign_ins_find(has_profile: bool) -> Result<Value> {
    aside(move || {
        let found = sign_ins::find(&kept(), has_profile);
        sign_ins().found(&found);
        let told = json!({
            "browserHasSome": found.browser_has_some,
            "unreadable": found.unreadable,
        });
        *FOUND.lock().unwrap() = found.cookies;
        told
    })
    .await
}

/// What `Network.setCookie` takes for each that was found, but for those in `own`, an answer of
/// `Network.getAllCookies`.
#[napi]
pub fn sign_ins_missing(own: Option<Value>) -> Vec<Value> {
    let found = std::mem::take(&mut *FOUND.lock().unwrap());
    let own = own.and_then(|own| cookies::listed(&own).ok());
    let missing = cookies::missing_in(found, &own.unwrap_or_default());
    missing.iter().map(cookies::set_params).collect()
}

/// They are in the browser. True when they came from the second copy.
#[napi]
pub fn sign_ins_are_back() -> bool {
    sign_ins().are_back()
}

/// Whether the browser may not have written yet what came from the second copy.
#[napi]
pub fn sign_ins_are_restoring() -> bool {
    let mut sign_ins = sign_ins();
    sign_ins.end_restoring();
    sign_ins.is_restoring()
}

/// Saves an answer of `Network.getAllCookies`. False when not everything is on the disk.
#[napi]
pub async fn sign_ins_save(answer: Option<Value>, clearing: bool) -> Result<bool> {
    let (told, saved) = channel();
    aside(move || {
        sign_ins().save(answer.as_ref(), clearing, told);
        saved.recv().unwrap_or(false)
    })
    .await
}

#[napi]
pub async fn sign_ins_delete() -> Result<bool> {
    let (told, deleted) = channel();
    aside(move || {
        sign_ins().delete(told);
        deleted.recv().unwrap_or(false)
    })
    .await
}

/// None for a local file, which has no cookies.
#[napi]
pub fn cookie_host(site: String) -> Result<Option<String>> {
    cookies::host_of(&site).map_err(refused)
}

/// The cookies `host` is sent, of an answer of `Network.getAllCookies`: what
/// `Network.deleteCookies` takes for each, and whether there are any it cannot name.
#[napi]
pub fn cookies_sent_to(answer: Value, host: String) -> Result<Value> {
    let mut sent =
        cookies::every(&answer).map_err(|_| refused("The browser did not list its cookies."))?;
    sent.retain(|cookie| cookies::is_sent_to(cookie, &host));
    let (nameless, named): (Vec<_>, Vec<_>) = sent.iter().partition(|c| cookies::is_nameless(c));
    let named: Vec<_> = named.into_iter().map(cookies::delete_params).collect();
    Ok(json!({ "named": named, "nameless": !nameless.is_empty() }))
}
