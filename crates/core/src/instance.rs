use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;

use anyhow::{Context, anyhow};
use serde::{Deserialize, Serialize};

use crate::StartError;

pub const INSTANCE_FILE: &str = "core.json";
const LOCK_FILE: &str = "core.lock";

/// What a client needs to reach the running core.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceFile {
    pub port: u16,
    pub token: String,
    pub pid: u32,
    pub protocol_version: u32,
    /// Whether the chats' agents and the terminals' shells run in the helper, so they outlive
    /// this core.
    #[serde(default)]
    pub helper: bool,
    /// An update's core failed, and this is the one from before it.
    #[serde(default)]
    pub went_back: bool,
}

impl InstanceFile {
    pub(crate) fn write(&self, data_dir: &Path) -> anyhow::Result<()> {
        write_whole(data_dir, INSTANCE_FILE, self)
    }
}

/// Writes a temp file and renames it into place, so a reader never sees half a file.
pub(crate) fn write_whole(
    data_dir: &Path,
    name: &str,
    what: &impl Serialize,
) -> anyhow::Result<()> {
    let temp = data_dir.join(format!("{name}.tmp"));
    fs::write(&temp, serde_json::to_vec_pretty(what)?)
        .with_context(|| format!("writing {}", temp.display()))?;
    fs::rename(&temp, data_dir.join(name))
        .with_context(|| format!("renaming {} into place", temp.display()))
}

pub(crate) fn remove_instance_file(data_dir: &Path) -> io::Result<()> {
    match fs::remove_file(data_dir.join(INSTANCE_FILE)) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// The exclusive lock on `core.lock`, held while the core runs. Windows releases it if the
/// process dies, so a crash never leaves the folder locked.
pub struct InstanceLock {
    _file: File,
}

fn lock_file(path: &Path) -> anyhow::Result<File> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .with_context(|| format!("opening {}", path.display()))
}

/// `lock`, once the core that holds it has let go of it.
pub(crate) fn lock_once_free(data_dir: &Path) -> anyhow::Result<InstanceLock> {
    let path = data_dir.join(LOCK_FILE);
    let file = lock_file(&path)?;
    file.lock()
        .with_context(|| format!("waiting for {}", path.display()))?;
    Ok(InstanceLock { _file: file })
}

pub(crate) fn lock(data_dir: &Path) -> Result<InstanceLock, StartError> {
    let path = data_dir.join(LOCK_FILE);
    let file = lock_file(&path)?;
    match file.try_lock() {
        Ok(()) => Ok(InstanceLock { _file: file }),
        Err(TryLockError::WouldBlock) => Err(StartError::AlreadyRunning),
        Err(TryLockError::Error(err)) => Err(anyhow!(err)
            .context(format!("locking {}", path.display()))
            .into()),
    }
}

/// 32 random bytes as hex.
pub(crate) fn new_token() -> anyhow::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|err| anyhow!("the system gave no random bytes: {err}"))?;
    Ok(bytes
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        }))
}
