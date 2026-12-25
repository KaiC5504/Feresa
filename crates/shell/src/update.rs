//! Swapping in a build staged by `tools/update.ps1` beside the running one. Windows lets a running
//! program's file be renamed, so each program is renamed to `.old.exe` and the new one moved into
//! its place; the running processes carry on from the renamed files until they exit.

use std::fs;
use std::io::{self, Read};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use feresa_helper_protocol::{HelperFile, is_program, negotiate};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::next_core::NextCore;
use crate::takeover::LEAVES_PAGES;
use crate::window_files;

pub const DESKTOP_EXE: &str = "feresa.exe";
pub const CORE_EXE: &str = "feresa-core.exe";
pub const HELPER_EXE: &str = "feresa-helper.exe";
/// The first window protocol whose core knows `core.handover`.
const HANDOVER_PROTOCOL: u32 = 4;
const DB_FILE: &str = "feresa.db";
const MANIFEST: &str = "manifest.json";
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// The manifest of the build last swapped in, kept beside the programs.
const INSTALLED: &str = "feresa-build.json";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Stamp {
    pub size: u64,
    /// Lowercase hex.
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct Manifest {
    pub app_version: String,
    pub protocol_version: u32,
    /// How many database migrations the core knows; a core that knows fewer cannot open the data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    pub built_ms: u64,
    pub desktop: Stamp,
    pub core: Stamp,
    /// Builds without the helper program leave the installed one as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helper: Option<Stamp>,
    /// `[min, max]` of the helper protocol the staged core speaks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub helper_protocol: Option<[u32; 2]>,
    /// The name of the folder with the window's files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    /// The flag by which its window comes while the web pages stay in the one before it (`takeover::LEAVES_PAGES`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leaves_pages: Option<String>,
    /// The device that sent the build; `None` when it was staged here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_from: Option<String>,
}

pub fn parse_manifest(text: &[u8]) -> Result<Manifest, String> {
    // PowerShell may write a byte order mark.
    let text = text.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(text);
    serde_json::from_slice(text).map_err(|err| format!("The staged manifest cannot be read: {err}"))
}

pub fn stamp_of(path: &Path) -> io::Result<Stamp> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 16];
    let mut size = 0u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        size += read as u64;
        hasher.update(&buffer[..read]);
    }
    let sha256 = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok(Stamp { size, sha256 })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionLine {
    pub protocol: u32,
    pub schema: Option<u32>,
    /// `[min, max]` of the helper protocol.
    pub helper: Option<[u32; 2]>,
}

/// `feresa-core 0.1.0 (protocol 5, schema 8, helper-protocol 1-2)`; older builds leave out the
/// helper range, and older still the schema.
pub fn parse_version_line(line: &str) -> Option<VersionLine> {
    let inside = line.split_once('(')?.1.trim().strip_suffix(')')?;
    let mut protocol = None;
    let mut schema = None;
    let mut helper = None;
    for part in inside.split(',') {
        match part.trim().split_once(' ')? {
            ("protocol", n) => protocol = n.trim().parse().ok(),
            ("schema", n) => schema = n.trim().parse().ok(),
            ("helper-protocol", range) => {
                helper = range
                    .trim()
                    .split_once('-')
                    .and_then(|(min, max)| Some([min.parse().ok()?, max.parse().ok()?]));
            }
            _ => {}
        }
    }
    Some(VersionLine {
        protocol: protocol?,
        schema,
        helper,
    })
}

/// What a core program says of itself through `--version`.
pub fn core_version(core_exe: &Path) -> Option<VersionLine> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    let out = Command::new(core_exe)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    parse_version_line(String::from_utf8_lossy(&out.stdout).trim())
}

/// What is installed and running now, as far as can be told.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Installed {
    /// The running core's, from its `core.json`; `None` when no core runs.
    pub running_protocol: Option<u32>,
    /// The running core's children live in the helper, from its `core.json`.
    pub running_core_helper: bool,
    /// The running core can give its turn to one that waits, from its `core.json`.
    pub running_core_gives_turns: bool,
    /// What the running helper speaks; see `running_helper`.
    pub running_helper_protocol: Option<[u32; 2]>,
    /// The installed core program's, from `--version`.
    pub protocol: Option<u32>,
    pub schema: Option<u32>,
    /// The program of the window that runs.
    pub window_program: Option<String>,
    /// The build whose interface the window shows.
    pub window: Option<String>,
    /// From the manifest of the build last swapped in.
    pub built_ms: Option<u64>,
}

pub fn installed_built_ms(install_dir: &Path) -> Option<u64> {
    let text = fs::read(install_dir.join(INSTALLED)).ok()?;
    parse_manifest(&text).ok().map(|m| m.built_ms)
}

/// The `[min, max]` from `helper.json`, only while its pid runs the helper program from
/// `install_dir` or a copy updates set aside there: another folder's helper, or a
/// reused pid, says nothing about the helper this install's core talks to.
pub fn running_helper(data_dir: &Path, install_dir: &Path) -> Option<[u32; 2]> {
    let file = HelperFile::read(data_dir).ok()?;
    let image = crate::core_link::image_of(file.pid)?;
    let named = is_program(image.file_name()?.to_str()?, HELPER_EXE);
    let folder = fs::canonicalize(image.parent()?).ok()?;
    let install = fs::canonicalize(install_dir).ok()?;
    (named && folder.as_os_str().eq_ignore_ascii_case(install.as_os_str())).then_some(file.protocol)
}

/// A staged build that differs from the running one. `with_core` means the core must restart too.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Ready {
    pub app_version: String,
    pub built_ms: u64,
    pub with_core: bool,
    /// A core update that stops nothing: the running core leaves its children to the helper and
    /// the new core picks them up.
    pub seamless: bool,
    /// The helper's file is swapped too; a running helper carries on from the old one.
    pub helper_changed: bool,
    /// Only the interface differs from the window that runs, which can take it in as it is.
    pub in_place: bool,
    /// The next core warms up beside the running one and takes over in one step, so nobody
    /// notices it.
    pub no_gap: bool,
    /// The window that runs is the staged one, interface and all.
    pub same_window: bool,
    /// Its window can come while the web pages stay in the one that runs.
    pub leaves_pages: bool,
    /// The device that sent it. Such a build puts itself in once nothing runs, a new core too.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent_from: Option<String>,
    #[serde(skip)]
    pub manifest: Box<Manifest>,
}

