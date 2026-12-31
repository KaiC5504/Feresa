//! The side the files go to. Nothing here changes before all of them have arrived and the other
//! device says to put them in place.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use feresa_link::Stream;
use feresa_protocol::{DeviceId, ProjectId};
use tokio::time::timeout;

use super::project::{place_of, set_up};
use super::{Batch, Coming, Goal, MOST, Place, Placed, Sum, keep_same};
use crate::devices::SILENCE;
use crate::moves::exchange::{gone, patiently_blocking, put, there};
use crate::moves::wire::{self, Answer, Reply, STANDSTILL, hash_of, one_line, within};
use crate::moves::{self, Hashes, link_on_the_way, never_sent, project_like, room_for};
use crate::{Core, awake};

/// In the data folder.
const STAGING: &str = "incoming-files";
/// What Windows takes in one name of a path.
const LONGEST_NAME: usize = 255;
const LONGEST_PATH: usize = 1_000;

/// Deletes what a core that ended suddenly had taken in.
pub(crate) fn remove_unfinished(data_dir: &Path) {
    if let Err(err) = gone(fs::remove_dir_all(data_dir.join(STAGING))) {
        tracing::warn!("cannot delete files that had not all arrived: {err}");
    }
}

/// Where a batch waits until all of it is here, deleted when this is dropped.
pub(crate) struct Staging {
    folder: PathBuf,
    /// For one that goes on after a restart, whose owner deletes it.
    kept: bool,
}

impl Staging {
    pub(crate) async fn make(core: &Core) -> io::Result<Staging> {
        let staging = core.config.data_dir.join(STAGING);
        let staging = Staging {
            folder: staging.join(uuid::Uuid::now_v7().to_string()),
            kept: false,
        };
        tokio::fs::create_dir_all(&staging.folder).await?;
        Ok(staging)
    }

    pub(crate) fn kept(folder: PathBuf) -> io::Result<Staging> {
        fs::create_dir_all(&folder)?;
        Ok(Staging { folder, kept: true })
    }

    /// Deletes it, also when a program that has just ended still holds something in it.
    pub(super) async fn delete(mut self) {
        self.kept = true;
        moves::delete_folder(&self.folder).await;
    }

    /// Where the file at this place in the batch is until then.
    pub(crate) fn file(&self, at: usize) -> PathBuf {
        self.folder.join(at.to_string())
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if self.kept {
            return;
        }
        if let Err(err) = fs::remove_dir_all(&self.folder) {
            tracing::warn!("cannot delete files that were taken in: {err}");
        }
    }
}

/// Where a batch lands here.
#[derive(Clone)]
pub(crate) struct Landing {
    pub(crate) folder: PathBuf,
    project: Option<ProjectId>,
}

enum End {
    /// Why not, in a sentence for the owner of the other device.
    Refused(String),
    /// The other device hung up, or this core is stopping.
    Gone,
}

impl From<io::Error> for End {
    fn from(err: io::Error) -> End {
        tracing::warn!("files of another device did not all arrive: {err}");
        End::Gone
    }
}

pub(crate) async fn take(core: &Arc<Core>, from: DeviceId, batch: Batch, mut stream: Stream) {
    let _counted = core.devices.files.count();
    let _awake = awake::ask("Feresa is taking in files from another of your devices.");
    let arriving = tokio::select! {
        arrived = arrive(core, &batch, &mut stream) => arrived,
        () = core.devices.closing() => Err(End::Gone),
    };
    let answer = match arriving {
        Ok((_, staging, _)) if let Goal::NewProject(new) = &batch.to => {
            let setting_up = set_up(
                core.clone(),
                one_line(&batch.called),
                new.as_ref().clone(),
                staging,
            );
            let setting_up = wire::while_working(&mut stream, tokio::spawn(setting_up));
            match setting_up.await {
                Ok(Ok(())) => Answer::Placed(Placed {
                    placed: batch.files.into_iter().map(|it| it.path).collect(),
                    ..Placed::default()
                }),
                Ok(Err(why)) => Answer::Refused(why),
                Err(err) => {
                    tracing::error!("setting up a project broke off: {err}");
                    Answer::Refused(moves::WENT_WRONG.into())
                }
            }
        }
        Ok((landing, staging, hashes)) => {
            // On its own, so a stream that closes meanwhile does not leave it half done.
            let placing = place_all(core.clone(), from, batch, landing, staging.into(), hashes);
            let placing = wire::while_working(&mut stream, tokio::spawn(placing));
            Answer::Placed(placing.await.unwrap_or_else(|err| {
                tracing::error!("putting files in place broke off: {err}");
                Placed::default()
            }))
        }
        Err(End::Refused(why)) => Answer::Refused(why),
        Err(End::Gone) => return,
    };
    let _ = timeout(SILENCE, wire::write(&mut stream, &Reply::Answer(answer))).await;
}

