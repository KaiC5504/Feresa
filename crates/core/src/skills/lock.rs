//! The owner's skill lock: a hook in Claude Code's admin-only managed settings that lets only
//! approved skills run. Its list is changed by its own `pin.ps1`, which the `Keeper` runs once the
//! owner showed that it is them.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feresa_protocol::{SkillApproval, SkillLockSetParams, SkillLockState, SkillPin, SkillProof};
use futures_util::future::BoxFuture;
use serde::Deserialize;

use super::keeper::{Ask, Denied, Keeper, Said, Skill, hash_of, is_fit};
use crate::instance::new_token;
use crate::store::now_ms;

pub(super) const SCRIPT: &str = "pin.ps1";
const APPROVED: &str = "approved.json";
/// The script reads a few hundred small files.
pub(super) const APPROVES_WITHIN: Duration = Duration::from_secs(60);
/// Beside Claude Code's managed settings, which it reads there whatever the environment says.
pub(super) const LOCK: &str = r"C:\Program Files\ClaudeCode\skill-lock";

pub trait SkillLock: Send + Sync {
    /// Whether this PC has a lock that takes approvals from Feresa.
    fn is_here(&self) -> bool;
    /// How the owner approved the skill `name` with these files, if they did.
    fn approval(&self, name: &str, fingerprint: &str) -> Option<SkillApproval>;
    fn state(&self) -> BoxFuture<'static, Result<SkillLockState, Denied>>;
    /// Changes what shows that it is the owner.
    fn set(&self, to: SkillLockSetParams) -> BoxFuture<'static, Result<(), Denied>>;
    fn approve(
        &self,
        skill: Skill,
        pin: Option<SkillPin>,
    ) -> BoxFuture<'static, Result<(), Denied>>;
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

    fn state(&self) -> BoxFuture<'static, Result<SkillLockState, Denied>> {
        Box::pin(std::future::ready(Ok(NOT_HERE)))
    }

    fn set(&self, _: SkillLockSetParams) -> BoxFuture<'static, Result<(), Denied>> {
        Box::pin(std::future::ready(Err(Denied::NotSetUp)))
    }

    fn approve(&self, _: Skill, _: Option<SkillPin>) -> BoxFuture<'static, Result<(), Denied>> {
        Box::pin(std::future::ready(Err(Denied::NotSetUp)))
    }
}

const NOT_HERE: SkillLockState = SkillLockState {
    here: false,
    proof: None,
    locked_until_ms: None,
};

/// Where the `Keeper` runs.
#[derive(Clone)]
enum Kept {
    #[cfg(windows)]
    Service,
    /// In this program, for the stand-in of a debug build.
    Here {
        private: PathBuf,
        keeper: Arc<Mutex<Keeper>>,
    },
}

impl Kept {
    fn here(folder: &Path) -> Self {
        let private = folder.join("private");
        let keeper = Keeper::new(private.clone(), folder.join(SCRIPT), run_script);
        Self::Here {
            private,
            keeper: Arc::new(Mutex::new(keeper)),
        }
    }

    async fn ask(self, ask: Ask) -> Result<Said, Denied> {
        match self {
            #[cfg(windows)]
            Self::Service => Ok(super::service::ask(ask).await?),
            Self::Here { keeper, .. } => {
                let answer = move || crate::lock(&keeper).answer(ask, now_ms());
                Ok(blocking(answer).await?)
            }
        }
    }

    async fn change(self, ask: Ask) -> Result<(), Denied> {
        match self.ask(ask).await? {
            Said::Done => Ok(()),
            Said::Denied(why) => Err(why),
            Said::State { .. } => Err(io::Error::from(io::ErrorKind::InvalidData).into()),
        }
    }

    /// Sets it up, or with `again` has the one there forget the PIN, and answers with the key for the
    /// first choice.
    async fn set_up(self, again: bool) -> Result<String, Denied> {
        let key = new_token().map_err(io::Error::other)?;
        let hash = hash_of(&key);
        blocking(move || match self {
            #[cfg(windows)]
            Self::Service => super::service::set_up(&hash, again),
            Self::Here { private, .. } => {
                fs::create_dir_all(&private)?;
                Ok(Keeper::begin(&private, &hash)?)
            }
        })
        .await??;
        Ok(key)
    }
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(io::Error::other)
}

pub struct SystemSkillLock {
    folder: PathBuf,
    kept: Kept,
}

impl SystemSkillLock {
    /// The lock of this PC. A debug build never reaches it: it uses the stand-in whose folder
    /// `FERESA_SKILL_LOCK` names, without the admin prompt and the service, or none.
    pub fn of_this_pc() -> Option<Self> {
        if cfg!(debug_assertions) {
            let folder = std::env::var_os("FERESA_SKILL_LOCK").filter(|dir| !dir.is_empty())?;
            return Some(Self::stand_in(folder.into()));
        }
        #[cfg(windows)]
        return Some(Self {
            folder: LOCK.into(),
            kept: Kept::Service,
        });
        #[cfg(not(windows))]
        None
    }