impl Ready {
    /// Whether it does no more than the page offered: a core that hands over stops nothing, so it
    /// may go in where a restart was agreed to, never the other way. The same goes for a window that
    /// stays where a new one was agreed to.
    pub fn fits_offer(&self, with_core: bool, seamless: bool, in_place: bool) -> bool {
        self.with_core == with_core && (self.seamless || !seamless) && (self.in_place || !in_place)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Nothing,
    Ready(Ready),
    /// Never offered: swapping it in would break what runs now.
    Refused(String),
}

pub fn compare(
    staged: &Manifest,
    installed: &Installed,
    desktop_changed: bool,
    core_changed: bool,
    helper_changed: bool,
) -> Verdict {
    match installed.built_ms {
        Some(built) if staged.built_ms == built => return Verdict::Nothing,
        Some(built) if staged.built_ms < built => {
            return Verdict::Refused("The staged build is older than the installed one.".into());
        }
        _ => {}
    }
    if let Some(protocol) = installed.protocol
        && staged.protocol_version < protocol
    {
        return Verdict::Refused(format!(
            "The staged build speaks protocol {}, older than the installed {protocol}.",
            staged.protocol_version
        ));
    }
    if let (Some(staged_schema), Some(schema)) = (staged.schema_version, installed.schema)
        && staged_schema < schema
    {
        return Verdict::Refused(format!(
            "The staged core knows {staged_schema} database versions, fewer than the installed {schema}; it could not open the data."
        ));
    }
    if !desktop_changed && !core_changed && !helper_changed {
        return Verdict::Nothing;
    }
    let with_core = !window_only(staged, installed, core_changed);
    let seamless = with_core && hands_over(staged, installed);
    Verdict::Ready(Ready {
        app_version: staged.app_version.clone(),
        built_ms: staged.built_ms,
        with_core,
        seamless,
        helper_changed,
        in_place: false,
        // One that fails goes back to the running core, which this window could then not talk to
        // had it come with another protocol.
        no_gap: seamless
            && installed.running_core_gives_turns
            && installed.running_protocol == Some(staged.protocol_version),
        same_window: staged.window.is_some() && staged.window == installed.window,
        leaves_pages: staged.leaves_pages.as_deref() == Some(LEAVES_PAGES),
        sent_from: staged.sent_from.clone(),
        manifest: Box::new(staged.clone()),
    })
}

/// Whether the staged build can leave the running core alone: its core program is byte for byte
/// the installed one (`core_changed` hashes the file itself, since a hand build beside it leaves
/// `feresa-build.json` stale), and the running core and the installed program both speak its
/// protocol and know its database steps. Anything unknown counts as a change.
pub fn window_only(staged: &Manifest, installed: &Installed, core_changed: bool) -> bool {
    !core_changed
        && installed.running_protocol == Some(staged.protocol_version)
        && installed.protocol == Some(staged.protocol_version)
        && installed.schema == staged.schema_version
}

/// Whether the running core can leave its children to the helper for the staged core: it knows
/// `core.handover`, its children are in the helper, and the staged core speaks a protocol the
/// running helper speaks. Anything unknown counts as no.
fn hands_over(staged: &Manifest, installed: &Installed) -> bool {
    installed
        .running_protocol
        .is_some_and(|protocol| protocol >= HANDOVER_PROTOCOL)
        && installed.running_core_helper
        && staged
            .helper_protocol
            .zip(installed.running_helper_protocol)
            .is_some_and(|(core, helper)| negotiate(core, helper).is_some())
}

pub fn manifest_path(update_dir: &Path) -> PathBuf {
    update_dir.join(MANIFEST)
}

const STILL_WRITING: &str = "The staged build is still being written. Try again in a moment.";

/// What the staged build in `update_dir` would change in `install_dir`. Its programs must match
/// the manifest, so a build that is still being copied is never offered.
pub fn check(
    update_dir: &Path,
    install_dir: &Path,
    installed: &Installed,
) -> Result<Verdict, String> {
    let manifest = match fs::read(manifest_path(update_dir)) {
        Ok(text) => parse_manifest(&text)?,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Verdict::Nothing),
        Err(err) => return Err(format!("The staged manifest cannot be read: {err}")),
    };
    let staged = [(DESKTOP_EXE, &manifest.desktop), (CORE_EXE, &manifest.core)]
        .into_iter()
        .chain(manifest.helper.as_ref().map(|helper| (HELPER_EXE, helper)));
    for (name, stamp) in staged {
        match stamp_of(&update_dir.join(name)) {
            Ok(staged) if staged == *stamp => {}
            _ => return Err(STILL_WRITING.into()),
        }
    }
    let data_dir = update_dir.parent().unwrap_or(update_dir);
    if manifest
        .window
        .as_ref()
        .is_some_and(|name| !window_files::is_whole(data_dir, name))
    {
        return Err(STILL_WRITING.into());
    }
    let changed =
        |name: &str, stamp: &Stamp| stamp_of(&install_dir.join(name)).ok().as_ref() != Some(stamp);
    let mut verdict = compare(
        &manifest,
        installed,
        changed(DESKTOP_EXE, &manifest.desktop),
        changed(CORE_EXE, &manifest.core),
        manifest
            .helper
            .as_ref()
            .is_some_and(|helper| changed(HELPER_EXE, helper)),
    );
    if let Verdict::Ready(ready) = &mut verdict {
        let program = manifest
            .window
            .as_ref()
            .and_then(|name| window_files::program(&window_files::folder(data_dir, name)));
        ready.in_place = program.is_some() && program == installed.window_program;
    }
    Ok(verdict)
}

/// Has `core_exe` (the staged core, which knows `--backup` whatever the running one knows)
/// snapshot the database, so a backup from just before the running core stops always exists.
/// A data folder without its database stops the update: the running core may hold the only copy.
pub fn back_up(core_exe: &Path, data_dir: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    if !data_dir.join(DB_FILE).is_file() {
        return Err(format!(
            "Feresa's data is missing from {}, so the update was stopped. Nothing was changed.",
            data_dir.display()
        ));
    }
    let out = Command::new(core_exe)
        .arg("--backup")
        .arg("--data-dir")
        .arg(data_dir)
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|err| {
            format!("Feresa's data could not be backed up ({err}), so the update was stopped. Nothing was changed.")
        })?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr).trim().to_owned();
    let why = if said.is_empty() {
        format!(
            "the core exited with code {}",
            out.status
                .code()
                .map_or("unknown".into(), |code| code.to_string())
        )
    } else {
        said
    };
    Err(format!(
        "Feresa's data could not be backed up ({why}), so the update was stopped. Nothing was changed."
    ))
}

pub fn old_name(name: &str) -> String {
    match name.strip_suffix(".exe") {
        Some(stem) => format!("{stem}.old.exe"),
        None => format!("{name}.old"),
    }
}

/// The programs replaced so far, so a failure can put every one back.
#[derive(Debug, Default)]
pub struct Swap {
    replaced: Vec<PathBuf>,
    /// Programs moved in where there was none, which a rollback takes out again.
    added: Vec<PathBuf>,
    pub with_core: bool,
    pub manifest: Option<Manifest>,
}

/// Copies the staged programs beside the installed ones first, since the data folder and the
/// install folder may be on different drives, and checks the copies against the manifest; only
/// then renames, so a failed or torn copy changes nothing.
pub fn swap(update_dir: &Path, install_dir: &Path, ready: &Ready) -> Result<Swap, String> {
    let manifest = &ready.manifest;
    let mut names: Vec<(&str, &Stamp)> = vec![(DESKTOP_EXE, &manifest.desktop)];
    if ready.with_core {
        names.push((CORE_EXE, &manifest.core));
    }
    if let Some(helper) = manifest.helper.as_ref().filter(|_| ready.helper_changed) {
        names.push((HELPER_EXE, helper));
    }
    let incoming = |name: &str| install_dir.join(format!("{name}.new"));
    let discard_incoming = || {
        for (name, _) in &names {
            let _ = fs::remove_file(incoming(name));
        }
    };
    for (name, stamp) in &names {
        if let Err(err) = fs::copy(update_dir.join(name), incoming(name)) {
            discard_incoming();
            return Err(format!(
                "Cannot copy the new {name}: {err}. Nothing was changed."
            ));
        }
        if stamp_of(&incoming(name)).ok().as_ref() != Some(*stamp) {
            discard_incoming();
            return Err(STILL_WRITING.into());
        }
    }
    let mut swap = Swap {
        with_core: ready.with_core,
        manifest: Some(Manifest::clone(manifest)),
        ..Swap::default()
    };
    for (name, _) in &names {
        let target = install_dir.join(name);
        let old = install_dir.join(old_name(name));
        let mut lost = None;
        let step = (|| {
            // The first build with the helper has no helper to set aside.
            if *name == HELPER_EXE && !target.exists() {
                rename_patiently(&incoming(name), &target)?;
                return Ok(false);
            }
            if old.exists() {
                // A leftover still running cannot be deleted, but it can be moved aside.
                rename_patiently(&old, &aside_name(&old))?;
            }
            rename_patiently(&target, &old)?;
            if let Err(err) = rename_patiently(&incoming(name), &target) {
                if let Err(restore) = rename_patiently(&old, &target) {
                    lost = Some(format!(
                        "Putting the old one back failed too ({restore}): {name} is now only there as {}.",
                        old_name(name)
                    ));
                }
                return Err(err);
            }
            Ok::<_, io::Error>(true)
        })();
        match step {
            Ok(true) => swap.replaced.push(target),
            Ok(false) => swap.added.push(target),
            Err(err) => {
                discard_incoming();
                let undone = rollback(swap);
                return Err(match (lost, undone) {
                    (None, Ok(())) => format!("Cannot replace {name}: {err}. Nothing was changed."),
                    (Some(lost), Ok(())) => format!("Cannot replace {name}: {err}. {lost}"),
                    (None, Err(undo)) => format!("Cannot replace {name}: {err}. {undo}"),
                    (Some(lost), Err(undo)) => {
                        format!("Cannot replace {name}: {err}. {lost} {undo}")
                    }
                });
            }
        }
    }
    Ok(swap)
}