/// Returns once all files are here, whole, and are to be put in place.
async fn arrive(
    core: &Arc<Core>,
    batch: &Batch,
    stream: &mut Stream,
) -> Result<(Landing, Staging, Vec<String>), End> {
    let landing = wire::while_working(stream, landing(core, batch, 0)).await;
    let landing = landing.map_err(End::Refused)?;
    let staging = Staging::make(core).await?;
    wire::write(stream, &Reply::Answer(Answer::SendThem)).await?;

    let mut hashes = Vec::with_capacity(batch.files.len());
    for (at, coming) in batch.files.iter().enumerate() {
        let file = staging.file(at);
        let hash = wire::receive_hashed(stream, coming.bytes, &file, |_| ()).await;
        let hash = hash.map_err(End::Refused)?;
        let sum: Sum = within(STANDSTILL, wire::read_any(stream)).await?;
        if !hash.eq_ignore_ascii_case(&sum.sha256) {
            return Err(End::Refused("What was sent arrived damaged.".into()));
        }
        hashes.push(hash);
    }
    wire::write(stream, &Reply::Received).await?;
    let Place {} = within(STANDSTILL, wire::read_any(stream)).await?;
    Ok((landing, staging, hashes))
}

/// As `landing`, for a folder of Feresa's own.
pub(crate) async fn landing_in(
    core: &Core,
    batch: &Batch,
    folder: PathBuf,
    here: u64,
) -> Result<Landing, String> {
    if let Some(why) = refused(batch, &folder) {
        return Err(why);
    }
    let sizes = batch.files.iter().map(|it| it.bytes);
    let needed = sizes.fold(0, u64::saturating_add).saturating_sub(here);
    room_for(core, &one_line(&batch.called), &folder, needed).await?;
    Ok(Landing {
        folder,
        project: None,
    })
}

/// `here` is how many bytes of it have arrived before. The error is a sentence for the owner of the
/// other device.
pub(crate) async fn landing(core: &Arc<Core>, batch: &Batch, here: u64) -> Result<Landing, String> {
    let you = one_line(&batch.called);
    let landing = match &batch.to {
        Goal::Project(marks) => {
            let project = project_like(core, &you, marks).await?;
            Landing {
                folder: project.path.into(),
                project: Some(project.id),
            }
        }
        Goal::Folder(folder) => {
            let (folder, data_dir) = (PathBuf::from(folder), core.config.data_dir.clone());
            let you = you.clone();
            let usable = tokio::task::spawn_blocking(move || usable(&you, folder, &data_dir));
            Landing {
                folder: usable.await.map_err(|_| moves::WENT_WRONG)??,
                project: None,
            }
        }
        Goal::NewProject(new) => Landing {
            folder: place_of(core, &you, new).await?,
            project: None,
        },
    };
    if let Some(why) = refused(batch, &landing.folder) {
        return Err(why);
    }
    let sizes = batch.files.iter().map(|it| it.bytes);
    let mut needed = sizes.fold(0, u64::saturating_add);
    if matches!(batch.to, Goal::NewProject(_)) {
        // Once as it arrives and once where it lands.
        needed = needed.saturating_mul(2);
    }
    room_for(core, &you, &landing.folder, needed.saturating_sub(here)).await?;
    Ok(landing)
}

fn usable(you: &str, folder: PathBuf, data_dir: &Path) -> Result<PathBuf, String> {
    let shown = one_line(&folder.display().to_string());
    if !folder.is_absolute() || !folder.is_dir() {
        return Err(format!("There is no folder {shown} on {you}."));
    }
    let real = |folder: &Path| dunce::canonicalize(folder);
    match (real(&folder), real(data_dir)) {
        (Ok(real), Ok(data_dir)) if !real.starts_with(&data_dir) => Ok(folder),
        _ => Err(format!("Files cannot go into {shown} on {you}.")),
    }
}

