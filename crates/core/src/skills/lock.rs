//! The owner's skill lock: a hook in Claude Code's admin-only managed settings that lets only
//! approved skills run. Feresa asks its `pin.ps1` to approve one, which takes the Windows admin
//! prompt, so nothing that can press a button in Feresa can approve a skill.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use feresa_protocol::SkillApproval;
use futures_util::future::BoxFuture;
use serde::Deserialize;

const SCRIPT: &str = "pin.ps1";
const APPROVED: &str = "approved.json";

pub struct Pin {
    pub name: String,
    /// The copy the owner was shown; the lock computes its fingerprint once more.
    pub folder: PathBuf,
    pub fingerprint: String,
    /// Later changes to its files need no new approval.
    pub own: bool,
}

pub trait SkillLock: Send + Sync {
    /// Whether this PC has a lock that takes approvals from Feresa.
    fn is_here(&self) -> bool;
    /// How the owner approved the skill `name` with these files, if they did.
    fn approval(&self, name: &str, fingerprint: &str) -> Option<SkillApproval>;
    /// Answers `PermissionDenied` when the owner declines the admin prompt.
    fn pin(&self, pin: Pin) -> BoxFuture<'static, io::Result<()>>;
}

/// The default: no lock, so no skill can be proposed.
pub struct NoSkillLock;

impl SkillLock for NoSkillLock {
    fn is_here(&self) -> bool {
        false
    }

    fn approval(&self, _: &str, _: &str) -> Option<SkillApproval> {
        None
    }

    fn pin(&self, _: Pin) -> BoxFuture<'static, io::Result<()>> {
        Box::pin(std::future::ready(Err(io::ErrorKind::Unsupported.into())))
    }
}

pub struct SystemSkillLock {
    folder: PathBuf,
    as_admin: bool,
}

impl SystemSkillLock {
    /// The lock of this PC. A debug build never reaches it: it uses the stand-in whose folder
    /// `FERESA_SKILL_LOCK` names, without the admin prompt, or none.
    pub fn of_this_pc() -> Option<Self> {
        if cfg!(debug_assertions) {
            let folder = std::env::var_os("FERESA_SKILL_LOCK").filter(|dir| !dir.is_empty())?;
            return Some(Self {
                folder: folder.into(),
                as_admin: false,
            });
        }
        // Where Claude Code reads its managed settings, whatever the environment says.
        cfg!(windows).then(|| Self {
            folder: r"C:\Program Files\ClaudeCode\skill-lock".into(),
            as_admin: true,
        })
    }
}

impl SkillLock for SystemSkillLock {
    fn is_here(&self) -> bool {
        self.folder.join(SCRIPT).is_file()
    }

    fn approval(&self, name: &str, fingerprint: &str) -> Option<SkillApproval> {
        let json = fs::read_to_string(self.folder.join(APPROVED)).ok()?;
        let list: Approved = serde_json::from_str(json.trim_start_matches('\u{feff}')).ok()?;
        if list.skills.iter().any(|it| it.eq_ignore_ascii_case(name)) {
            return Some(SkillApproval::Name);
        }
        let mut pinned = list.pinned.iter();
        let (_, prints) = pinned.find(|(it, _)| it.eq_ignore_ascii_case(name))?;
        let same = prints.iter().any(|print| print == fingerprint);
        same.then_some(SkillApproval::Files)
    }

    fn pin(&self, pin: Pin) -> BoxFuture<'static, io::Result<()>> {
        let (script, as_admin) = (self.folder.join(SCRIPT), self.as_admin);
        Box::pin(async move {
            let arguments = arguments(&script, &pin)?;
            tokio::task::spawn_blocking(move || run(&arguments, as_admin))
                .await
                .map_err(io::Error::other)?
        })
    }
}

/// What `pin.ps1` writes and the lock's hook reads.
#[derive(Deserialize)]
struct Approved {
    skills: Vec<String>,
    #[serde(default)]
    pinned: HashMap<String, Vec<String>>,
}

fn arguments(script: &Path, pin: &Pin) -> io::Result<String> {
    let mut line = "-NoProfile -NonInteractive -ExecutionPolicy Bypass".to_owned();
    let folder = pin.folder.to_string_lossy();
    for (flag, value) in [
        ("-File", script.to_string_lossy().as_ref()),
        ("-Name", &pin.name),
        ("-Fingerprint", &pin.fingerprint),
        ("-Folder", folder.as_ref()),
    ] {
        // A quote would end the argument, and a backslash at its end would take the closing one.
        if value.contains('"') || value.ends_with('\\') {
            return Err(io::Error::other(format!("{value} cannot be passed on")));
        }
        line += &format!(" {flag} \"{value}\"");
    }
    if pin.own {
        line += " -Own";
    }
    Ok(line)
}

