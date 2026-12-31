//! The hosts of this PC's SSH settings: signing in to one in a terminal, and its folders and
//! files beside it. Everything goes through the installed `ssh`, so the owner's own keys, agent
//! and settings are what lets Feresa in.

mod settings;
mod sftp;
mod shell;
pub(crate) mod transfers;

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::process::{Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_agents::spawn_alone;
use feresa_protocol::{DevicePlaceKind, RpcError, SshEntry, SshFile, SshFolder};
use futures_util::StreamExt;
use futures_util::future::join_all;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::time::Instant;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use self::sftp::{CHUNK, Failure, OpenFile, Sftp};
use self::transfers::Transfers;
use crate::lock;
use crate::router::{bad_request, blocking, not_found, unavailable};

/// For a connection nobody can type into: it fails rather than asks, and notices within half a
/// minute that the host is gone. What the owner set up for their own sign-ins stays out of it.
const UNSEEN: [&str; 9] = [
    "BatchMode=yes",
    "ConnectTimeout=10",
    "ServerAliveInterval=10",
    "ServerAliveCountMax=3",
    "ClearAllForwardings=yes",
    "ControlMaster=no",
    "ControlPath=none",
    "RemoteCommand=none",
    "RequestTTY=no",
];
/// A connection nobody used for this long is closed.
const IDLE: Duration = Duration::from_secs(5 * 60);
/// How long a terminal waits to learn what kind of host it signs in to.
const LEARN: Duration = Duration::from_secs(8);
const MOST_READ: usize = 20_000;
const MOST_SHOWN: usize = 2_000;
const MOST_TEXT: u64 = 2 * 1024 * 1024;
const MOST_PICTURE: u64 = 8 * 1024 * 1024;
const AT_ONCE: usize = 64;

/// What `ssh` is here, and where it finds and leaves things.
#[derive(Debug, Clone)]
pub struct SshSetup {
    pub exe: PathBuf,
    /// The file that names the hosts.
    pub settings: PathBuf,
    /// `settings` is not the one `ssh` reads by itself.
    pub settings_named: bool,
    /// Run here in place of the one on a host, which so needs none.
    pub file_server: Option<PathBuf>,
    pub downloads: PathBuf,
}

impl SshSetup {
    /// The owner's own.
    pub fn of_this_pc() -> SshSetup {
        let home = PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default());
        let windows = std::env::var_os("SystemRoot").map(PathBuf::from);
        let exe = windows
            .map(|dir| dir.join("System32").join("OpenSSH").join("ssh.exe"))
            .filter(|exe| exe.is_file())
            .unwrap_or_else(|| PathBuf::from("ssh"));
        SshSetup {
            exe,
            settings: home.join(".ssh").join("config"),
            settings_named: false,
            file_server: None,
            downloads: crate::paths::place(DevicePlaceKind::Downloads)
                .unwrap_or_else(|| home.join("Downloads")),
        }
    }

    fn command(&self, host: &str) -> Command {
        let mut command = match &self.file_server {
            Some(server) => Command::new(server),
            None => {
                let mut ssh = Command::new(&self.exe);
                ssh.args(self.settings_args());
                for option in UNSEEN {
                    ssh.args(["-o", option]);
                }
                ssh.args(["-s", host, "sftp"]);
                ssh
            }
        };
        command.creation_flags(CREATE_NO_WINDOW);
        command
    }

    fn settings_args(&self) -> Vec<OsString> {
        if self.settings_named {
            vec!["-F".into(), self.settings.clone().into()]
        } else {
            Vec::new()
        }
    }
}

type Slot = Arc<tokio::sync::Mutex<Option<Open>>>;

struct Open {
    sftp: Arc<Sftp>,
    used: Instant,
}

pub struct Ssh {
    setup: SshSetup,
    /// By host. A slot is locked while its connection is made, so two callers share one.
    open: Mutex<HashMap<String, Slot>>,
    /// The hosts known to have a Unix shell.
    unix: Mutex<HashSet<String>>,
    pub(crate) transfers: Transfers,
}