/// The device that sends keeps these rules too, but what it says is not to be relied on.
pub(crate) fn refused(batch: &Batch, folder: &Path) -> Option<String> {
    if batch.files.is_empty() || batch.files.len() > MOST {
        return Some("That is not a number of files that can go at once.".into());
    }
    if matches!(batch.to, Goal::NewProject(_)) && batch.files.len() != 1 {
        return Some("What was announced makes no sense. Update Feresa on both devices.".into());
    }
    let into_project = matches!(batch.to, Goal::Project(_));
    let mut seen = HashSet::new();
    batch.files.iter().find_map(|Coming { path, picked, .. }| {
        let shown = one_line(path);
        if !is_inside(path) || (!into_project && path.contains('/')) {
            return Some(format!("{shown} has a name that cannot be sent."));
        }
        if let Some(what) = never_sent(&folder.join(path))
            && !(into_project && *picked)
        {
            return Some(format!("{shown} is {what}, which is never sent."));
        }
        // Windows takes names that differ only in case for the same one.
        (into_project && !seen.insert(path.to_lowercase()))
            .then(|| format!("{shown} would be there twice."))
    })
}

/// Whether a path with `/` stays below its folder on any system, out of git's own folder, and
/// names a file: Windows opens a device for `nul` and its like, whatever extension follows.
pub(super) fn is_inside(path: &str) -> bool {
    path.len() <= LONGEST_PATH && path.split('/').all(is_usable_name)
}

fn is_usable_name(name: &str) -> bool {
    let of_a_device = || {
        let stem = name.split('.').next().unwrap_or_default().trim_end();
        let stem = stem.to_ascii_lowercase();
        let numbered = ["com", "lpt"].iter().any(|kind| {
            let number = stem.strip_prefix(kind).unwrap_or_default();
            matches!(
                number,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        });
        numbered || ["con", "prn", "aux", "nul", "conin$", "conout$"].contains(&&*stem)
    };
    // `git~1` is another name Windows can have for `.git`.
    let of_git = || {
        let name = name.to_ascii_lowercase();
        name == ".git" || name.starts_with("git~")
    };
    let is_bad = |c: char| c.is_control() || r#"\:*?"<>|"#.contains(c);
    (1..=LONGEST_NAME).contains(&name.len())
        && !name.contains(is_bad)
        && !name.ends_with(['.', ' '])
        && !of_a_device()
        && !of_git()
}

pub(crate) async fn place_all(
    core: Arc<Core>,
    from: DeviceId,
    batch: Batch,
    landing: Landing,
    staging: Arc<Staging>,
    hashes: Vec<String>,
) -> Placed {
    let into_project = landing.project.is_some();
    let placing = tokio::task::spawn_blocking(move || {
        let mut said = Placed::default();
        let mut same = Hashes::new();
        for (at, (coming, hash)) in batch.files.into_iter().zip(hashes).enumerate() {
            let staged = staging.file(at);
            keep_time(&staged, coming.modified_ms);
            let landed = if into_project {
                replace(&landing.folder, &coming, &staged, &hash)
            } else {
                add(&landing.folder, &coming.path, &staged, &hash)
            };
            match landed {
                Ok(how) => {
                    match how {
                        Landed::AsItIs => {}
                        Landed::Replaced => said.replaced.push(coming.path.clone()),
                        Landed::Renamed(name) => said.renamed.push((coming.path.clone(), name)),
                    }
                    said.placed.push(coming.path.clone());
                    same.insert(coming.path, hash);
                }
                Err(why) => said.stayed.push(format!("{} ({why})", coming.path)),
            }
        }
        (said, same)
    });
    let (said, same) = match placing.await {
        Ok(done) => done,
        Err(err) => {
            tracing::error!("putting files in place broke off: {err}");
            return Placed::default();
        }
    };
    if let Some(project) = landing.project {
        keep_same(&core, from, project, same).await;
    }
    said
}

enum Landed {
    AsItIs,
    /// The one that was there is in the Recycle Bin.
    Replaced,
    Renamed(String),
}

const NOT_SAVED: &str = "it could not be saved there";

/// Puts a file in its place in a project. The error says why it is not there.
fn replace(
    folder: &Path,
    coming: &Coming,
    staged: &Path,
    hash: &str,
) -> Result<Landed, &'static str> {
    let path = &coming.path;
    if !matches!(link_on_the_way(folder, path), Ok(None)) {
        return Err("its folder is a link or a file there");
    }
    let to = folder.join(path);
    let old = match to.symlink_metadata() {
        Err(err) if err.kind() == ErrorKind::NotFound => None,
        Ok(about) if about.is_file() => Some(hash_of(&to).map_err(|err| {
            tracing::warn!("cannot read {path}: {err}");
            "the one there could not be read"
        })?),
        Ok(_) => return Err("a folder or a link there has that name"),
        Err(_) => return Err("the one there could not be read"),
    };
    let old = old.map(|(_, hash)| hash);
    if old.as_deref() == Some(hash) {
        return Ok(Landed::AsItIs);
    }
    if old.is_some() && old != coming.replaces {
        return Err("changed there meanwhile");
    }
    let near = Near::bring(staged, &to)?;
    if old.is_some() {
        trash::delete(&to).map_err(|err| {
            tracing::warn!("cannot recycle {path}: {err}");
            "the old one could not go to the Recycle Bin"
        })?;
    }
    match patiently_blocking(|| Ok(()), || put(&near.0, &to, false)) {
        Ok(()) if old.is_some() => Ok(Landed::Replaced),
        Ok(()) => Ok(Landed::AsItIs),
        Err(err) => {
            tracing::error!("cannot put {path} in place: {err:#}");
            Err(match old {
                Some(_) => "it could not be saved there, and the old one is in the Recycle Bin",
                None => NOT_SAVED,
            })
        }
    }
}