/// Puts the replaced programs back, newest first. Each step is a rename, which works on a program
/// that is still running, and a program is never left missing while a copy of it can be put back.
pub fn rollback(swap: Swap) -> Result<(), String> {
    let mut failed = Vec::new();
    for target in swap.added.iter().rev() {
        let name = target.file_name().unwrap_or_default().to_string_lossy();
        if let Err(err) =
            fs::remove_file(target).or_else(|_| rename_patiently(target, &aside_name(target)))
        {
            failed.push(format!(
                "{name}: the new one could not be taken out ({err}), so it stays"
            ));
        }
    }
    for target in swap.replaced.iter().rev() {
        let name = target.file_name().unwrap_or_default().to_string_lossy();
        let old = target.with_file_name(old_name(&name));
        let aside = aside_name(target);
        if let Err(err) = rename_patiently(target, &aside) {
            failed.push(format!(
                "{name}: the new one could not be moved away ({err}), so it stays; the old one is {}",
                old_name(&name)
            ));
            continue;
        }
        match rename_patiently(&old, target) {
            Ok(()) => {
                let _ = fs::remove_file(&aside);
            }
            Err(err) => match rename_patiently(&aside, target) {
                Ok(()) => failed.push(format!(
                    "{name}: the old one could not be put back ({err}), so the new one stays; the old one is {}",
                    old_name(&name)
                )),
                Err(again) => failed.push(format!(
                    "{name}: neither the old one ({err}) nor the new one ({again}) could be put back; they are {} and {}",
                    old_name(&name),
                    aside.file_name().unwrap_or_default().to_string_lossy()
                )),
            },
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "Putting the old programs back failed: {}.",
            failed.join("; ")
        ))
    }
}

/// Puts the core an update replaced, `feresa-core.old.exe`, back in place of the new one.
pub fn put_back_core(install_dir: &Path) -> Result<(), String> {
    rollback(Swap {
        replaced: vec![install_dir.join(CORE_EXE)],
        ..Swap::default()
    })
}

/// Puts back the window an update replaced, and leaves the core, whose data may have moved on.
pub fn put_back_desktop(install_dir: &Path) -> Result<(), String> {
    rollback(Swap {
        replaced: vec![install_dir.join(DESKTOP_EXE)],
        ..Swap::default()
    })
}

/// Whether the core an update replaced can take over again: it is still beside the new one, it
/// speaks `protocol` (this window's), and it knows every database step on disk, or enough of them
/// for the database to say that the others only added to it.
pub fn old_core_fits(install_dir: &Path, data_dir: &Path, protocol: u32) -> bool {
    let old = install_dir.join(old_name(CORE_EXE));
    if !old.is_file() {
        return false;
    }
    let Some(on_disk) = schema_on_disk(data_dir) else {
        return false;
    };
    let fits =
        |schema: u32| on_disk.steps <= schema || (1..=schema).contains(&on_disk.only_added_since);
    core_version(&old)
        .is_some_and(|version| version.protocol == protocol && version.schema.is_some_and(fits))
}

#[derive(Debug, PartialEq)]
pub struct Schema {
    pub steps: u32,
    /// The steps after this many only add; 0 when nothing says so.
    pub only_added_since: u32,
}

/// The database's step count, its `user_version` (bytes 60 to 63 of the header, big-endian), and
/// its `application_id` (bytes 68 to 71).
/// `None` when it cannot be told: no database, or a write-ahead log holding frames, which may
/// carry a step the header does not show yet.
pub fn schema_on_disk(data_dir: &Path) -> Option<Schema> {
    const LOG_HEADER: u64 = 32;
    match fs::metadata(data_dir.join(format!("{DB_FILE}-wal"))) {
        Ok(log) if log.len() > LOG_HEADER => return None,
        Err(err) if err.kind() != io::ErrorKind::NotFound => return None,
        _ => {}
    }
    let mut header = [0u8; 72];
    fs::File::open(data_dir.join(DB_FILE))
        .ok()?
        .read_exact(&mut header)
        .ok()?;
    let number = |at: usize| u32::from_be_bytes(std::array::from_fn(|i| header[at + i]));
    header.starts_with(b"SQLite format 3\0").then(|| Schema {
        steps: number(60),
        only_added_since: number(68),
    })
}

/// A name no other file has, beside `path`, for a file that must move out of the way. The helper
/// may run on under it, so `is_program` must know its form.
fn aside_name(path: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    path.with_file_name(format!("{name}.{}-{n}.failed", std::process::id()))
}

const ERROR_ACCESS_DENIED: i32 = 5;
const ERROR_SHARING_VIOLATION: i32 = 32;

/// Runs `action` again for up to 3 s while it fails with one of `passing`: a virus scanner opens a
/// freshly written or renamed program for a moment, and touching it meanwhile fails with "used by
/// another process".
fn patiently(passing: &[i32], action: impl Fn() -> io::Result<()>) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match action() {
            Err(err)
                if err
                    .raw_os_error()
                    .is_some_and(|code| passing.contains(&code))
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(50));
            }
            other => return other,
        }
    }
}

fn rename_patiently(from: &Path, to: &Path) -> io::Result<()> {
    patiently(&[ERROR_SHARING_VIOLATION, ERROR_ACCESS_DENIED], || {
        fs::rename(from, to)
    })
    .map_err(|err| {
        io::Error::new(
            err.kind(),
            format!(
                "renaming {} to {}: {err}",
                from.file_name().unwrap_or_default().to_string_lossy(),
                to.file_name().unwrap_or_default().to_string_lossy()
            ),
        )
    })
}

/// Deletes what an update left behind, once the new build has shown it works. A leftover is
/// deleted only while its program is in place, so the last working copy is never the one to go;
/// one still running stays until the next time.
/// Whether all of them are gone.
pub fn remove_leftovers(install_dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(install_dir) else {
        return false;
    };
    let mut all_gone = true;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let program = [DESKTOP_EXE, CORE_EXE, HELPER_EXE]
            .into_iter()
            .find(|exe| !name.eq_ignore_ascii_case(exe) && is_program(&name, exe));
        if let Some(program) = program
            && install_dir.join(program).is_file()
        {
            // Deleting a running program fails with access denied, which no short wait changes.
            all_gone &=
                patiently(&[ERROR_SHARING_VIOLATION], || fs::remove_file(entry.path())).is_ok();
        }
    }
    all_gone
}

/// Records which build is now installed, so an older one is never offered later.
pub fn record_installed(install_dir: &Path, manifest: &Manifest) {
    if let Ok(text) = serde_json::to_vec_pretty(manifest) {
        let _ = fs::write(install_dir.join(INSTALLED), text);
    }
}

/// Removes the staged build once it is in. One staged meanwhile stays, also while its programs are
/// still being copied, which is before its manifest is there. Returns whether nothing is left.
pub fn clear(update_dir: &Path, went_in: u64) -> bool {
    let staged = fs::read(manifest_path(update_dir))
        .ok()
        .and_then(|text| parse_manifest(&text).ok());
    if staged.is_none_or(|staged| staged.built_ms != went_in) {
        return !update_dir.exists();
    }
    let _ = fs::remove_dir_all(update_dir);
    true
}

/// The flag a relaunched window gets, with the pid of the window it replaces.
pub const AFTER_UPDATE: &str = "--after-update";

