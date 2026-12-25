//! The helper's files in the data folder: `helper.lock`, the build it reports, and
//! `logs/helper.log`. `helper.json` itself is `HelperFile` in the protocol crate.

use std::fmt::{Display, Write as _};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow};
use feresa_helper_protocol::Slot;
use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;

/// Past it the log starts again, keeping the one before as `helper.old.log`.
const LOG_LIMIT: u64 = 1 << 20;

/// The exclusive lock on the slot's lock file, held while the helper runs; Windows releases it when
/// the process dies.
pub(super) fn lock(data_dir: &Path, slot: Slot) -> anyhow::Result<File> {
    let path = data_dir.join(slot.lock());
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(anyhow!("another helper holds {}", path.display())),
        Err(TryLockError::Error(err)) => {
            Err(anyhow!(err).context(format!("locking {}", path.display())))
        }
    }
}

/// The first 16 hex digits of the SHA-256 of the running program.
pub(super) fn own_build() -> anyhow::Result<String> {
    let exe = std::env::current_exe().context("finding the helper's own file")?;
    let bytes = fs::read(&exe).with_context(|| format!("reading {}", exe.display()))?;
    Ok(Sha256::digest(bytes)[..8]
        .iter()
        .fold(String::with_capacity(16), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        }))
}

/// Why the helper did what it did: starts, refusals, cores leaving and started again. Never
/// anything a child wrote.
pub(super) struct Log(PathBuf);

impl Log {
    pub(super) fn open(data_dir: &Path) -> Log {
        let dir = data_dir.join("logs");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("helper.log");
        if fs::metadata(&path).is_ok_and(|meta| meta.len() > LOG_LIMIT) {
            let _ = fs::rename(&path, dir.join("helper.old.log"));
        }
        Log(path)
    }

    pub(super) fn line(&self, what: impl Display) {
        let mut t = SYSTEMTIME::default();
        // SAFETY: `t` is the struct the call fills.
        unsafe { GetLocalTime(&mut t) };
        let line = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} [{}] {what}\n",
            t.wYear,
            t.wMonth,
            t.wDay,
            t.wHour,
            t.wMinute,
            t.wSecond,
            t.wMilliseconds,
            std::process::id()
        );
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&self.0) {
            let _ = file.write_all(line.as_bytes());
        }
    }
}