/// Puts a file into a folder, beside whatever has its name there.
fn add(folder: &Path, name: &str, staged: &Path, hash: &str) -> Result<Landed, &'static str> {
    let near = Near::bring(staged, &folder.join(name))?;
    let bytes = near.0.metadata().map_err(|_| NOT_SAVED)?.len();
    for n in 1..=MOST {
        let called = numbered(name, n);
        let to = folder.join(&called);
        let is_same = || {
            let about = to.symlink_metadata();
            about.is_ok_and(|about| about.is_file() && about.len() == bytes)
                && hash_of(&to).is_ok_and(|(_, there)| there == hash)
        };
        if there(&to) {
            if !is_same() {
                continue;
            }
        } else if let Err(err) = patiently_blocking(|| Ok(()), || put(&near.0, &to, false)) {
            // Something else took the name in between.
            if there(&to) {
                continue;
            }
            tracing::error!("cannot put a file in place: {err:#}");
            return Err(NOT_SAVED);
        }
        return Ok(match n {
            1 => Landed::AsItIs,
            _ => Landed::Renamed(called),
        });
    }
    Err("its name is taken there")
}

fn numbered(name: &str, n: usize) -> String {
    if n == 1 {
        return name.to_owned();
    }
    match name.rsplit_once('.') {
        Some((stem, kind)) if !stem.is_empty() => format!("{stem} ({n}).{kind}"),
        _ => format!("{name} ({n})"),
    }
}

/// A file in the folder it is to go into, under a name of its own, so that what is left is one
/// step that either happens or does not. Deleted when this is dropped, if it is still there.
struct Near(PathBuf);

impl Near {
    fn bring(staged: &Path, to: &Path) -> Result<Near, &'static str> {
        let bring = || {
            let folder = to.parent().ok_or(ErrorKind::InvalidInput)?;
            fs::create_dir_all(folder)?;
            let near = Near(folder.join(format!("~feresa-{}", uuid::Uuid::now_v7())));
            // Another drive takes a copy.
            if fs::rename(staged, &near.0).is_err() {
                fs::copy(staged, &near.0)?;
                File::options().write(true).open(&near.0)?.sync_all()?;
            }
            io::Result::Ok(near)
        };
        bring().map_err(|err| {
            tracing::error!("cannot bring a file to its folder: {err}");
            NOT_SAVED
        })
    }
}

