//! A build of Feresa on this device's disk: three programs with a manifest, staged in the data
//! folder or installed, and the window's folder beside the data (`crates/shell/src/update.rs`,
//! `crates/shell/src/window_files.rs`).

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::Context;
use serde::Deserialize;
use serde_json::Value;

use super::wire::{Entry, Offer, system};
use crate::moves::wire::hash_of;

const DESKTOP: &str = "feresa.exe";
const CORE: &str = "feresa-core.exe";
const HELPER: &str = "feresa-helper.exe";
/// Beside the installed programs, about them.
const INSTALLED: &str = "feresa-build.json";
pub(super) const MANIFEST: &str = "manifest.json";
/// In the window's folder, and written last.
pub(super) const WHOLE: &str = "whole";
pub(super) const PROGRAMS: &str = "programs/";
pub(super) const WINDOW: &str = "window/";

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(super) struct Stamp {
    pub size: u64,
    pub sha256: String,
}

/// What of a manifest matters here.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(super) struct Manifest {
    pub protocol_version: u32,
    pub schema_version: u32,
    pub built_ms: i64,
    desktop: Stamp,
    core: Stamp,
    helper: Stamp,
    /// The name of the window's folder.
    pub window: String,
}

impl Manifest {
    pub fn programs(&self) -> [(&'static str, &Stamp); 3] {
        [
            (DESKTOP, &self.desktop),
            (CORE, &self.core),
            (HELPER, &self.helper),
        ]
    }
}

pub(super) fn update_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("update")
}

pub(super) fn windows(data_dir: &Path) -> PathBuf {
    data_dir.join("window")
}

/// A build with a manifest that can be read.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Found {
    pub manifest: Manifest,
    raw: Value,
    /// Where its programs are.
    folder: PathBuf,
}

impl Found {
    fn at(folder: PathBuf, manifest: &str) -> Option<Found> {
        let text = fs::read(folder.join(manifest)).ok()?;
        let raw: Value = serde_json::from_slice(&text).ok()?;
        let manifest = Manifest::deserialize(&raw).ok()?;
        Some(Found {
            manifest,
            raw,
            folder,
        })
    }

    pub fn built_ms(&self) -> i64 {
        self.manifest.built_ms
    }
}

pub(super) fn staged(data_dir: &Path) -> Option<Found> {
    Found::at(update_dir(data_dir), MANIFEST)
}

pub(super) fn installed(install_dir: &Path) -> Option<Found> {
    Found::at(install_dir.to_owned(), INSTALLED)
}

/// When the installed build was made. Programs put there by hand come without a manifest, and
/// then their own time stands in for it.
pub(crate) fn installed_ms(install_dir: &Path) -> Option<i64> {
    if let Some(found) = installed(install_dir) {
        return Some(found.built_ms());
    }
    let written = fs::metadata(install_dir.join(CORE)).ok()?.modified().ok()?;
    Some(written.duration_since(UNIX_EPOCH).ok()?.as_millis() as i64)
}

pub(super) fn newest(data_dir: &Path, install_dir: &Path) -> Option<Found> {
    let both = [installed(install_dir), staged(data_dir)];
    both.into_iter().flatten().max_by_key(Found::built_ms)
}

/// A build that is ready to be sent.
pub(super) struct Build {
    pub offer: Offer,
    sources: HashMap<String, PathBuf>,
}

impl Build {
    /// Reads every file, and fails when one is missing or is not what the manifest says.
    pub fn read(found: &Found, data_dir: &Path, dev: bool) -> anyhow::Result<Build> {
        let window = windows(data_dir).join(&found.manifest.window);
        anyhow::ensure!(
            window.join(WHOLE).is_file(),
            "{} is not whole",
            window.display()
        );
        let mut files = Vec::new();
        let mut sources = HashMap::new();
        for (name, stamp) in found.manifest.programs() {
            let source = found.folder.join(name);
            let entry = entry(format!("{PROGRAMS}{name}"), &source)?;
            anyhow::ensure!(
                entry.bytes == stamp.size && entry.sha256 == stamp.sha256,
                "{} is not the one in the manifest",
                source.display()
            );
            sources.insert(entry.path.clone(), source);
            files.push(entry);
        }
        for path in files_in(&window)? {
            if path == WHOLE {
                continue;
            }
            let source = window.join(&path);
            let entry = entry(format!("{WINDOW}{path}"), &source)?;
            sources.insert(entry.path.clone(), source);
            files.push(entry);
        }
        Ok(Build {
            offer: Offer {
                system: system(dev),
                manifest: found.raw.clone(),
                files,
            },
            sources,
        })
    }

    pub fn built_ms(&self) -> i64 {
        self.offer.manifest["built_ms"].as_i64().unwrap_or_default()
    }

    /// `None` for a path that is not of this build.
    pub fn file(&self, path: &str) -> Option<(&Entry, &Path)> {
        let entry = self.offer.files.iter().find(|it| it.path == path)?;
        Some((entry, self.sources.get(path)?))
    }
}

fn entry(path: String, source: &Path) -> anyhow::Result<Entry> {
    let (bytes, sha256) = hash_of(source).with_context(|| source.display().to_string())?;
    Ok(Entry {
        path,
        bytes,
        sha256,
    })
}

/// Every file under the folder, with `/`.
fn files_in(folder: &Path) -> io::Result<Vec<String>> {
    let mut files = Vec::new();
    let mut folders = vec![String::new()];
    while let Some(inside) = folders.pop() {
        for entry in fs::read_dir(folder.join(&inside))? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = format!("{inside}{name}");
            if entry.file_type()?.is_dir() {
                folders.push(format!("{path}/"));
            } else {
                files.push(path);
            }
        }
    }
    files.sort();
    Ok(files)
}