impl Ssh {
    pub(crate) fn new(setup: SshSetup) -> Ssh {
        Ssh {
            setup,
            open: Mutex::default(),
            unix: Mutex::default(),
            transfers: Transfers::default(),
        }
    }

    pub(crate) async fn hosts(&self) -> Result<Vec<String>, RpcError> {
        let settings = self.setup.settings.clone();
        blocking(move || settings::hosts(&settings)).await
    }

    /// What the host's `sh` says to a script. `ssh` itself ends with 255 when it does not get there.
    pub(crate) async fn run(&self, host: &str, script: &str) -> io::Result<Output> {
        let mut ssh = Command::new(&self.setup.exe);
        ssh.args(self.setup.settings_args());
        for option in UNSEEN {
            ssh.args(["-o", option]);
        }
        ssh.args([host, "sh -s"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .creation_flags(CREATE_NO_WINDOW);
        let mut child = spawn_alone(&mut ssh)?;
        if let Some(mut pipe) = child.stdin.take() {
            // One that does not get there reads nothing, and says why at its end.
            let _ = pipe.write_all(script.as_bytes()).await;
        }
        child.wait_with_output().await
    }

    /// What signs in to the host in a terminal. Waits to learn whether its shell can say where it
    /// is; one that takes no key, or does not answer, is left to say so in the terminal itself.
    pub(crate) async fn sign_in(&self, host: &str) -> Result<(PathBuf, Vec<OsString>), RpcError> {
        checked(host)?;
        let mut args = self.setup.settings_args();
        if self.is_unix(host).await {
            // `ssh` takes no command beside the one that the settings may have.
            args.extend(["-o", "RemoteCommand=none", "-t", host, shell::LOGIN].map(Into::into));
        } else {
            args.push(host.into());
        }
        Ok((self.setup.exe.clone(), args))
    }

    async fn is_unix(&self, host: &str) -> bool {
        if lock(&self.unix).contains(host) {
            return true;
        }
        let home = async { self.sftp(host).await.ok()?.real_path(".").await.ok() };
        let home = tokio::time::timeout(LEARN, home).await.ok().flatten();
        // Windows' own server has the drive there: `/C:/Users/me`.
        let unix = home.is_some_and(|home| home.starts_with('/') && home.get(2..3) != Some(":"));
        if unix {
            lock(&self.unix).insert(host.to_owned());
        }
        unix
    }

    /// The host's connection, made anew when there is none or it ended.
    async fn sftp(&self, host: &str) -> Result<Arc<Sftp>, Failure> {
        let slot = lock(&self.open).entry(host.to_owned()).or_default().clone();
        let mut open = slot.lock().await;
        if let Some(open) = open.as_mut()
            && !open.sftp.ended()
        {
            open.used = Instant::now();
            return Ok(open.sftp.clone());
        }
        let sftp = Arc::new(Sftp::connect(self.setup.command(host)).await?);
        *open = Some(Open {
            sftp: sftp.clone(),
            used: Instant::now(),
        });
        tokio::spawn(close_when_idle(slot.clone(), Arc::downgrade(&sftp)));
        Ok(sftp)
    }

    /// Runs `work` on the host's connection, and once more on a new one when it turns out that the
    /// old one ended since. Only for work that may be done twice.
    async fn on<T, W>(&self, host: &str, work: impl Fn(Arc<Sftp>) -> W) -> Result<T, Failure>
    where
        W: Future<Output = Result<T, Failure>>,
    {
        match work(self.sftp(host).await?).await {
            Err(Failure::Gone(_)) => work(self.sftp(host).await?).await,
            done => done,
        }
    }

    pub(crate) async fn folder(
        &self,
        host: &str,
        path: Option<&str>,
    ) -> Result<SshFolder, RpcError> {
        checked(host)?;
        self.on(host, |sftp| async move { read_folder(&sftp, path).await })
            .await
            .map_err(|failure| explain(host, path.unwrap_or("The home folder"), failure))
    }

    pub(crate) async fn file(&self, host: &str, path: &str) -> Result<SshFile, RpcError> {
        checked(host)?;
        self.on(host, |sftp| async move { read_file(&sftp, path).await })
            .await
            .map_err(|failure| explain(host, last_name(path), failure))
    }
}

async fn close_when_idle(slot: Slot, sftp: std::sync::Weak<Sftp>) {
    loop {
        tokio::time::sleep(IDLE / 5).await;
        let mut open = slot.lock().await;
        let Some(this) = open.as_ref() else { return };
        if !std::ptr::eq(Arc::as_ptr(&this.sftp), sftp.as_ptr()) {
            return;
        }
        // Whoever else holds it is using it.
        let idle = this.used.elapsed() >= IDLE && Arc::strong_count(&this.sftp) == 1;
        if idle || this.sftp.ended() {
            *open = None;
            return;
        }
    }
}

async fn read_folder(sftp: &Arc<Sftp>, path: Option<&str>) -> Result<SshFolder, Failure> {
    let path = match path {
        Some(path) => path.to_owned(),
        None => sftp.real_path(".").await?,
    };
    let mut found = sftp.list(&path, MOST_READ).await?;
    let links = found.iter_mut().filter(|(_, attrs)| attrs.is_link());
    let links = links.map(|(name, attrs)| {
        let to = join(&path, name);
        async move {
            // One that leads nowhere stays a link, which shows as a file.
            if let Ok(target) = sftp.stat(&to).await {
                *attrs = target;
            }
        }
    });
    let links: Vec<_> = links.collect();
    futures_util::stream::iter(links)
        .buffer_unordered(AT_ONCE)
        .collect::<()>()
        .await;
    found.sort_by_cached_key(|(name, attrs)| {
        (!attrs.is_folder(), name.to_lowercase(), name.clone())
    });
    let left_out = found.len().saturating_sub(MOST_SHOWN) as u32;
    found.truncate(MOST_SHOWN);
    let entries = found
        .into_iter()
        .map(|(name, attrs)| SshEntry {
            folder: attrs.is_folder(),
            size: attrs.size.filter(|_| !attrs.is_folder()),
            name,
        })
        .collect();
    Ok(SshFolder {
        path,
        entries,
        left_out,
    })
}

async fn read_file(sftp: &Arc<Sftp>, path: &str) -> Result<SshFile, Failure> {
    let attrs = sftp.stat(path).await?;
    let size = attrs.size.unwrap_or(0);
    if !attrs.is_file() {
        return Ok(SshFile::Other { size });
    }
    let file = sftp.open(path).await?;
    let start = file.read(0, CHUNK).await?;
    let media_type = picture(&start);
    let most = if media_type.is_some() {
        MOST_PICTURE
    } else {
        MOST_TEXT
    };
    if media_type.is_none() && start.contains(&0) {
        return Ok(SshFile::Other { size });
    }
    if size > most {
        return Ok(SshFile::TooBig { size });
    }
    let Some(bytes) = read_rest(&file, start, most).await? else {
        return Ok(SshFile::TooBig { size });
    };
    // Files of `/proc` say they are empty.
    let size = bytes.len() as u64;
    Ok(match media_type {
        Some(media_type) => SshFile::Picture {
            media_type: media_type.to_owned(),
            data: BASE64.encode(&bytes),
            size,
        },
        None => SshFile::Text {
            text: String::from_utf8(bytes)
                .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned()),
            size,
        },
    })
}

/// All of the file after its first chunk; `None` when that is over `most`.
async fn read_rest(
    file: &OpenFile,
    mut bytes: Vec<u8>,
    most: u64,
) -> Result<Option<Vec<u8>>, Failure> {
    let mut ended = bytes.len() < CHUNK as usize;
    while !ended {
        if bytes.len() as u64 > most {
            return Ok(None);
        }
        let at = bytes.len() as u64;
        let parts = (0..16).map(|part| file.read(at + part * u64::from(CHUNK), CHUNK));
        for part in join_all(parts).await {
            let part = part?;
            if !ended {
                bytes.extend_from_slice(&part);
                ended = part.len() < CHUNK as usize;
            }
        }
    }
    Ok((bytes.len() as u64 <= most).then_some(bytes))
}

/// The kind of picture a file's first bytes say it is.
fn picture(start: &[u8]) -> Option<&'static str> {
    match start {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some("image/webp"),
        _ => None,
    }
}