/// Starts the new window outside this one's job, so it outlives this window's exit.
pub fn relaunch(install_dir: &Path, pid: u32) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    let mut command = Command::new(install_dir.join(DESKTOP_EXE));
    command.arg(AFTER_UPDATE).arg(pid.to_string());
    match command.creation_flags(CREATE_BREAKAWAY_FROM_JOB).spawn() {
        Err(err) if err.raw_os_error() == Some(ERROR_ACCESS_DENIED) => {
            command.creation_flags(0).spawn().map(drop)
        }
        other => other.map(drop),
    }
}

/// The pid after `--after-update`, if this window replaces another.
pub fn replaces(args: impl IntoIterator<Item = String>) -> Option<u32> {
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == AFTER_UPDATE {
            return args.next()?.parse().ok();
        }
    }
    None
}

/// Waits for the window being replaced to exit, so this one does not hand itself over to it as a
/// second launch would. False when it was still running at the end.
pub fn wait_for_exit(pid: u32, at_most: Duration) -> bool {
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::System::Threading::WaitForSingleObject;

    running(pid).is_none_or(|process| {
        // SAFETY: the handle stays open for the call.
        let ended =
            unsafe { WaitForSingleObject(process.as_raw_handle(), at_most.as_millis() as u32) };
        ended == WAIT_OBJECT_0
    })
}

/// To wait for the program with this pid; `None` when there is none any more.
pub fn running(pid: u32) -> Option<OwnedHandle> {
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};

    // SAFETY: a null handle is checked, and the fresh one is owned here.
    unsafe {
        let raw = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        (!raw.is_null()).then(|| OwnedHandle::from_raw_handle(raw))
    }
}

