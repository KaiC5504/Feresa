//! Tells old copies in one of Cargo's profile folders from the ones the next build uses.
//!
//! Cargo keeps each thing it builds in `build\<package>\<hash>`, and a changed dependency, version
//! or set of features gives a new hash while the folder of the old one stays. This layout is
//! Cargo's own business and can change: whatever does not read as expected is not called old, and
//! then only clearing the whole folder makes room.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::Deserialize;

use super::folders;

/// What Cargo writes down about a build to tell whether it is still good.
#[derive(Deserialize)]
struct Record {
    target: u64,
    profile: u64,
    path: u64,
    features: String,
    compile_kind: u64,
    /// The last part is the fingerprint the dependency had.
    deps: Vec<(u64, String, bool, u64)>,
}

struct Copy {
    folder: PathBuf,
    record: Record,
    /// The same for all copies of one output.
    output: (String, String),
    crate_name: Option<String>,
    fingerprint: u64,
    built: SystemTime,
}

/// The newest copy of every output stays, with all it was built from.
pub fn copies(profile: &Path) -> Vec<PathBuf> {
    let copies: Vec<Copy> = folders(&profile.join("build"))
        .iter()
        .flat_map(|package| folders(package))
        .filter_map(read)
        .collect();

    let mut newest: HashMap<_, usize> = HashMap::new();
    for (at, copy) in copies.iter().enumerate() {
        let record = &copy.record;
        let output = (
            &copy.output,
            (record.target, record.path),
            (record.profile, record.compile_kind, &record.features),
        );
        let best = newest.entry(output).or_insert(at);
        if copies[*best].built < copy.built {
            *best = at;
        }
    }

    let mut old = old_incremental(profile, newest.values().map(|&at| &copies[at]));
    let by_fingerprint: HashMap<u64, usize> = copies
        .iter()
        .enumerate()
        .map(|(at, copy)| (copy.fingerprint, at))
        .collect();
    let mut kept: HashSet<usize> = newest.into_values().collect();
    let mut left: Vec<usize> = kept.iter().copied().collect();
    while let Some(at) = left.pop() {
        for (.., fingerprint) in &copies[at].record.deps {
            if let Some(&dep) = by_fingerprint.get(fingerprint)
                && kept.insert(dep)
            {
                left.push(dep);
            }
        }
    }
    let copies = copies.into_iter().enumerate();
    old.extend(
        copies
            .filter(|(at, _)| !kept.contains(at))
            .map(|(_, copy)| copy.folder),
    );
    old
}

fn read(folder: PathBuf) -> Option<Copy> {
    let hash = folder.file_name()?.to_str()?;
    let package = folder.parent()?.file_name()?.to_str()?;
    let kept = folder.join("fingerprint");
    let names = files(&kept);
    let mut records = names.iter().filter_map(|name| name.strip_suffix(".json"));
    let name = records.next()?;
    if records.next().is_some() {
        return None;
    }
    let record = fs::read(kept.join(format!("{name}.json"))).ok()?;
    let fingerprint = fs::read_to_string(kept.join(name)).ok()?;
    // Cargo writes the number's bytes from the lowest up.
    let fingerprint = u64::from_str_radix(&fingerprint, 16).ok()?.swap_bytes();
    // Written as the compiler starts; stable Cargo leaves it alone when it only uses the copy.
    let built = fs::metadata(kept.join("invoked.timestamp"))
        .or_else(|_| fs::metadata(kept.join(name)))
        .and_then(|found| found.modified())
        .ok()?;
    let crate_name = files(&folder.join("out"))
        .iter()
        .filter_map(|file| file.strip_suffix(".d"))
        // Build scripts go without the hash.
        .map(|file| {
            file.strip_suffix(&format!("-{hash}"))
                .unwrap_or(file)
                .to_owned()
        })
        // What a build script made when it ran can be called anything.
        .find(|_| !name.starts_with("run-"));
    Some(Copy {
        record: serde_json::from_slice(&record).ok()?,
        output: (package.to_owned(), name.to_owned()),
        crate_name,
        fingerprint,
        built,
        folder,
    })
}

fn files(dir: &Path) -> Vec<String> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect()
}

/// `incremental\<crate>-<id>` does not say which copy it belongs to, but each has one of its own:
/// as many of a crate stay as it has newest copies. One too many gone only slows one build down.
fn old_incremental<'a>(profile: &Path, newest: impl Iterator<Item = &'a Copy>) -> Vec<PathBuf> {
    let mut wanted: HashMap<&str, usize> = HashMap::new();
    for name in newest.filter_map(|copy| copy.crate_name.as_deref()) {
        *wanted.entry(name).or_default() += 1;
    }
    let mut by_crate: HashMap<String, Vec<(SystemTime, PathBuf)>> = HashMap::new();
    for folder in folders(&profile.join("incremental")) {
        let name = folder.file_name().and_then(|name| name.to_str());
        let Some((name, _)) = name.and_then(|name| name.rsplit_once('-')) else {
            continue;
        };
        let changed = fs::metadata(&folder).and_then(|found| found.modified());
        if let (true, Ok(changed)) = (wanted.contains_key(name), changed) {
            by_crate
                .entry(name.to_owned())
                .or_default()
                .push((changed, folder));
        }
    }
    let mut old = Vec::new();
    for (name, mut folders) in by_crate {
        folders.sort_unstable_by(|a, b| b.cmp(a));
        old.extend(
            folders
                .into_iter()
                .skip(wanted[name.as_str()])
                .map(|(_, f)| f),
        );
    }
    old
}