    fn stand_in(folder: PathBuf) -> Self {
        let kept = Kept::here(&folder);
        Self { folder, kept }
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

    fn state(&self) -> BoxFuture<'static, Result<SkillLockState, Denied>> {
        let (here, kept) = (self.is_here(), self.kept.clone());
        Box::pin(async move {
            if !here {
                return Ok(NOT_HERE);
            }
            let (proof, locked_until_ms) = match kept.ask(Ask::State).await? {
                Said::State {
                    proof,
                    locked_until_ms,
                } => (proof, locked_until_ms),
                Said::Denied(Denied::NotSetUp) => (None, None),
                Said::Denied(why) => return Err(why),
                Said::Done => return Err(io::Error::from(io::ErrorKind::InvalidData).into()),
            };
            Ok(SkillLockState {
                here,
                proof,
                locked_until_ms,
            })
        })
    }

    fn set(&self, to: SkillLockSetParams) -> BoxFuture<'static, Result<(), Denied>> {
        let (state, kept) = (self.state(), self.kept.clone());
        Box::pin(async move {
            if to.proof == SkillProof::Pin && !to.pin.as_ref().is_some_and(is_fit) {
                return Err(Denied::PinUnfit);
            }
            // One that does not answer is set up anew, unless the owner thinks that it does.
            let is_new = !to.reset
                && match state.await {
                    Ok(state) => state.proof.is_none(),
                    Err(why) if to.current_pin.is_some() => return Err(why),
                    Err(_) => true,
                };
            let key = if to.reset || is_new {
                Some(kept.clone().set_up(to.reset).await?)
            } else {
                None
            };
            kept.change(Ask::Choose {
                proof: to.proof,
                pin: to.pin,
                current: to.current_pin,
                key,
            })
            .await
        })
    }

    fn approve(
        &self,
        skill: Skill,
        pin: Option<SkillPin>,
    ) -> BoxFuture<'static, Result<(), Denied>> {
        Box::pin(self.kept.clone().change(Ask::Approve { skill, pin }))
    }
}

/// What `pin.ps1` writes and the lock's hook reads.
#[derive(Deserialize)]
struct Approved {
    skills: Vec<String>,
    #[serde(default)]
    pinned: HashMap<String, Vec<String>>,
}

/// What the script is started with. In the service whoever is signed in can ask for it, so nothing
/// but a plain name, a fingerprint and a folder on a drive of this PC gets through.
fn arguments(script: &Path, skill: &Skill) -> io::Result<String> {
    let folder = skill.folder.to_string_lossy();
    let on_a_drive =
        matches!(folder.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic());
    // A quote would end the argument, and a backslash at its end would take the closing one.
    let whole = !folder.ends_with('\\') && !folder.chars().any(|c| c == '"' || c.is_control());
    let print = skill.fingerprint.as_bytes();
    let printed = print.len() == 64 && print.iter().all(u8::is_ascii_hexdigit);
    if !super::is_name(&skill.name) || !printed || !on_a_drive || !whole {
        return Err(io::Error::other(
            "the skill cannot be passed on to the lock",
        ));
    }
    let mut line = format!(
        "-NoProfile -NonInteractive -ExecutionPolicy Bypass -File \"{}\" -Name \"{}\" -Fingerprint \"{}\" -Folder \"{folder}\"",
        script.display(),
        skill.name,
        skill.fingerprint,
    );
    if skill.own {
        line += " -Own";
    }
    Ok(line)
}

/// Has `script` put the skill on the lock's list, and waits for it to end.
#[cfg(windows)]
pub(super) fn run_script(script: &Path, skill: &Skill) -> Result<(), Denied> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    const POWERSHELL: &str = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
    let mut powershell = Command::new(POWERSHELL);
    powershell
        .raw_arg(arguments(script, skill)?)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let started = feresa_agents::spawn_alone_std(&mut powershell)?;
    let ended = wait_for(started)?;
    match ended.code() {
        Some(0) => Ok(()),
        // What `pin.ps1` ends with when the files are not the ones with this fingerprint.
        Some(3) => Err(Denied::FilesChanged),
        code => Err(Denied::Failed {
            message: format!("the skill lock failed ({})", code.unwrap_or(-1)),
        }),
    }
}