/// Waits for a stopping core to remove its `core.json`, so the new window starts a new core
/// rather than finding the old one on its way out. `next`: the core that takes over from it, which
/// puts its own there.
pub fn wait_for_core_to_stop(data_dir: &Path, next: Option<&mut NextCore>, at_most: Duration) {
    #[derive(serde::Deserialize)]
    struct Named {
        pid: u32,
    }
    let deadline = Instant::now() + at_most;
    let mut next = next;
    while let Ok(text) = fs::read(data_dir.join("core.json"))
        && Instant::now() < deadline
    {
        if let Some(next) = &mut next
            && (next.has_ended()
                || serde_json::from_slice::<Named>(&text).is_ok_and(|it| it.pid == next.pid()))
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp(text: &str) -> Stamp {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("f"), text).unwrap();
        stamp_of(&dir.path().join("f")).unwrap()
    }

    fn manifest_for(desktop: &str, core: &str, protocol: u32, built_ms: u64) -> Manifest {
        Manifest {
            app_version: "0.2.0".into(),
            protocol_version: protocol,
            schema_version: Some(9),
            built_ms,
            desktop: stamp(desktop),
            core: stamp(core),
            helper: None,
            helper_protocol: None,
            window: None,
            leaves_pages: None,
            sent_from: None,
        }
    }

    fn installed(protocol: u32) -> Installed {
        Installed {
            running_protocol: Some(protocol),
            running_core_helper: false,
            running_core_gives_turns: false,
            running_helper_protocol: None,
            protocol: Some(protocol),
            schema: Some(9),
            window_program: None,
            window: None,
            built_ms: Some(1_000),
        }
    }

    /// A core that hands over, its children in a helper speaking protocol 1.
    fn helper_installed() -> Installed {
        Installed {
            running_core_helper: true,
            running_helper_protocol: Some([1, 1]),
            ..installed(4)
        }
    }

    fn helper_build(core: &str, helper_protocol: [u32; 2]) -> Manifest {
        Manifest {
            helper_protocol: Some(helper_protocol),
            ..manifest_for("w", core, 4, 2_000)
        }
    }

    fn ready(verdict: Verdict) -> Ready {
        match verdict {
            Verdict::Ready(ready) => ready,
            other => panic!("expected an update, got {other:?}"),
        }
    }

    fn write(dir: &Path, name: &str, text: &str) {
        fs::write(dir.join(name), text).unwrap();
    }

    fn read(dir: &Path, name: &str) -> String {
        fs::read_to_string(dir.join(name)).unwrap()
    }

    fn stage(update: &Path, desktop: &str, core: &str, protocol: u32) -> Manifest {
        let manifest = manifest_for(desktop, core, protocol, 2_000);
        write(update, DESKTOP_EXE, desktop);
        write(update, CORE_EXE, core);
        let mut text = b"\xEF\xBB\xBF".to_vec();
        text.extend(serde_json::to_vec(&manifest).unwrap());
        fs::write(update.join(MANIFEST), text).unwrap();
        manifest
    }

    /// Stages a build with a helper program, its protocol written as `update.ps1` does.
    fn stage_with_helper(update: &Path, desktop: &str, core: &str, helper: &str) -> Manifest {
        let mut manifest = manifest_for(desktop, core, 2, 2_000);
        manifest.helper = Some(stamp(helper));
        manifest.helper_protocol = Some([1, 1]);
        write(update, DESKTOP_EXE, desktop);
        write(update, CORE_EXE, core);
        write(update, HELPER_EXE, helper);
        fs::write(
            update.join(MANIFEST),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        manifest
    }

    fn ready_of(update: &Path, install: &Path) -> Ready {
        ready(check(update, install, &installed(2)).unwrap())
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn the_manifest_parses_with_or_without_a_byte_order_mark() {
        let manifest = manifest_for("w", "c", 2, 5);
        let text = serde_json::to_vec(&manifest).unwrap();
        assert_eq!(parse_manifest(&text).unwrap(), manifest);
        let mut marked = b"\xEF\xBB\xBF".to_vec();
        marked.extend_from_slice(&text);
        assert_eq!(parse_manifest(&marked).unwrap(), manifest);
        assert!(parse_manifest(b"{\"app_version\":\"0.2.0\"}").is_err());
    }

    #[test]
    fn a_manifest_without_helper_fields_still_parses() {
        let old = br#"{"app_version":"0.1.0","protocol_version":2,"schema_version":5,"built_ms":7,
            "desktop":{"size":1,"sha256":"aa"},"core":{"size":2,"sha256":"bb"}}"#;
        let manifest = parse_manifest(old).unwrap();
        assert_eq!((&manifest.helper, manifest.helper_protocol), (&None, None));
        let written = serde_json::to_value(&manifest).unwrap();
        assert!(written.get("helper").is_none(), "{written}");
        assert!(written.get("helper_protocol").is_none(), "{written}");

        let new = br#"{"app_version":"0.1.0","protocol_version":4,"schema_version":8,"built_ms":7,
            "desktop":{"size":1,"sha256":"aa"},"core":{"size":2,"sha256":"bb"},
            "helper":{"size":3,"sha256":"cc"},"helper_protocol":[1,2]}"#;
        let manifest = parse_manifest(new).unwrap();
        assert_eq!(
            manifest.helper,
            Some(Stamp {
                size: 3,
                sha256: "cc".into()
            })
        );
        assert_eq!(manifest.helper_protocol, Some([1, 2]));
    }

    #[test]
    fn the_version_line_gives_the_helper_range() {
        assert_eq!(
            parse_version_line("feresa-core 0.1.0 (protocol 5, schema 8, helper-protocol 1-2)"),
            Some(VersionLine {
                protocol: 5,
                schema: Some(8),
                helper: Some([1, 2])
            })
        );
        assert_eq!(
            parse_version_line("feresa-core 0.1.0 (protocol 2, schema 9)"),
            Some(VersionLine {
                protocol: 2,
                schema: Some(9),
                helper: None
            })
        );
        assert_eq!(
            parse_version_line("feresa-core 0.1.0 (protocol 2)"),
            Some(VersionLine {
                protocol: 2,
                schema: None,
                helper: None
            })
        );
        assert_eq!(
            parse_version_line("feresa-core 0.1.0 (protocol 5, schema 8, helper-protocol 1)")
                .map(|line| line.helper),
            Some(None)
        );
        assert_eq!(parse_version_line("something else"), None);
    }

    #[test]
    fn a_core_that_restarts_is_not_the_handover_the_page_offered() {
        let staged = helper_build("c", [1, 2]);
        let hands_over = ready(compare(&staged, &helper_installed(), false, true, false));
        assert!(hands_over.fits_offer(true, true, false));
        assert!(!hands_over.fits_offer(false, false, false));
        assert!(!hands_over.fits_offer(true, true, true));
        let no_helper = Installed {
            running_helper_protocol: None,
            ..helper_installed()
        };
        let restarts = ready(compare(&staged, &no_helper, false, true, false));
        assert!(restarts.fits_offer(true, false, false) && !restarts.fits_offer(true, true, false));
    }

    #[test]
    fn a_core_that_can_hand_over_goes_in_where_a_restart_was_agreed_to() {
        let staged = helper_build("c", [1, 2]);
        let hands_over = ready(compare(&staged, &helper_installed(), false, true, false));
        assert!(hands_over.seamless && hands_over.fits_offer(true, false, false));
    }

    #[test]
    fn only_a_window_with_the_same_program_stays() {
        let data = tempfile::tempdir().unwrap();
        let (update, install) = (data.path().join("update"), data.path().join("install"));
        for folder in [&update, &install] {
            fs::create_dir_all(folder).unwrap();
        }
        let mut manifest = stage(&update, "window 2", "core", 2);
        manifest.window = Some("w2".into());
        fs::write(
            update.join(MANIFEST),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        write(&install, CORE_EXE, "core");
        let window = window_files::folder(data.path(), "w2");
        fs::create_dir_all(&window).unwrap();
        write(&window, DESKTOP_EXE, "");
        let stays = |staged: &str, runs: Option<&str>| {
            write(&window, "whole", staged);
            let installed = Installed {
                window_program: runs.map(str::to_owned),
                ..installed(2)
            };
            ready(check(&update, &install, &installed).unwrap()).in_place
        };
        assert!(stays("same", Some("same")));
        assert!(!stays("other", Some("same")));
        assert!(!stays("", None) && !stays("same", None) && !stays("", Some("same")));
    }

    #[test]
    fn a_changed_core_is_seamless_only_with_a_helper_of_a_spoken_protocol() {
        let staged = helper_build("c", [1, 2]);
        let core = ready(compare(&staged, &helper_installed(), false, true, false));
        assert!(core.with_core && core.seamless && !core.helper_changed);
        let all = ready(compare(&staged, &helper_installed(), true, true, true));
        assert!(all.with_core && all.seamless && all.helper_changed);
        let newer_helper = Installed {
            running_helper_protocol: Some([2, 2]),
            ..helper_installed()
        };
        assert!(ready(compare(&staged, &newer_helper, false, true, false)).seamless);

        // A window-only update has nothing to hand over.
        let window = ready(compare(&staged, &helper_installed(), true, false, false));
        assert!(!window.with_core && !window.seamless);

        // No helper known to run from the install folder, or a staged core that names no range.
        let no_helper = Installed {
            running_helper_protocol: None,
            ..helper_installed()
        };
        assert!(!ready(compare(&staged, &no_helper, false, true, false)).seamless);
        let unnamed = Manifest {
            helper_protocol: None,
            ..staged.clone()
        };
        assert!(!ready(compare(&unnamed, &helper_installed(), false, true, false)).seamless);

        let page = serde_json::to_value(&core).unwrap();
        assert_eq!(page["with_core"], true);
        assert_eq!(page["seamless"], true);
        assert_eq!(page["helper_changed"], false);
        assert!(page.get("manifest").is_none());
    }

    #[test]
    fn a_running_core_without_handover_needs_a_restart() {
        let staged = helper_build("c", [1, 1]);
        for running_protocol in [None, Some(3)] {
            let installed = Installed {
                running_protocol,
                ..helper_installed()
            };
            let update = ready(compare(&staged, &installed, false, true, false));
            assert!(update.with_core && !update.seamless, "{installed:?}");
        }
    }

    #[test]
    fn the_pages_stay_only_for_a_build_that_knows_the_very_flag_it_would_get() {
        let knows = |flag: Option<&str>| {
            let staged = Manifest {
                leaves_pages: flag.map(Into::into),
                ..manifest_for("w", "c", 4, 2_000)
            };
            ready(compare(&staged, &installed(4), true, false, false)).leaves_pages
        };
        assert!(knows(Some(LEAVES_PAGES)));
        assert!(!knows(Some("--leaves-pages-0")));
        assert!(!knows(None));
    }

    #[test]
    fn a_gap_is_left_out_only_when_the_running_core_hands_over_and_gives_turns() {
        let staged = Manifest {
            window: Some("shown".into()),
            ..helper_build("c", [1, 1])
        };
        let gives_turns = Installed {
            running_core_gives_turns: true,
            window: Some("shown".into()),
            ..helper_installed()
        };
        let update = ready(compare(&staged, &gives_turns, false, true, false));
        assert!(update.no_gap && update.same_window);

        let other_window = Installed {
            window: Some("another".into()),
            ..gives_turns.clone()
        };
        let update = ready(compare(&staged, &other_window, false, true, false));
        assert!(update.no_gap && !update.same_window);

        let runs_children = Installed {
            running_core_helper: false,
            ..gives_turns.clone()
        };
        let speaks_another = Installed {
            running_protocol: staged.protocol_version.checked_sub(1),
            ..gives_turns
        };
        assert!(!ready(compare(&staged, &speaks_another, false, true, false)).no_gap);
        assert!(!ready(compare(&staged, &runs_children, false, true, false)).no_gap);
        assert!(!ready(compare(&staged, &helper_installed(), false, true, false)).no_gap);
    }

    #[test]
    fn a_core_running_children_itself_needs_a_restart() {
        let installed = Installed {
            running_core_helper: false,
            ..helper_installed()
        };
        let update = ready(compare(
            &helper_build("c", [1, 1]),
            &installed,
            false,
            true,
            false,
        ));
        assert!(update.with_core && !update.seamless);
    }

    #[test]
    fn a_helper_protocol_the_staged_core_cannot_speak_needs_a_restart() {
        for range in [[2, 3], [99, 99]] {
            let update = ready(compare(
                &helper_build("c", range),
                &helper_installed(),
                false,
                true,
                true,
            ));
            assert!(update.with_core && !update.seamless, "{range:?}");
            assert!(update.helper_changed);
        }
    }

    #[test]
    fn a_build_another_device_sent_says_so_to_the_page() {
        let here = manifest_for("w", "c", 2, 2_000);
        let sent = Manifest {
            sent_from: Some("Desk PC".into()),
            ..here.clone()
        };
        let told = |staged: &Manifest| {
            let text = serde_json::to_vec(staged).unwrap();
            let staged = parse_manifest(&text).unwrap();
            let update = ready(compare(&staged, &installed(2), false, true, false));
            serde_json::to_value(update).unwrap()["sent_from"].clone()
        };
        assert_eq!(told(&sent), "Desk PC");
        assert!(told(&here).is_null());
    }

    #[test]
    fn a_changed_helper_alone_is_swapped_with_the_window() {
        let staged = helper_build("c", [1, 1]);
        let update = ready(compare(&staged, &helper_installed(), false, false, true));
        assert!(!update.with_core && !update.seamless && update.helper_changed);
        assert_eq!(
            compare(&staged, &helper_installed(), false, false, false),
            Verdict::Nothing
        );
    }

    #[test]
    fn only_a_new_core_or_protocol_restarts_the_core() {
        let staged = manifest_for("w", "c", 2, 2_000);
        assert_eq!(
            compare(&staged, &installed(2), false, false, false),
            Verdict::Nothing
        );
        assert!(!ready(compare(&staged, &installed(2), true, false, false)).with_core);
        assert!(ready(compare(&staged, &installed(2), false, true, false)).with_core);
        let newer = manifest_for("w", "c", 3, 2_000);
        assert!(ready(compare(&newer, &installed(2), true, false, false)).with_core);
        let no_core = Installed {
            running_protocol: None,
            ..installed(2)
        };
        assert!(ready(compare(&staged, &no_core, true, false, false)).with_core);
    }

    #[test]
    fn only_the_same_core_speaking_the_same_protocol_and_schema_is_window_only() {
        let staged = manifest_for("w", "c", 2, 2_000);
        assert!(window_only(&staged, &installed(2), false));
        assert!(!window_only(&staged, &installed(2), true));

        let unknown = [
            Installed {
                running_protocol: None,
                ..installed(2)
            },
            Installed {
                protocol: None,
                ..installed(2)
            },
            Installed {
                schema: None,
                ..installed(2)
            },
            Installed {
                running_protocol: Some(1),
                ..installed(2)
            },
            Installed {
                schema: Some(8),
                ..installed(2)
            },
        ];
        for installed in unknown {
            assert!(!window_only(&staged, &installed, false), "{installed:?}");
        }
        let mut newer_schema = staged.clone();
        newer_schema.schema_version = Some(10);
        assert!(!window_only(&newer_schema, &installed(2), false));
    }

    #[test]
    fn an_older_or_the_same_build_is_never_offered() {
        let same = manifest_for("w", "c", 2, 1_000);
        assert_eq!(
            compare(&same, &installed(2), true, true, false),
            Verdict::Nothing
        );
        let older = manifest_for("w", "c", 2, 500);
        assert!(matches!(
            compare(&older, &installed(2), true, true, false),
            Verdict::Refused(_)
        ));
        let older_protocol = manifest_for("w", "c", 1, 2_000);
        assert!(matches!(
            compare(&older_protocol, &installed(2), true, true, false),
            Verdict::Refused(_)
        ));
        let mut fewer_migrations = manifest_for("w", "c", 2, 2_000);
        fewer_migrations.schema_version = Some(8);
        assert!(matches!(
            compare(&fewer_migrations, &installed(2), true, true, false),
            Verdict::Refused(_)
        ));
        // A first install by hand has no record of its build: the protocol still guards it.
        let unrecorded = Installed {
            built_ms: None,
            ..installed(2)
        };
        assert!(matches!(
            compare(&older, &unrecorded, true, false, false),
            Verdict::Ready(_)
        ));
    }

    #[test]
    fn check_compares_the_staged_programs_with_the_installed_ones() {
        let update = tempfile::tempdir().unwrap();
        let install = tempfile::tempdir().unwrap();
        assert_eq!(
            check(update.path(), install.path(), &installed(2)).unwrap(),
            Verdict::Nothing
        );

        write(install.path(), DESKTOP_EXE, "window 1");
        write(install.path(), CORE_EXE, "core 1");
        stage(update.path(), "window 1", "core 1", 2);
        assert_eq!(
            check(update.path(), install.path(), &installed(2)).unwrap(),
            Verdict::Nothing
        );

        stage(update.path(), "window 2", "core 1", 2);
        assert!(!ready_of(update.path(), install.path()).with_core);

        stage(update.path(), "window 2", "core 2", 2);
        assert!(ready_of(update.path(), install.path()).with_core);
    }

    #[test]
    fn a_build_still_being_written_is_not_offered_or_swapped() {
        let update = tempfile::tempdir().unwrap();
        let install = tempfile::tempdir().unwrap();
        write(install.path(), DESKTOP_EXE, "window 1");
        write(install.path(), CORE_EXE, "core 1");
        stage(update.path(), "window 2", "core 2", 2);
        let ready = ready_of(update.path(), install.path());

        write(update.path(), CORE_EXE, "core 2 half");
        assert_eq!(
            check(update.path(), install.path(), &installed(2)).unwrap_err(),
            STILL_WRITING
        );
        fs::remove_file(update.path().join(DESKTOP_EXE)).unwrap();
        assert!(check(update.path(), install.path(), &installed(2)).is_err());

        // A swap from a check made before the copy began checks the copies itself.
        write(update.path(), DESKTOP_EXE, "window 2 half");
        assert_eq!(
            swap(update.path(), install.path(), &ready).unwrap_err(),
            STILL_WRITING
        );
        assert_eq!(files(install.path()), [CORE_EXE, DESKTOP_EXE]);
        assert_eq!(read(install.path(), DESKTOP_EXE), "window 1");
    }

    #[test]
    fn a_swap_renames_the_old_programs_and_a_rollback_puts_them_back() {
        let update = tempfile::tempdir().unwrap();
        let install = tempfile::tempdir().unwrap();
        write(install.path(), DESKTOP_EXE, "window 1");
        write(install.path(), CORE_EXE, "core 1");
        stage(update.path(), "window 2", "core 2", 2);

        let swapped = swap(
            update.path(),
            install.path(),
            &ready_of(update.path(), install.path()),
        )
        .unwrap();
        assert_eq!(read(install.path(), DESKTOP_EXE), "window 2");
        assert_eq!(read(install.path(), CORE_EXE), "core 2");
        assert_eq!(read(install.path(), "feresa.old.exe"), "window 1");
        assert_eq!(read(install.path(), "feresa-core.old.exe"), "core 1");

        rollback(swapped).unwrap();
        assert_eq!(files(install.path()), [CORE_EXE, DESKTOP_EXE]);
        assert_eq!(read(install.path(), DESKTOP_EXE), "window 1");
        assert_eq!(read(install.path(), CORE_EXE), "core 1");
    }

    #[test]
    fn a_window_only_swap_leaves_the_core_alone() {
        let update = tempfile::tempdir().unwrap();
        let install = tempfile::tempdir().unwrap();
        write(install.path(), DESKTOP_EXE, "window 1");
        write(install.path(), CORE_EXE, "core 1");
        stage(update.path(), "window 2", "core 1", 2);

        let ready = ready_of(update.path(), install.path());
        swap(update.path(), install.path(), &ready).unwrap();
        assert_eq!(read(install.path(), DESKTOP_EXE), "window 2");
        assert_eq!(read(install.path(), CORE_EXE), "core 1");
        assert!(!install.path().join("feresa-core.old.exe").exists());

        record_installed(install.path(), &ready.manifest);
        assert_eq!(installed_built_ms(install.path()), Some(2_000));
        clear(update.path(), 2_000);
        assert!(!update.path().exists());
    }

    #[test]
    fn the_helper_file_is_swapped_and_rolled_back() {
        let update = tempfile::tempdir().unwrap();
        let install = tempfile::tempdir().unwrap();
        write(install.path(), DESKTOP_EXE, "window 1");
        write(install.path(), CORE_EXE, "core 1");
        write(install.path(), HELPER_EXE, "helper 1");
        stage_with_helper(update.path(), "window 1", "core 2", "helper 2");

        let ready = ready_of(update.path(), install.path());
        assert!(ready.with_core && ready.helper_changed);
        let swapped = swap(update.path(), install.path(), &ready).unwrap();
        assert_eq!(read(install.path(), CORE_EXE), "core 2");
        assert_eq!(read(install.path(), HELPER_EXE), "helper 2");
        assert_eq!(read(install.path(), "feresa-helper.old.exe"), "helper 1");

        rollback(swapped).unwrap();
        assert_eq!(files(install.path()), [CORE_EXE, HELPER_EXE, DESKTOP_EXE]);
        assert_eq!(read(install.path(), CORE_EXE), "core 1");
        assert_eq!(read(install.path(), HELPER_EXE), "helper 1");

        // The same helper staged again is left as it is.
        stage_with_helper(update.path(), "window 2", "core 1", "helper 1");
        let ready = ready_of(update.path(), install.path());
        assert!(!ready.with_core && !ready.helper_changed);
        swap(update.path(), install.path(), &ready).unwrap();
        assert!(!install.path().join("feresa-helper.old.exe").exists());
    }

    #[test]
    fn the_first_helper_is_moved_in_and_a_rollback_takes_it_out() {
        let update = tempfile::tempdir().unwrap();
        let install = tempfile::tempdir().unwrap();
        write(install.path(), DESKTOP_EXE, "window 1");
        write(install.path(), CORE_EXE, "core 1");
        stage_with_helper(update.path(), "window 1", "core 1", "helper 1");

        let ready = ready_of(update.path(), install.path());
        assert!(!ready.with_core && ready.helper_changed);
        let swapped = swap(update.path(), install.path(), &ready).unwrap();
        assert_eq!(read(install.path(), HELPER_EXE), "helper 1");
        assert!(!install.path().join("feresa-helper.old.exe").exists());

        rollback(swapped).unwrap();
        assert_eq!(files(install.path()), [CORE_EXE, DESKTOP_EXE]);
        assert_eq!(read(install.path(), DESKTOP_EXE), "window 1");
    }

    #[test]
    fn a_build_without_the_helper_leaves_the_installed_one_alone() {
        let update = tempfile::tempdir().unwrap();
        let install = tempfile::tempdir().unwrap();
        write(install.path(), DESKTOP_EXE, "window 1");
        write(install.path(), CORE_EXE, "core 1");
        write(install.path(), HELPER_EXE, "helper 1");
        stage(update.path(), "window 2", "core 2", 2);

        let ready = ready_of(update.path(), install.path());
        assert!(!ready.helper_changed);
        swap(update.path(), install.path(), &ready).unwrap();
        assert_eq!(read(install.path(), HELPER_EXE), "helper 1");
        assert!(!install.path().join("feresa-helper.old.exe").exists());
    }

    #[test]
    fn a_staged_helper_still_being_written_is_not_offered() {
        let update = tempfile::tempdir().unwrap();
        let install = tempfile::tempdir().unwrap();
        write(install.path(), DESKTOP_EXE, "window 1");
        write(install.path(), CORE_EXE, "core 1");
        stage_with_helper(update.path(), "window 2", "core 1", "helper 1");
        write(update.path(), HELPER_EXE, "helper 1 half");
        assert_eq!(
            check(update.path(), install.path(), &installed(2)).unwrap_err(),
            STILL_WRITING
        );
    }

    #[test]
    fn a_running_helper_leftover_stays_until_it_exits() {
        let install = tempfile::tempdir().unwrap();
        write(install.path(), DESKTOP_EXE, "window 2");
        write(install.path(), CORE_EXE, "core 2");
        write(install.path(), HELPER_EXE, "helper 2");
        fs::copy(stand_in(), install.path().join("feresa-helper.old.exe")).unwrap();
        let data = tempfile::tempdir().unwrap();
        let mut leftover =
            Running::start(&install.path().join("feresa-helper.old.exe"), data.path());

        let started = Instant::now();
        remove_leftovers(install.path());
        assert!(started.elapsed() < Duration::from_secs(2), "cleanup waited");
        assert!(leftover.alive());
        assert!(install.path().join("feresa-helper.old.exe").is_file());

        drop(leftover);
        // Windows lets go of a program's file a moment after its process has gone.
        let deadline = Instant::now() + Duration::from_secs(5);
        while install.path().join("feresa-helper.old.exe").exists() && Instant::now() < deadline {
            remove_leftovers(install.path());
            feresa_testing::look_again_blocking();
        }
        assert_eq!(files(install.path()), [CORE_EXE, HELPER_EXE, DESKTOP_EXE]);
    }

    #[test]
    fn a_helper_that_ran_through_two_updates_still_counts_as_running() {
        let install = tempfile::tempdir().unwrap();
        let update = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        write(install.path(), DESKTOP_EXE, "window 0");
        fs::copy(stand_in(), install.path().join(HELPER_EXE)).unwrap();
        let mut helper = Running::start(&install.path().join(HELPER_EXE), data.path());
        HelperFile {
            pid: helper.0.id(),
            pipe: r"\\.\pipe\feresa-helper-test".into(),
            token: "t".into(),
            build: "b".into(),
            protocol: [1, 2],
        }
        .write(data.path())
        .unwrap();

        for n in 1..=3 {
            let (window, program) = (format!("window {n}"), format!("helper {n}"));
            write(update.path(), DESKTOP_EXE, &window);
            write(update.path(), HELPER_EXE, &program);
            let mut manifest = manifest_for(&window, "core", 4, n);
            manifest.helper = Some(stamp(&program));
            let ready = Ready {
                app_version: manifest.app_version.clone(),
                built_ms: n,
                with_core: false,
                seamless: false,
                helper_changed: true,
                in_place: false,
                no_gap: false,
                same_window: false,
                leaves_pages: false,
                sent_from: None,
                manifest: Box::new(manifest),
            };
            swap(update.path(), install.path(), &ready).unwrap();
            remove_leftovers(install.path());
            assert!(helper.alive());
            assert_eq!(
                running_helper(data.path(), install.path()),
                Some([1, 2]),
                "after update {n}: {:?}",
                files(install.path())
            );
        }
    }

    #[test]
    fn a_leftover_held_for_a_moment_goes_in_the_same_cleanup() {
        use std::os::windows::fs::OpenOptionsExt;

        let install = tempfile::tempdir().unwrap();
        write(install.path(), CORE_EXE, "core 2");
        write(install.path(), "feresa-core.old.exe", "core 1");
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(install.path().join("feresa-core.old.exe"))
            .unwrap();
        let holder = std::thread::spawn(move || {
            feresa_testing::pause_blocking(
                Duration::from_millis(150),
                "the file is let go while it is waited for",
            );
            drop(held);
        });

        remove_leftovers(install.path());
        holder.join().unwrap();
        assert_eq!(files(install.path()), [CORE_EXE]);
    }

    #[test]
    fn only_a_helper_from_the_install_folder_counts_as_running() {
        use feresa_helper_protocol::HelperFile;

        let install = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let helper_file = |pid: u32| {
            HelperFile {
                pid,
                pipe: r"\\.\pipe\feresa-helper-test".into(),
                token: "t".into(),
                build: "b".into(),
                protocol: [1, 2],
            }
            .write(data.path())
            .unwrap()
        };
        assert_eq!(running_helper(data.path(), install.path()), None);

        for name in [HELPER_EXE, "feresa-helper.old.exe"] {
            fs::copy(stand_in(), install.path().join(name)).unwrap();
            let helper = Running::start(&install.path().join(name), data.path());
            helper_file(helper.0.id());
            assert_eq!(
                running_helper(data.path(), install.path()),
                Some([1, 2]),
                "{name}"
            );
        }

        fs::copy(stand_in(), elsewhere.path().join(HELPER_EXE)).unwrap();
        let stranger = Running::start(&elsewhere.path().join(HELPER_EXE), data.path());
        helper_file(stranger.0.id());
        assert_eq!(running_helper(data.path(), install.path()), None);
        helper_file(std::process::id());
        assert_eq!(running_helper(data.path(), install.path()), None);
    }

    fn database(dir: &Path, schema: u32) {
        let mut header = vec![0u8; 100];
        header[..16].copy_from_slice(b"SQLite format 3\0");
        header[60..64].copy_from_slice(&schema.to_be_bytes());
        header[68..72].copy_from_slice(&3u32.to_be_bytes());
        fs::write(dir.join(DB_FILE), header).unwrap();
    }

    fn schema(steps: u32) -> Option<Schema> {
        Some(Schema {
            steps,
            only_added_since: 3,
        })
    }

    #[test]
    fn a_build_staged_meanwhile_is_left_there() {
        let staged = tempfile::tempdir().unwrap();
        let update = staged.path().join("update");
        fs::create_dir(&update).unwrap();
        let manifest = stage(&update, "window", "core", 2);
        assert!(!clear(&update, manifest.built_ms - 1));
        assert!(update.join(CORE_EXE).is_file());
        // Its programs are copied before its manifest is there.
        fs::rename(manifest_path(&update), staged.path().join("later")).unwrap();
        assert!(!clear(&update, manifest.built_ms));
        assert!(update.join(CORE_EXE).is_file());
        fs::rename(staged.path().join("later"), manifest_path(&update)).unwrap();
        assert!(clear(&update, manifest.built_ms));
        assert!(!update.exists());
    }

    #[test]
    fn the_schema_on_disk_comes_from_the_header_unless_a_log_holds_more() {
        let data = tempfile::tempdir().unwrap();
        assert_eq!(schema_on_disk(data.path()), None);
        write(data.path(), DB_FILE, "not a database");
        assert_eq!(schema_on_disk(data.path()), None);

        database(data.path(), 5);
        assert_eq!(schema_on_disk(data.path()), schema(5));
        // An empty log, or one with only its header, holds no step.
        write(data.path(), "feresa.db-wal", "");
        assert_eq!(schema_on_disk(data.path()), schema(5));
        fs::write(data.path().join("feresa.db-wal"), [0u8; 32]).unwrap();
        assert_eq!(schema_on_disk(data.path()), schema(5));
        fs::write(data.path().join("feresa.db-wal"), [0u8; 33]).unwrap();
        assert_eq!(schema_on_disk(data.path()), None);
    }

    #[test]
    fn leftovers_go_only_while_their_program_is_in_place() {
        let install = tempfile::tempdir().unwrap();
        write(install.path(), DESKTOP_EXE, "window 2");
        write(install.path(), "feresa.old.exe", "window 1");
        write(install.path(), "feresa.exe.42-0.failed", "window 0");
        // The core program is missing: its old copy is the last one and stays.
        write(install.path(), "feresa-core.old.exe", "core 1");
        write(install.path(), "unrelated.old.exe", "keep");

        remove_leftovers(install.path());
        assert_eq!(
            files(install.path()),
            ["feresa-core.old.exe", DESKTOP_EXE, "unrelated.old.exe"]
        );
    }

    #[test]
    fn a_relaunched_window_knows_which_one_it_replaces() {
        let args = |list: &[&str]| list.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        assert_eq!(
            replaces(args(&["feresa.exe", "--after-update", "4242"])),
            Some(4242)
        );
        assert_eq!(replaces(args(&["feresa.exe"])), None);
        assert_eq!(replaces(args(&["feresa.exe", "--after-update"])), None);
    }

    fn stand_in() -> PathBuf {
        std::env::current_exe()
            .unwrap()
            .ancestors()
            .map(|dir| dir.join("examples").join("stand_in_core.exe"))
            .find(|exe| exe.is_file())
            .expect("cargo test builds examples/stand_in_core.exe")
    }

    /// Runs `exe` until dropped; with no mode file the stand-in only waits.
    struct Running(std::process::Child);

    impl Running {
        fn start(exe: &Path, dir: &Path) -> Running {
            Running(
                std::process::Command::new(exe)
                    .arg("--data-dir")
                    .arg(dir)
                    .spawn()
                    .unwrap(),
            )
        }

        fn alive(&mut self) -> bool {
            self.0.try_wait().unwrap().is_none()
        }
    }

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn a_running_program_is_swapped_and_rolled_back_while_it_runs() {
        let update = tempfile::tempdir().unwrap();
        let install = tempfile::tempdir().unwrap();
        fs::copy(stand_in(), install.path().join(CORE_EXE)).unwrap();
        write(install.path(), DESKTOP_EXE, "window 1");
        stage(update.path(), "window 2", "core 2", 2);
        let mut running = Running::start(&install.path().join(CORE_EXE), install.path());

        let ready = ready_of(update.path(), install.path());
        let swapped = swap(update.path(), install.path(), &ready).unwrap();
        assert_eq!(read(install.path(), CORE_EXE), "core 2");
        assert!(install.path().join("feresa-core.old.exe").is_file());
        assert!(running.alive(), "the old program still runs");

        // The real case: the core is still running from its renamed file when the update fails.
        rollback(swapped).unwrap();
        assert!(running.alive());
        assert_eq!(
            fs::read(install.path().join(CORE_EXE)).unwrap(),
            fs::read(stand_in()).unwrap()
        );
        assert_eq!(read(install.path(), DESKTOP_EXE), "window 1");
        assert_eq!(files(install.path()), [CORE_EXE, DESKTOP_EXE]);
    }

    #[test]
    fn a_core_update_backs_up_the_data_first_or_stops() {
        let data = tempfile::tempdir().unwrap();
        let backed_up = |mode: &str| {
            fs::write(data.path().join("stand-in.mode"), mode).unwrap();
            back_up(&stand_in(), data.path())
        };

        // Without its database the running core may hold the only copy: nothing is run.
        let err = backed_up("serve").unwrap_err();
        assert!(err.contains("missing"), "{err}");
        assert!(err.contains("Nothing was changed"), "{err}");
        assert!(!data.path().join("core.json").exists());

        write(data.path(), DB_FILE, "a database");
        backed_up("exit 0").unwrap();
        let err = backed_up("exit 1").unwrap_err();
        assert!(err.contains("could not be backed up"), "{err}");
        assert!(err.contains("Nothing was changed"), "{err}");
    }

    #[test]
    fn a_swap_moves_a_running_leftover_aside_and_cleanup_waits_for_it() {
        let update = tempfile::tempdir().unwrap();
        let install = tempfile::tempdir().unwrap();
        write(install.path(), DESKTOP_EXE, "window 2");
        write(install.path(), CORE_EXE, "core 2");
        // The core of the update before still runs from its .old.exe.
        fs::copy(stand_in(), install.path().join("feresa-core.old.exe")).unwrap();
        let mut leftover =
            Running::start(&install.path().join("feresa-core.old.exe"), install.path());
        stage(update.path(), "window 3", "core 3", 2);

        let ready = ready_of(update.path(), install.path());
        swap(update.path(), install.path(), &ready).unwrap();
        assert_eq!(read(install.path(), CORE_EXE), "core 3");
        assert_eq!(read(install.path(), "feresa-core.old.exe"), "core 2");
        assert!(leftover.alive());

        remove_leftovers(install.path());
        assert!(leftover.alive());
        let left = files(install.path());
        assert!(
            left.iter()
                .any(|f| f.starts_with("feresa-core.") && f.ends_with(".failed")),
            "the running leftover cannot be deleted yet: {left:?}"
        );
        assert!(!left.contains(&"feresa-core.old.exe".to_string()));
    }

    #[test]
    fn a_failed_swap_changes_nothing_and_says_so() {
        let update = tempfile::tempdir().unwrap();
        let install = tempfile::tempdir().unwrap();
        write(install.path(), DESKTOP_EXE, "window 1");
        write(install.path(), CORE_EXE, "core 1");
        stage(update.path(), "window 2", "core 2", 2);
        let ready = ready_of(update.path(), install.path());
        // No installed core to rename: the window, already replaced, goes back.
        fs::remove_file(install.path().join(CORE_EXE)).unwrap();

        let err = swap(update.path(), install.path(), &ready).unwrap_err();
        assert!(err.contains("feresa-core.exe"), "{err}");
        assert!(err.contains("Nothing was changed"), "{err}");
        assert_eq!(files(install.path()), [DESKTOP_EXE]);
        assert_eq!(read(install.path(), DESKTOP_EXE), "window 1");
    }

    #[test]
    fn a_rollback_that_cannot_put_the_old_one_back_keeps_the_new_one_in_place() {
        let install = tempfile::tempdir().unwrap();
        write(install.path(), CORE_EXE, "core 2");
        // The old copy has gone missing, so it cannot be put back.
        let swapped = Swap {
            replaced: vec![install.path().join(CORE_EXE)],
            ..Swap::default()
        };

        let err = rollback(swapped).unwrap_err();
        assert!(err.contains("could not be put back"), "{err}");
        assert!(err.contains("the new one stays"), "{err}");
        assert_eq!(files(install.path()), [CORE_EXE]);
        assert_eq!(read(install.path(), CORE_EXE), "core 2");
    }
}