impl Drop for Near {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn keep_time(file: &Path, modified_ms: Option<u64>) {
    let Some(at) = modified_ms.and_then(|ms| UNIX_EPOCH.checked_add(Duration::from_millis(ms)))
    else {
        return;
    };
    let set = File::options().write(true).open(file);
    if let Err(err) = set.and_then(|file| file.set_modified(at)) {
        tracing::warn!("cannot keep when a file was last changed: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moves::wire::ProjectMarks;

    #[test]
    fn a_path_cannot_leave_its_folder() {
        for path in [
            ".env",
            "a/b c/.env.local",
            "com/a",
            "ä.txt",
            ".gitignore",
            "console.log",
        ] {
            assert!(is_inside(path), "{path}");
        }
        for path in [
            "",
            "/a",
            "a/",
            "a//b",
            "..",
            "../a",
            "a/../../b",
            "./a",
            "a\\..\\b",
            "C:/a",
            "a:stream",
            "nul",
            "NUL.txt",
            "a/com1.log",
            "LPT¹",
            "a.",
            "a ",
            ".git/hooks/pre-commit",
            "sub/.GIT/config",
            "GIT~1/config",
            "a\u{0}b",
        ] {
            assert!(!is_inside(path), "{path:?}");
        }
        assert!(!is_inside(&"a".repeat(256)));
        assert!(!is_inside(&"a/".repeat(600)));
    }

    #[test]
    fn a_batch_is_looked_at_again_where_it_lands() {
        let refused = |to: Goal, folder: &str, paths: &[&str], picked: bool| {
            let files = paths.iter().map(|path| Coming {
                path: (*path).into(),
                bytes: 1,
                modified_ms: None,
                replaces: None,
                picked,
            });
            let batch = Batch {
                called: "Laptop".into(),
                to,
                files: files.collect(),
            };
            super::refused(&batch, Path::new(folder))
        };
        let project = || {
            Goal::Project(ProjectMarks {
                name: "app".into(),
                path: "C:\\app".into(),
                github: None,
                roots: Vec::new(),
            })
        };
        let folder = || Goal::Folder("C:\\x".into());
        for (to, into, paths, picked) in [
            (project(), "C:\\app", &[".env", "a/.env"][..], false),
            (folder(), "C:\\x", &["a.txt", "a.txt"], false),
            (project(), "C:\\app", &["a.pem"], true),
        ] {
            assert_eq!(refused(to, into, paths, picked), None, "{paths:?}");
        }
        let key = refused(folder(), "C:\\x", &["a.pem"], true);
        assert!(key.is_some(), "only into its project");
        for (to, into, paths) in [
            (project(), "C:\\app", &["../a"][..]),
            (project(), "C:\\app", &["a.pem"]),
            (project(), "C:\\app", &["a.txt", "A.TXT"]),
            (project(), "C:\\app", &[]),
            (folder(), "C:\\x", &["a/b.txt"]),
            (folder(), "C:\\Users\\me\\.codex", &["auth.json"]),
        ] {
            assert!(refused(to, into, paths, false).is_some(), "{paths:?}");
        }
    }

    #[test]
    fn a_taken_name_gets_a_number_and_the_same_file_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let there = dir.path().join("there");
        fs::create_dir(&there).unwrap();
        let send = |text: &str| {
            let staged = dir.path().join("0");
            fs::write(&staged, text).unwrap();
            let hash = hash_of(&staged).unwrap().1;
            match add(&there, "a.b.zip", &staged, &hash) {
                Ok(Landed::AsItIs) => "a.b.zip".to_owned(),
                Ok(Landed::Renamed(name)) => name,
                _ => panic!("it is not there"),
            }
        };
        assert_eq!(send("one"), "a.b.zip");
        assert_eq!(send("two"), "a.b (2).zip");
        assert_eq!(send("one"), "a.b.zip");
        assert_eq!(send("two"), "a.b (2).zip");
        assert_eq!(fs::read_dir(&there).unwrap().count(), 2);
        assert_eq!(fs::read(there.join("a.b.zip")).unwrap(), b"one");
        assert_eq!(numbered(".env", 2), ".env (2)");
    }
}