/// Nobody else is answered meanwhile, so a script that hangs is ended.
#[cfg(windows)]
fn wait_for(mut script: std::process::Child) -> io::Result<std::process::ExitStatus> {
    let since = std::time::Instant::now();
    loop {
        if let Some(ended) = script.try_wait()? {
            return Ok(ended);
        }
        if since.elapsed() > APPROVES_WITHIN {
            script.kill()?;
            script.wait()?;
            return Err(io::Error::other("the skill lock took too long"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(not(windows))]
pub(super) fn run_script(script: &Path, skill: &Skill) -> Result<(), Denied> {
    arguments(script, skill)?;
    Err(io::Error::from(io::ErrorKind::Unsupported).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(folder: &str, own: bool) -> Skill {
        Skill {
            name: "pdf-tables".into(),
            folder: folder.into(),
            fingerprint: "ab".repeat(32),
            own,
        }
    }

    fn pin(text: &str) -> Option<SkillPin> {
        Some(SkillPin(text.into()))
    }

    fn with_pin(text: &str) -> SkillLockSetParams {
        SkillLockSetParams {
            proof: SkillProof::Pin,
            pin: pin(text),
            current_pin: None,
            reset: false,
        }
    }

    #[test]
    fn every_value_stays_one_argument() {
        let script = Path::new(r"C:\Program Files\lock\pin.ps1");
        let print = "ab".repeat(32);
        assert_eq!(
            arguments(script, &skill(r"C:\a b\files", true)).unwrap(),
            format!(
                r#"-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "C:\Program Files\lock\pin.ps1" -Name "pdf-tables" -Fingerprint "{print}" -Folder "C:\a b\files" -Own"#
            )
        );
        assert!(arguments(script, &skill("C:/a b/files", false)).is_ok());
        for folder in [r#"C:\a" -Own "b"#, "C:\\a\\", r"\\server\share\a", "a", ""] {
            assert!(
                arguments(script, &skill(folder, false)).is_err(),
                "{folder}"
            );
        }
        for name in ["-Own", r#"a" -Own "b"#, ""] {
            let other = Skill {
                name: name.into(),
                ..skill(r"C:\a", false)
            };
            assert!(arguments(script, &other).is_err(), "{name}");
        }
        let other = Skill {
            fingerprint: "ab".into(),
            ..skill(r"C:\a", false)
        };
        assert!(arguments(script, &other).is_err());
    }

    #[test]
    fn only_approved_files_count_as_approved() {
        let dir = tempfile::tempdir().unwrap();
        let lock = SystemSkillLock::stand_in(dir.path().into());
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
    async fn the_script_runs_only_with_the_pin_and_its_refusal_comes_back() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("the lock");
        fs::create_dir(&folder).unwrap();
        let script = "param([string]$Name, [string]$Fingerprint, [string]$Folder, [switch]$Own)\n\
            if (-not $Fingerprint.StartsWith('ab')) { exit 3 }\n\
            \"$Name|$Folder|$Own\" | Set-Content -LiteralPath \"$PSScriptRoot\\got\"\n";
        let lock = SystemSkillLock::stand_in(folder.clone());
        assert!(!lock.state().await.unwrap().here);
        fs::write(folder.join(SCRIPT), script).unwrap();
        let state = lock.state().await.unwrap();
        assert_eq!((state.here, state.proof), (true, None));
        let files = || skill(r"C:\a b\files", true);
        let early = lock.approve(files(), None).await;
        assert_eq!(early, Err(Denied::NotSetUp));

        assert_eq!(lock.set(with_pin("12345")).await, Err(Denied::PinUnfit));
        lock.set(with_pin("moon-comet")).await.unwrap();
        assert_eq!(lock.state().await.unwrap().proof, Some(SkillProof::Pin));
        let wrong = lock.approve(files(), pin("comet-moon")).await;
        assert_eq!(wrong, Err(Denied::PinWrong { tries_left: 2 }));
        assert!(!folder.join("got").exists());

        lock.approve(files(), pin("moon-comet")).await.unwrap();
        let got = fs::read_to_string(folder.join("got")).unwrap();
        assert_eq!(got.trim(), r"pdf-tables|C:\a b\files|True");

        let other = Skill {
            fingerprint: "cd".repeat(32),
            ..skill(r"C:\a", false)
        };
        let changed = lock.approve(other, pin("moon-comet")).await;
        assert_eq!(changed, Err(Denied::FilesChanged));
    }

    #[tokio::test]
    async fn a_forgotten_pin_is_replaced_only_by_setting_it_up_again() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(SCRIPT), "").unwrap();
        let lock = SystemSkillLock::stand_in(dir.path().into());
        lock.set(with_pin("moon-comet")).await.unwrap();
        let missing = lock.set(with_pin("other-pin")).await;
        assert_eq!(missing, Err(Denied::PinMissing));
        let again = SkillLockSetParams {
            reset: true,
            ..with_pin("other-pin")
        };
        lock.set(again).await.unwrap();
        let to_button = SkillLockSetParams {
            proof: SkillProof::Button,
            pin: None,
            current_pin: pin("other-pin"),
            reset: false,
        };
        lock.set(to_button.clone()).await.unwrap();
        assert_eq!(lock.state().await.unwrap().proof, Some(SkillProof::Button));

        // One that cannot answer any more is set up again too.
        fs::write(dir.path().join("private").join("kept.json"), "{").unwrap();
        assert!(lock.state().await.is_err());
        assert!(lock.set(to_button).await.is_err());
        lock.set(with_pin("moon-comet")).await.unwrap();
        assert_eq!(lock.state().await.unwrap().proof, Some(SkillProof::Pin));
    }
}
