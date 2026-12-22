use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const HELPER_FILE: &str = "helper.json";
pub const HELPER_LOCK: &str = "helper.lock";

/// `\\.\pipe\feresa-helper-<16 hex>` for a data folder. Every spelling of one folder gives the
/// same name: relative or absolute, with or without `\\?\`, any case, trailing separators.
pub fn pipe_name(data_dir: &Path) -> String {
    let absolute = std::path::absolute(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let simple = dunce::simplified(&absolute).to_string_lossy();
    let folder = simple.trim_end_matches(['\\', '/']).to_lowercase();
    let digest = Sha256::digest(folder.as_bytes());
    let mut name = String::from(r"\\.\pipe\feresa-helper-");
    for byte in &digest[..8] {
        write!(name, "{byte:02x}").unwrap();
    }
    name
}

/// Whether a program file named `running` is `exe` or a copy an update set aside while it ran:
/// `<stem>.old.exe`, or either name with `.<pid>-<n>.failed` after it.
pub fn is_program(running: &str, exe: &str) -> bool {
    let running = running.to_lowercase();
    let exe = exe.to_lowercase();
    let name = running
        .strip_suffix(".failed")
        .and_then(|name| name.rsplit_once('.'))
        .filter(|(_, tag)| {
            tag.split_once('-').is_some_and(|(pid, n)| {
                [pid, n]
                    .iter()
                    .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
            })
        })
        .map_or(running.as_str(), |(name, _)| name);
    let stem = exe.strip_suffix(".exe").unwrap_or(&exe);
    name == exe || name.strip_prefix(stem) == Some(".old.exe")
}

/// What a core needs to reach the running helper, in `helper.json` in the data folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperFile {
    pub pid: u32,
    pub pipe: String,
    pub token: String,
    pub build: String,
    /// `[min, max]` the running helper speaks.
    pub protocol: [u32; 2],
}

impl HelperFile {
    /// `NotFound` with no helper file, `InvalidData` for one that does not parse.
    pub fn read(data_dir: &Path) -> io::Result<HelperFile> {
        let bytes = fs::read(data_dir.join(HELPER_FILE))?;
        serde_json::from_slice(&bytes)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
    }

    /// Writes a temp file and renames it into place, so a reader never sees half a file.
    pub fn write(&self, data_dir: &Path) -> io::Result<()> {
        let temp = data_dir.join(format!("{HELPER_FILE}.tmp"));
        fs::write(&temp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(&temp, data_dir.join(HELPER_FILE))
    }

    pub fn remove(data_dir: &Path) -> io::Result<()> {
        match fs::remove_file(data_dir.join(HELPER_FILE)) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }
}
