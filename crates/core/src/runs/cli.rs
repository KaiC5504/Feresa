//! `feresa-core on <device> -- '<command>'`, which a session's Claude runs like any command: it
//! prints what the command prints on the other device and ends with its exit code.

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use feresa_protocol::{
    DeviceRun, DeviceRunOutput, DeviceRunParams, EventKind, MAYBE_DONE, OnDeviceRunOutput,
};

use crate::mcp::calls::{self, Heard};
use crate::paths;

/// What it ends with when the command did not run to its end.
const FAILED: i32 = 125;
const CUT_OFF: &str =
    "The connection to Feresa was lost. What the command printed since may be missing.";

fn usual_data_dir() -> PathBuf {
    paths::default_data_dir(cfg!(debug_assertions))
}

/// The start of the command line in Bash, up to where the command goes. `device` is written as it
/// is given.
pub(crate) fn spelled(data_dir: &Path, device: &str) -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let plain = |path: &Path| quoted(&dunce::simplified(path).to_string_lossy().replace('\\', "/"));
    let elsewhere = match data_dir == usual_data_dir() {
        true => String::new(),
        false => format!(" --data-dir {}", plain(data_dir)),
    };
    Some(format!("{} on {device}{elsewhere} --", plain(&exe)))
}

/// One word for Bash.
pub(crate) fn quoted(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_-./:=,+@%".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        return word.to_owned();
    }
    format!("'{}'", word.replace('\'', r"'\''"))
}

/// A single word is a whole line for Bash, as in `-- "a && b"`; several are one command.
fn line(words: &[String]) -> String {
    match words {
        [line] => line.clone(),
        words => {
            let words = words.iter().map(|word| {
                // Written `//c` for Git Bash, which made it `/c` on the way here and would make
                // `C:/` of that there.
                let slash = word.starts_with('/') && !word.starts_with("//");
                quoted(&format!("{}{word}", if slash { "/" } else { "" }))
            });
            words.collect::<Vec<_>>().join(" ")
        }
    }
}

/// Returns the exit code.
pub fn run(device: String, data_dir: Option<PathBuf>, words: &[String]) -> i32 {
    let failed = |why: &str| {
        eprintln!("feresa: {why}");
        FAILED
    };
    let folder = match std::env::current_dir() {
        Ok(folder) => dunce::simplified(&folder).to_string_lossy().into_owned(),
        Err(err) => return failed(&format!("the current folder cannot be read: {err}")),
    };
    let params = DeviceRunParams {
        device,
        folder,
        command: line(words),
        temp: Some(std::env::temp_dir().to_string_lossy().into_owned()),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let runtime = match runtime {
        Ok(runtime) => runtime,
        Err(err) => return failed(&err.to_string()),
    };
    let data_dir = data_dir.unwrap_or_else(usual_data_dir);
    let ran = runtime.block_on(calls::call::<DeviceRun>(
        &data_dir,
        params,
        calls::COMES_BACK,
        |heard| match heard {
            Heard::Event(event, data) => {
                if event == OnDeviceRunOutput::NAME
                    && let Ok(output) = serde_json::from_value::<DeviceRunOutput>(data)
                    && let Ok(bytes) = STANDARD.decode(output.data)
                {
                    print(output.err, &bytes);
                }
            }
            Heard::CutOff => eprintln!("feresa: {CUT_OFF}"),
        },
    ));
    match ran {
        Some(Ok(ended)) => ended.code,
        Some(Err(why)) => failed(&why),
        None => failed(MAYBE_DONE),
    }
}

fn print(err: bool, bytes: &[u8]) {
    let printed = if err {
        io::stderr().write_all(bytes)
    } else {
        let mut out = io::stdout().lock();
        out.write_all(bytes).and_then(|()| out.flush())
    };
    // Nobody reads it any more, as in `| head`.
    if printed.is_err() {
        std::process::exit(FAILED);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_reach_the_other_bash_as_they_were() {
        let words = |list: &[&str]| list.iter().map(|it| (*it).to_owned()).collect::<Vec<_>>();
        assert_eq!(line(&words(&["cd a && cargo test"])), "cd a && cargo test");
        assert_eq!(
            line(&words(&["cargo", "test", "a b", "it's", "$x", ""])),
            r"cargo test 'a b' 'it'\''s' '$x' ''"
        );
        assert_eq!(line(&words(&["cmd", "/c", "x.bat"])), "cmd //c x.bat");
    }
}
