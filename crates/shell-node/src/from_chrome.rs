//! Chrome's cookies on their way into the browser. They go to the window's main program and no
//! further, as in `signins`.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use feresa_shell::browser::cookies::{self, Cookie};
use feresa_shell::browser::from_chrome::{Copied, Reply, desk, pipe_name, setup};
use feresa_shell::places;
use napi::Result;
use napi_derive::napi;
use serde_json::{Value, json};

use crate::{aside, emit, refused};

/// Thousands of cookies take a few seconds, the browser's own start included.
const IN_WITHIN: Duration = Duration::from_secs(60);
const NO_ANSWER: &str = "Feresa's browser did not answer. Press again.";

struct Copy {
    cookies: Vec<Cookie>,
    told: Sender<Reply>,
}

static COPY: Mutex<Option<Copy>> = Mutex::new(None);

/// Waits for Chrome's extension from now on: `chrome/cookies` says that there are some to take.
/// `program` is the installed `feresa.exe`, which Chrome starts.
#[napi]
pub fn from_chrome_listen(program: String) {
    let program = PathBuf::from(program);
    let data = places::data_dir();
    if let Err(err) = setup::renew(&data, &program) {
        eprintln!("cannot renew Chrome's extension: {err}");
    }
    desk::serve(pipe_name(&data), program, |cookies| {
        let (told, reply) = channel();
        *COPY.lock().unwrap() = Some(Copy { cookies, told });
        emit("chrome/cookies", ());
        reply.recv_timeout(IN_WITHIN).unwrap_or_else(|_| {
            COPY.lock().unwrap().take();
            Reply::Refused(NO_ANSWER.into())
        })
    });
}

/// Gives the folder with the extension, for the owner to load in Chrome.
#[napi]
pub async fn from_chrome_set_up(program: String) -> Result<String> {
    let set_up = aside(move || setup::set_up(&places::data_dir(), &PathBuf::from(program)));
    let folder = set_up.await?.map_err(|err| {
        refused(format!(
            "The extension could not be put in its folder: {err}"
        ))
    })?;
    Ok(folder.to_string_lossy().into_owned())
}

/// What `Network.setCookie` takes for each.
#[napi]
pub fn from_chrome_cookies() -> Vec<Value> {
    let copy = COPY.lock().unwrap();
    let cookies = copy.iter().flat_map(|copy| &copy.cookies);
    cookies
        .filter(|cookie| !cookies::is_nameless(cookie))
        .map(cookies::set_params)
        .collect()
}

/// Tells Chrome's extension what an answer of `Network.getAllCookies` has of them now, or without
/// one that they could not be put in. Gives the same counts.
#[napi]
pub fn from_chrome_done(answer: Option<Value>) -> Option<Value> {
    let Copy { cookies, told } = COPY.lock().unwrap().take()?;
    let came = answer.and_then(|answer| cookies::arrived(&cookies, &answer).ok());
    let Some(came) = came else {
        let _ = told.send(Reply::Refused(NO_ANSWER.into()));
        return None;
    };
    let missed = cookies.len() - came;
    let _ = told.send(Reply::Copied(Copied { came, missed }));
    Some(json!({ "came": came, "missed": missed }))
}
