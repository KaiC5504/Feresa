//! Running Claude Code's own updater for the installed program.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::alone::spawn_alone;
use crate::env::scrubbed_env;
use crate::locate::Install;

/// The most of the updater's output a failure quotes.
const QUOTE_CHARS: usize = 200;
/// How often an updater an earlier core started is looked at to see whether it has ended.
const EARLIER_POLL: Duration = Duration::from_secs(2);

/// Whether winget put the program there; winget then updates it, as Claude Code itself does.
pub fn installed_by_winget(exe: &Path) -> bool {
    exe.to_string_lossy()
        .to_ascii_lowercase()
        .contains(r"\microsoft\winget\")
}

/// The command Claude Code runs to update itself: winget for a winget install, `claude update`
/// for the rest.
pub fn updater(install: &Install, local_app_data: Option<&Path>) -> (PathBuf, Vec<OsString>) {
    if installed_by_winget(&install.exe) {
        let winget = local_app_data.map_or_else(
            || PathBuf::from("winget.exe"),
            |local| local.join(r"Microsoft\WindowsApps\winget.exe"),
        );
        let args = [
            "upgrade",
            "--id",
            "Anthropic.ClaudeCode",
            "--exact",
            "--silent",
            "--disable-interactivity",
        ];
        return (winget, args.into_iter().map(OsString::from).collect());
    }
    (install.exe.clone(), vec!["update".into()])
}

pub async fn update_claude(install: &Install, log: &Path) -> Result<(), String> {
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let (exe, args) = updater(install, local_app_data.as_deref());
    run_to_log(&exe, &args, log).await
}

/// Runs an installer windowless with its output in `log`, and returns once it exits. It runs
/// outside the core's job and is not ended with the core: one cut off halfway could leave a
/// program unable to start.
pub async fn run_to_log(exe: &Path, args: &[OsString], log: &Path) -> Result<(), String> {
    let out = take_log(log).await?;
    let err_out = out.try_clone().map_err(|err| err.to_string())?;
    let mut command = tokio::process::Command::new(exe);
    command
        .args(args)
        .current_dir(std::env::temp_dir())
        .env_clear()
        .envs(scrubbed_env(std::env::vars_os()))
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err_out)
        .creation_flags(CREATE_NO_WINDOW);
    let mut child =
        spawn_alone(&mut command).map_err(|err| format!("cannot run {}: {err}", exe.display()))?;
    let status = child.wait().await.map_err(|err| err.to_string())?;
    if status.success() {
        return Ok(());
    }
    Err(format!(
        "{} exited with code {:?}: {}",
        exe.file_name().unwrap_or_default().to_string_lossy(),
        status.code(),
        last_line(log)
    ))
}

/// The log, opened so no other writer can open it while an updater writes to it: one an
/// earlier core started carries on past that core, and this waits for it to end first.
async fn take_log(log: &Path) -> Result<File, String> {
    loop {
        let opened = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .share_mode(FILE_SHARE_READ)
            .open(log);
        match opened {
            Ok(file) => return Ok(file),
            Err(err) if err.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => {
                tokio::time::sleep(EARLIER_POLL).await;
            }
            Err(err) => return Err(format!("cannot create {}: {err}", log.display())),
        }
    }
}

fn last_line(log: &Path) -> String {
    let mut text = String::new();
    if File::open(log)
        .and_then(|mut file| file.read_to_string(&mut text))
        .is_err()
    {
        return String::new();
    }
    let line = text
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .unwrap_or_default();
    line.chars().take(QUOTE_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install(exe: &str) -> Install {
        Install {
            exe: exe.into(),
            version: "2.1.332".into(),
        }
    }

    #[test]
    fn a_winget_install_updates_through_winget_and_the_rest_through_claude() {
        let local = Path::new(r"C:\Users\me\AppData\Local");
        let package = install(
            r"C:\Users\me\AppData\Local\Microsoft\WinGet\Packages\Anthropic.ClaudeCode_Microsoft.Winget.Source_8wekyb3d8bbwe\claude.exe",
        );
        let (exe, args) = updater(&package, Some(local));
        assert_eq!(
            exe,
            Path::new(r"C:\Users\me\AppData\Local\Microsoft\WindowsApps\winget.exe")
        );
        assert_eq!(
            args,
            [
                "upgrade",
                "--id",
                "Anthropic.ClaudeCode",
                "--exact",
                "--silent",
                "--disable-interactivity"
            ]
        );
        let link = install(r"C:\Users\me\AppData\Local\Microsoft\WinGet\Links\claude.exe");
        assert!(installed_by_winget(&link.exe));

        let native = install(r"C:\Users\me\.local\bin\claude.exe");
        assert!(!installed_by_winget(&native.exe));
        let (exe, args) = updater(&native, Some(local));
        assert_eq!(exe, native.exe);
        assert_eq!(args, ["update"]);
    }

    #[tokio::test]
    async fn a_failed_update_says_what_the_updater_said_last() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("claude-update.log");
        // `where update` finds nothing, says so and exits with 1.
        let system = std::env::var_os("SystemRoot").unwrap();
        let exe = Path::new(&system).join(r"System32\where.exe");
        let failed = update_claude(&install(exe.to_str().unwrap()), &log)
            .await
            .unwrap_err();
        assert!(
            failed.starts_with("where.exe exited with code Some(1): INFO: Could not find files"),
            "{failed}"
        );
    }
}
