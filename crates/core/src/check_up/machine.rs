//! What this PC says of its tools and its power.

use std::io;
use std::path::Path;
use std::process::Stdio;
use std::ptr::null_mut;
use std::time::Duration;

use feresa_agents::{search, spawn_alone};
use futures_util::future::BoxFuture;
use serde_json::Value;
use tokio::process::Command;
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree};
use windows_sys::Win32::System::Power::{
    GetPwrCapabilities, GetSystemPowerStatus, PowerGetActiveScheme, PowerReadACValueIndex,
    SYSTEM_POWER_CAPABILITIES, SYSTEM_POWER_STATUS,
};
use windows_sys::Win32::System::SystemServices::{
    GUID_HIBERNATE_TIMEOUT, GUID_SLEEP_SUBGROUP, GUID_STANDBY_TIMEOUT,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use super::needs::{numbers, version_in};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tool {
    Git,
    Rust,
    Node,
    Python,
    Flutter,
    Go,
    DotNet,
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Tool::Git => "Git",
            Tool::Rust => "Rust",
            Tool::Node => "Node",
            Tool::Python => "Python",
            Tool::Flutter => "Flutter",
            Tool::Go => "Go",
            Tool::DotNet => ".NET",
        }
    }

    /// What updates it, where one command does wherever it was installed from.
    pub(super) fn update(self) -> Option<&'static str> {
        match self {
            Tool::Git => Some("git update-git-for-windows"),
            Tool::Rust => Some("rustup update"),
            Tool::Flutter => Some("flutter upgrade"),
            Tool::Node | Tool::Python | Tool::Go | Tool::DotNet => None,
        }
    }

    /// The programs to ask, of which the newest counts, and how. `py` starts any Python there is.
    fn asked(self) -> (&'static [&'static str], &'static str) {
        match self {
            Tool::Git => (&["git"], "--version"),
            Tool::Rust => (&["rustc"], "--version"),
            Tool::Node => (&["node"], "--version"),
            Tool::Python => (&["python", "py"], "--version"),
            Tool::Flutter => (&[], ""),
            Tool::Go => (&["go"], "version"),
            Tool::DotNet => (&["dotnet"], "--version"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Power {
    pub plugged_in: bool,
    /// While plugged in and left alone; `None` for never, as for `hibernates_after`.
    pub sleeps_after: Option<Duration>,
    pub hibernates_after: Option<Duration>,
}

pub trait Machine: Send + Sync {
    /// The version a tool says it is; `None` when it is not installed.
    fn version(&self, tool: Tool) -> BoxFuture<'static, io::Result<Option<String>>>;
    fn power(&self) -> io::Result<Power>;
}

pub struct ThisPc;

impl Machine for ThisPc {
    fn version(&self, tool: Tool) -> BoxFuture<'static, io::Result<Option<String>>> {
        Box::pin(async move {
            if tool == Tool::Flutter {
                return tokio::task::spawn_blocking(flutter).await?;
            }
            let (programs, how) = tool.asked();
            // The one that the work itself gets: a tool installed since Feresa started is not on it.
            let path = std::env::var_os("PATH");
            let mut found: io::Result<Option<String>> = Ok(None);
            for program in programs {
                let Ok(exe) = search(program, path.as_deref(), &[]) else {
                    continue;
                };
                let version = ask(&exe, how).await;
                let is_newer = match (&version, &found) {
                    (Ok(Some(new)), Ok(Some(known))) => numbers(new) > numbers(known),
                    (Ok(Some(_)), _) => true,
                    (_, found) => matches!(found, Ok(None)),
                };
                if is_newer {
                    found = version;
                }
            }
            found
        })
    }

    fn power(&self) -> io::Result<Power> {
        const ON_BATTERY: u8 = 0;
        let mut power = SYSTEM_POWER_STATUS::default();
        // SAFETY: `power` is the struct the call fills in.
        if unsafe { GetSystemPowerStatus(&mut power) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let (sleeps_after, hibernates_after) = rests_after()?;
        Ok(Power {
            plugged_in: power.ACLineStatus != ON_BATTERY,
            sleeps_after,
            hibernates_after,
        })
    }
}

/// `None` for the stand-in that Windows has for a Python that is not installed.
async fn ask(exe: &Path, how: &str) -> io::Result<Option<String>> {
    let mut command = Command::new(exe);
    command
        .arg(how)
        // Not a project's folder, where some tools fetch the version that it names.
        .current_dir(std::env::temp_dir())
        .env("RUSTUP_AUTO_INSTALL", "0")
        .env("GOTOOLCHAIN", "local")
        .env("PYTHON_MANAGER_AUTOMATIC_INSTALL", "false")
        .env("DOTNET_SKIP_FIRST_TIME_EXPERIENCE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .creation_flags(CREATE_NO_WINDOW);
    let said = spawn_alone(&mut command)?.wait_with_output().await?;
    if !said.status.success() {
        let stand_in = exe.parent().is_some_and(|dir| dir.ends_with("WindowsApps"));
        return match stand_in {
            true => Ok(None),
            false => Err(io::Error::other(format!("it ended with {}", said.status))),
        };
    }
    let text = String::from_utf8_lossy(&said.stdout);
    let version = version_in(&text).ok_or_else(|| io::Error::other("it named no version"))?;
    Ok(Some(version))
}

/// Read from its files: `flutter --version` can build and download parts of itself.
fn flutter() -> io::Result<Option<String>> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs = std::env::split_paths(&path);
    let Some(bin) = dirs.find(|dir| dir.is_absolute() && dir.join("flutter.bat").is_file()) else {
        return Ok(None);
    };
    let said = std::fs::read(bin.join("cache").join("flutter.version.json"))?;
    let said: Value = serde_json::from_slice(&said)?;
    let version = said["frameworkVersion"].as_str().and_then(version_in);
    let version = version.ok_or_else(|| io::Error::other("it named no version"))?;
    Ok(Some(version))
}

/// When it goes to sleep and when it hibernates.
fn rests_after() -> io::Result<(Option<Duration>, Option<Duration>)> {
    let done = |code| match code {
        ERROR_SUCCESS => Ok(()),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    };
    let mut scheme = null_mut();
    // SAFETY: `scheme` is there for the call, which puts a GUID of ours to free in it.
    done(unsafe { PowerGetActiveScheme(null_mut(), &mut scheme) })?;
    let read = |setting| {
        let mut seconds = 0;
        // SAFETY: the scheme is freed below, and the rest is there for the call.
        let code = unsafe {
            PowerReadACValueIndex(
                null_mut(),
                scheme,
                &GUID_SLEEP_SUBGROUP,
                setting,
                &mut seconds,
            )
        };
        done(code).map(|()| u64::from(seconds))
    };
    let both = [read(&GUID_STANDBY_TIMEOUT), read(&GUID_HIBERNATE_TIMEOUT)];
    // SAFETY: Windows made it for this caller, and nothing uses it any more.
    unsafe { LocalFree(scheme.cast()) };
    let [sleep, hibernate] = both;
    let after = |seconds: u64| (seconds > 0).then(|| Duration::from_secs(seconds));
    // The setting has a time in it also where hibernating is switched off.
    let hibernates = match can_hibernate()? {
        true => after(hibernate?),
        false => None,
    };
    Ok((after(sleep?), hibernates))
}

fn can_hibernate() -> io::Result<bool> {
    let mut can = SYSTEM_POWER_CAPABILITIES::default();
    // SAFETY: `can` is the struct the call fills in.
    match unsafe { GetPwrCapabilities(&mut can) } {
        true => Ok(can.SystemS4 && can.HiberFilePresent),
        false => Err(io::Error::last_os_error()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn this_pc_says_what_it_has() {
        let git = ThisPc.version(Tool::Git).await.unwrap().unwrap();
        assert!(git.starts_with("2."), "{git}");
        assert!(ThisPc.power().is_ok());
    }
}