/// Runs Windows PowerShell with `arguments` and waits for it to end.
#[cfg(windows)]
fn run(arguments: &str, as_admin: bool) -> io::Result<()> {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_CANCELLED};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, INFINITE, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
        ShellExecuteExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SW_HIDE};

    const POWERSHELL: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
    let verb = wide(if as_admin { "runas" } else { "open" });
    let (program, arguments) = (wide(POWERSHELL), wide(arguments));
    // SAFETY: every field may be zero.
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
    // The core has no window, and Windows leaves the prompt of a program without one blinking in
    // the taskbar. The window in front is the one the owner just pressed Approve in.
    // SAFETY: takes nothing.
    info.hwnd = unsafe { GetForegroundWindow() };
    info.lpVerb = verb.as_ptr();
    info.lpFile = program.as_ptr();
    info.lpParameters = arguments.as_ptr();
    info.nShow = SW_HIDE;
    // SAFETY: `info` and the texts it points to, each ending with a zero, outlive the call.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(ERROR_CANCELLED as i32) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        return Err(err);
    }
    let mut code = 1;
    // SAFETY: SEE_MASK_NOCLOSEPROCESS makes `hProcess` this function's own, and it is closed once.
    unsafe {
        WaitForSingleObject(info.hProcess, INFINITE);
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
    }
    match code {
        0 => Ok(()),
        // What `pin.ps1` ends with when the files are not the ones with this fingerprint.
        3 => Err(io::ErrorKind::InvalidData.into()),
        code => Err(io::Error::other(format!("the skill lock failed ({code})"))),
    }
}

#[cfg(not(windows))]
fn run(_: &str, _: bool) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin(folder: &str, own: bool) -> Pin {
        Pin {
            name: "pdf-tables".into(),
            folder: folder.into(),
            fingerprint: "ab12".into(),
            own,
        }
    }

    #[test]
    fn every_value_stays_one_argument() {
        let script = Path::new(r"C:\Program Files\lock\pin.ps1");
        assert_eq!(
            arguments(script, &pin(r"C:\a b\files", true)).unwrap(),
            r#"-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "C:\Program Files\lock\pin.ps1" -Name "pdf-tables" -Fingerprint "ab12" -Folder "C:\a b\files" -Own"#
        );
        for folder in [r#"C:\a" -Own "b"#, r"C:\a\"] {
            assert!(arguments(script, &pin(folder, false)).is_err(), "{folder}");
        }
    }

    #[test]
    fn only_approved_files_count_as_approved() {
        let dir = tempfile::tempdir().unwrap();
        let lock = SystemSkillLock {
            folder: dir.path().into(),
            as_admin: false,
        };
        assert_eq!(lock.approval("ship", "ab"), None);
        let list = "\u{feff}{\"skills\":[\"Ship\"],\"pinned\":{\"pdf-tables\":[\"ab\",\"cd\"]}}";
        fs::write(dir.path().join(APPROVED), list).unwrap();
        assert_eq!(lock.approval("ship", "zz"), Some(SkillApproval::Name));
        assert_eq!(
            lock.approval("pdf-tables", "cd"),
            Some(SkillApproval::Files)
        );
        assert_eq!(lock.approval("pdf-tables", "zz"), None);
        assert_eq!(lock.approval("other", "ab"), None);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn the_script_gets_what_was_shown_and_its_refusal_comes_back() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("the lock");
        std::fs::create_dir(&folder).unwrap();
        let script = "param([string]$Name, [string]$Fingerprint, [string]$Folder, [switch]$Own)\n\
            if ($Fingerprint -ne 'ab12') { exit 3 }\n\
            \"$Name|$Folder|$Own\" | Set-Content -LiteralPath \"$PSScriptRoot\\got\"\n";
        std::fs::write(folder.join(SCRIPT), script).unwrap();
        let lock = SystemSkillLock {
            folder: folder.clone(),
            as_admin: false,
        };
        assert!(lock.is_here());
        lock.pin(pin(r"C:\a b\files", true)).await.unwrap();
        let got = std::fs::read_to_string(folder.join("got")).unwrap();
        assert_eq!(got.trim(), r"pdf-tables|C:\a b\files|True");

        let other = Pin {
            fingerprint: "cd34".into(),
            ..pin(r"C:\a", false)
        };
        let err = lock.pin(other).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }
}