fn checked(host: &str) -> Result<(), RpcError> {
    if settings::is_host(host) {
        Ok(())
    } else {
        Err(bad_request(format!("\u{201c}{host}\u{201d} is no host.")))
    }
}

fn join(folder: &str, name: &str) -> String {
    format!("{}/{name}", folder.trim_end_matches('/'))
}

fn last_name(path: &str) -> &str {
    path.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path)
}

/// In words for the owner; `what` is the file or folder it was about.
fn explain(host: &str, what: &str, failure: Failure) -> RpcError {
    match failure {
        Failure::Gone(said) => unavailable(why_gone(host, &said)),
        Failure::NotThere => not_found(format!("{what} is not on {host} any more.")),
        Failure::Denied => bad_request(format!("{host} does not let you do that with {what}.")),
        Failure::Refused(said) if said.is_empty() => {
            unavailable(format!("{host} could not do that with {what}."))
        }
        Failure::Refused(said) => {
            unavailable(format!("{host} could not do that with {what}: {said}"))
        }
    }
}

/// From what `ssh` said as it ended.
fn why_gone(host: &str, said: &str) -> String {
    let lower = said.to_lowercase();
    let says = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    if says(&["identification has changed"]) {
        format!(
            "{host} answers with another key than before. Sign in from the command line to see what ssh says about it."
        )
    } else if says(&["host key verification failed"]) {
        format!(
            "This PC has not signed in to {host} before. Answer the question in the command line, then try again."
        )
    } else if says(&["permission denied", "too many authentication failures"]) {
        format!(
            "{host} did not take a key from this PC. Its folders need one; a password only works in the command line."
        )
    } else if says(&["could not resolve", "name or service not known"]) {
        format!("No computer was found at the address of {host}.")
    } else if said == sftp::TALKS {
        format!(
            "{host} writes something as it signs in, often from ~/.bashrc, so its folders cannot be read. It may write only when someone is at the command line."
        )
    } else if says(&["subsystem request failed"]) {
        format!("{host} does not share its files: SFTP is off there.")
    } else if says(&[
        "timed out",
        "refused",
        "unreachable",
        "no route",
        "not responding",
    ]) {
        format!("{host} does not answer.")
    } else {
        match said.lines().last().map(str::trim) {
            Some(last) if !last.is_empty() => format!("The connection to {host} ended: {last}"),
            _ => format!("The connection to {host} ended."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_why_a_connection_ended() {
        for (said, words) in [
            (
                "me@vps: Permission denied (publickey,password).",
                "did not take a key",
            ),
            ("Host key verification failed.", "not signed in to vps"),
            (
                "@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @\nHost key verification failed.",
                "another key",
            ),
            (
                "ssh: Could not resolve hostname vps: No such host is known.",
                "No computer",
            ),
            (
                "ssh: connect to host vps port 22: Connection refused",
                "does not answer",
            ),
            ("subsystem request failed on channel 0", "SFTP is off"),
            ("first\nkex_exchange: odd", "ended: kex_exchange: odd"),
            ("", "The connection to vps ended."),
        ] {
            let why = why_gone("vps", said);
            assert!(why.contains(words), "{said:?} gave {why:?}");
        }
    }

    #[test]
    fn nothing_that_ssh_takes_for_an_option_is_a_host() {
        for host in ["vps", "me@203.0.113.7", "fe80::1", "a.b-c_d"] {
            assert!(checked(host).is_ok(), "{host}");
        }
        for host in ["", "-oProxyCommand=calc", "a b", "a;b", "$(a)", "a\nb", "*"] {
            assert!(checked(host).is_err(), "{host}");
        }
    }
}
