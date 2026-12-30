//! The side that has the files.

use std::collections::BTreeSet;
use std::fs::Metadata;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use feresa_link::Stream;
use feresa_protocol::{
    Device, DeviceId, DeviceSendFilesParams, FileToSend, FilesGoTo, FilesSent, FilesSentState,
    RpcError,
};
use tokio::sync::Notify;
use tokio::time::sleep;

use super::take::is_inside;
use super::{
    Batch, Coming, Goal, MOST, Place, Placed, Sum, keep_same, lock, no_answer, picked_keys,
    project_with, reachable,
};
use crate::devices::{Unreachable, note};
use crate::moves::wire::{self, Answer, NotSent, Opening, Reply, STANDSTILL, one_line};
use crate::moves::{Hashes, link_on_the_way, marks, never_sent};
use crate::router::{bad_request, blocking, conflict, internal};
use crate::store::now_ms;
use crate::{Core, awake};

/// How often the windows hear how much is sent.
const TOLD_EVERY: Duration = Duration::from_millis(500);
/// The most sentences about single files of a batch.
const MOST_NOTES: usize = 8;

/// A file to send, as it was when the batch was put together.
pub(super) struct Source {
    pub(super) file: PathBuf,
    pub(super) modified: Option<SystemTime>,
}

pub(super) fn so_far(batch: &Batch, sent: u64) -> FilesSentState {
    let total = batch.files.iter().map(|it| it.bytes).sum();
    FilesSentState::Sending { sent, total }
}

pub(super) enum End {
    Stopped,
    Failed(String),
}

pub(super) fn failed<T>(why: impl Into<String>) -> Result<T, End> {
    Err(End::Failed(why.into()))
}

/// Answers once the files are on their way.
pub(crate) async fn send(core: &Arc<Core>, params: DeviceSendFilesParams) -> Result<(), RpcError> {
    let DeviceSendFilesParams {
        device_id,
        to,
        files,
    } = params;
    let device = reachable(core, &device_id)?;
    if files.is_empty() {
        return Err(bad_request("Pick a file to send."));
    }
    if files.len() > MOST {
        return Err(bad_request(format!(
            "That is {} files, and {MOST} can go at once.",
            files.len()
        )));
    }
    let (goal, to, project) = match to {
        FilesGoTo::Project { project_id } => {
            let project = project_with(core, project_id).await?;
            let marks = marks(&project).await.map_err(internal)?;
            (Goal::Project(marks), project.name.clone(), Some(project))
        }
        FilesGoTo::Folder { path } => {
            let named = path.rsplit(['/', '\\']).find(|part| !part.is_empty());
            let name = named.unwrap_or(&path).to_owned();
            (Goal::Folder(path), name, None)
        }
    };
    let root = project.as_ref().map(|it| PathBuf::from(&it.path));
    let picked = match &project {
        Some(project) => {
            let (device, project) = (device_id.clone(), project.id.clone());
            let picked = core.db(move |db| picked_keys(db, &device, &project, None));
            picked.await?
        }
        None => BTreeSet::new(),
    };
    let looking = move || {
        let looked = files.into_iter();
        let looked = looked.map(|file| look(file, root.as_deref(), &picked));
        looked.collect::<Result<Vec<_>, String>>()
    };
    let looked = blocking(looking).await?.map_err(bad_request)?;
    let (files, sources): (_, Vec<_>) = looked.into_iter().unzip();
    let batch = Batch {
        called: device.name.clone(),
        to: goal,
        files,
    };
    let mut way = OnItsWay::begin(core, device, sources.len(), false)?;
    way.to = to;
    way.show(so_far(&batch, 0)).await;
    let sending = core.clone();
    core.devices.state().mind(async move {
        let _counted = sending.devices.files.count();
        let _awake = awake::ask("Feresa is sending files to another of your devices.");
        let went = match way.go(&batch, &sources).await {
            Ok((said, hashes)) => {
                if let Some(project) = project {
                    let same = said.placed.iter();
                    let same = same.filter_map(|path| hashes.get_key_value(path));
                    let same = same.map(|(path, hash)| (path.clone(), hash.clone()));
                    keep_same(&sending, device_id, project.id, same.collect()).await;
                }
                Ok((said.placed.len() as u32, notes(&way.device.name, &said)))
            }
            Err(end) => Err(end),
        };
        way.over(went).await;
    });
    Ok(())
}

/// Leaves the other device as it was.
pub(crate) fn stop(core: &Core, device: &DeviceId) -> Result<(), RpcError> {
    let mut leaving = lock(&core.devices.files.leaving);
    let Some(way) = leaving.get_mut(device) else {
        return Ok(());
    };
    if way.placing {
        return Err(conflict("The files are being put in place already."));
    }
    way.stopping = true;
    way.wake.notify_one();
    Ok(())
}

/// How far a batch that leaves this device is.
#[derive(Default)]
pub(super) struct Leaving {
    stopping: bool,
    placing: bool,
    wake: Arc<Notify>,
}

/// The one batch on its way to a device, until this is dropped.
pub(super) struct OnItsWay {
    pub(super) core: Arc<Core>,
    pub(super) device: Device,
    count: usize,
    /// The name of where they go.
    pub(super) to: String,
    whole_project: bool,
    pub(super) stopped: Arc<Notify>,
}

impl OnItsWay {
    pub(super) fn begin(
        core: &Arc<Core>,
        device: Device,
        count: usize,
        whole_project: bool,
    ) -> Result<OnItsWay, RpcError> {
        let mut leaving = lock(&core.devices.files.leaving);
        if leaving.contains_key(&device.id) {
            let why = format!("Files are on their way to {} already.", device.name);
            return Err(conflict(why));
        }
        let new = Leaving::default();
        let stopped = new.wake.clone();
        leaving.insert(device.id.clone(), new);
        Ok(OnItsWay {
            core: core.clone(),
            device,
            count,
            to: String::new(),
            whole_project,
            stopped,
        })
    }

    /// Tells the windows how far it is, also once this is dropped.
    pub(super) fn show(&self, state: FilesSentState) -> impl Future<Output = ()> + use<> {
        let files = FilesSent {
            count: self.count as u32,
            to: self.to.clone(),
            whole_project: self.whole_project,
            state,
        };
        let (core, to) = (self.core.clone(), self.device.id.clone());
        async move {
            note(&core, move |_, state| {
                if state.paired.iter().any(|it| it.id == to) {
                    state.files.insert(to, files);
                }
                Ok(())
            })
            .await;
        }
    }

    /// Tells how it `went`: how many files are in place, with sentences about some of them.
    pub(super) async fn over(self, went: Result<(u32, Vec<String>), End>) {
        let showing = self.show(match went {
            Ok((placed, notes)) => FilesSentState::Done {
                ended_ms: now_ms(),
                placed,
                notes,
            },
            Err(End::Stopped) => FilesSentState::Stopped,
            Err(End::Failed(why)) => FilesSentState::Failed { why },
        });
        // Before the owner hears that it is over, so the next batch can start at once.
        drop(self);
        showing.await;
    }

    /// From here on nothing stops it; `false` when it was stopped before.
    fn place(&self) -> bool {
        let mut leaving = lock(&self.core.devices.files.leaving);
        let Some(way) = leaving.get_mut(&self.device.id) else {
            return false;
        };
        way.placing = !way.stopping;
        way.placing
    }

    /// What the other device made of them, and the hashes of what was sent.
    pub(super) async fn go(
        &self,
        batch: &Batch,
        sources: &[Source],
    ) -> Result<(Placed, Hashes), End> {
        let (mut stream, hashes) = tokio::select! {
            sent = self.send_all(batch, sources) => sent?,
            () = self.stopped.notified() => return Err(End::Stopped),
        };
        if !self.place() {
            return Err(End::Stopped);
        }
        self.show(FilesSentState::Placing).await;
        let name = &self.device.name;
        let placed = async {
            wire::write(&mut stream, &Place {}).await?;
            self.answer(&mut stream).await
        };
        match placed.await {
            Ok(Reply::Answer(Answer::Placed(placed))) => Ok((placed, hashes)),
            Ok(other) => failed(other.refusal(name)),
            Err(err) => {
                tracing::warn!("a device did not say whether it has put files in place: {err}");
                let doing = match self.whole_project {
                    true => "set the project up, so it may be there",
                    false => "put them in place, so some may be there",
                };
                failed(format!("{name} stopped answering while it {doing}."))
            }
        }
    }

    async fn answer(&self, stream: &mut Stream) -> io::Result<Reply> {
        let devices = &self.core.devices;
        devices.reply(stream, &self.device.id, STANDSTILL).await
    }

    /// Returns once the device has all of them, with none of them in place.
    async fn send_all(&self, batch: &Batch, sources: &[Source]) -> Result<(Stream, Hashes), End> {
        let name = &self.device.name;
        let gone = |err: io::Error| {
            tracing::warn!("files did not reach another device: {err}");
            End::Failed(format!("{name} stopped answering."))
        };
        let opening = Opening::Files(Box::new(batch.clone()));
        let opened = self.core.devices.open(&self.device.id, &opening).await;
        let mut stream = opened.map_err(gone)?;
        let ready_there = self.answer(&mut stream).await;
        let ready_there = ready_there.map_err(|err| match self.whole_project {
            true => End::Failed(no_answer(name, &Unreachable(err))),
            false => gone(err),
        });
        match ready_there? {
            Reply::Answer(Answer::SendThem) => {}
            other => return failed(other.refusal(name)),
        }

        let sent = AtomicU64::new(0);
        let telling = async {
            loop {
                sleep(TOLD_EVERY).await;
                self.show(so_far(batch, sent.load(Ordering::Relaxed))).await;
            }
        };
        let sending = async {
            let mut hashes = Hashes::new();
            let mut before = 0;
            for (coming, source) in batch.files.iter().zip(sources) {
                let path = &coming.path;
                let progress = |bytes| sent.store(before + bytes, Ordering::Relaxed);
                let hash = match send_one(&mut stream, coming, source, progress).await {
                    Ok(hash) => hash,
                    Err(NotSent::Unread(err)) if err.kind() == ErrorKind::InvalidData => {
                        return failed(format!(
                            "{path} changed while it was being sent. Try again."
                        ));
                    }
                    Err(NotSent::Unread(err)) => {
                        tracing::warn!("cannot read a file to send: {err}");
                        return failed(format!("{path} could not be read."));
                    }
                    // One that gives up says why before it stops reading.
                    Err(NotSent::Stopped(err)) => match self.answer(&mut stream).await {
                        Ok(Reply::Answer(Answer::Refused(why))) => return failed(why),
                        _ => return Err(gone(err)),
                    },
                };
                hashes.insert(path.clone(), hash);
                before += coming.bytes;
            }
            match self.answer(&mut stream).await.map_err(gone)? {
                Reply::Received => Ok(hashes),
                other => failed(other.refusal(name)),
            }
        };
        let hashes = tokio::select! {
            done = sending => done?,
            () = telling => unreachable!("it goes on until all is sent"),
        };
        Ok((stream, hashes))
    }
}

impl Drop for OnItsWay {
    fn drop(&mut self) {
        lock(&self.core.devices.files.leaving).remove(&self.device.id);
    }
}

/// A file by its full path. The error is a sentence for the owner.
pub(crate) fn look_at(path: &str) -> Result<Coming, String> {
    let file = FileToSend {
        path: path.to_owned(),
        replaces: None,
    };
    look(file, None, &BTreeSet::new()).map(|(coming, _)| coming)
}

/// `root` is the project's folder, and `picked` are the keys in it that the owner has picked. The
/// error is a sentence for the owner.
fn look(
    asked: FileToSend,
    root: Option<&Path>,
    picked: &BTreeSet<String>,
) -> Result<(Coming, Source), String> {
    let FileToSend { path, replaces } = asked;
    let (file, path) = match root {
        Some(root) => {
            if !is_inside(&path) {
                return Err(format!("{path} is not a file of the project."));
            }
            if !matches!(link_on_the_way(root, &path), Ok(None)) {
                return Err(format!("{path} is behind a link."));
            }
            (root.join(&path), path)
        }
        None => {
            let file = PathBuf::from(&path);
            if !file.is_absolute() {
                return Err(format!("{path} is not a full path."));
            }
            let name = file.file_name().and_then(|name| name.to_str());
            let name = name.filter(|name| is_inside(name));
            let name = name.ok_or_else(|| format!("{path} has a name that cannot be sent."))?;
            let name = name.to_owned();
            (file, name)
        }
    };
    let key = never_sent(&file);
    if let Some(what) = key
        && !(root.is_some() && picked.contains(&path))
    {
        let how = match root {
            Some(_) => "which goes only once it is picked",
            None => "which is never sent",
        };
        return Err(format!("{path} is {what}, {how}."));
    }
    let about = match root {
        Some(_) => file.symlink_metadata(),
        None => file.metadata(),
    };
    let about = about.map_err(|err| match err.kind() {
        ErrorKind::NotFound => format!("{path} is not there any more."),
        _ => format!("{path} could not be read."),
    })?;
    if !about.is_file() {
        return Err(format!("{path} is not a file."));
    }
    let coming = Coming {
        path,
        bytes: about.len(),
        modified_ms: modified_ms(&about),
        replaces,
        picked: key.is_some(),
    };
    let modified = about.modified().ok();
    Ok((coming, Source { file, modified }))
}

pub(crate) fn modified_ms(about: &Metadata) -> Option<u64> {
    let since = about.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    since.as_millis().try_into().ok()
}

/// `Unread` with `InvalidData` is a file that is not as it was announced any more.
async fn send_one(
    stream: &mut Stream,
    coming: &Coming,
    source: &Source,
    progress: impl Fn(u64),
) -> Result<String, NotSent> {
    let sha256 = wire::send_file(stream, coming.bytes, &source.file, progress).await?;
    let about = tokio::fs::metadata(&source.file).await;
    let about = about.map_err(NotSent::Unread)?;
    if about.len() != coming.bytes || about.modified().ok() != source.modified {
        return Err(NotSent::Unread(ErrorKind::InvalidData.into()));
    }
    let sum = Sum {
        sha256: sha256.clone(),
    };
    let written = wire::write(stream, &sum).await;
    written.map_err(NotSent::Stopped)?;
    Ok(sha256)
}

/// What the owner should know besides how many are in place.
pub(crate) fn notes(name: &str, said: &Placed) -> Vec<String> {
    let mut notes = match &said.replaced[..] {
        [] => Vec::new(),
        [one] => vec![format!(
            "The old {} of {name} is in its Recycle Bin.",
            one_line(one)
        )],
        more => vec![format!(
            "The {} old ones of {name} are in its Recycle Bin.",
            more.len()
        )],
    };
    let renamed = said.renamed.iter().map(|(from, to)| {
        let (from, to) = (one_line(from), one_line(to));
        format!("{from} is there as {to}, as the name was taken.")
    });
    let stayed = said.stayed.iter();
    let stayed = stayed.map(|path| format!("Not put there: {}.", one_line(path)));
    // What did not work comes before what merely has another name.
    let singles: Vec<_> = stayed.chain(renamed).collect();
    let more = singles.len().saturating_sub(MOST_NOTES);
    notes.extend(singles.into_iter().take(MOST_NOTES));
    if more > 0 {
        notes.push(format!("And {more} more like these."));
    }
    notes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_what_is_no_file_do_not_leave() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.txt", "app.key", "picked.key"] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let full = |name: &str| dir.path().join(name).to_str().unwrap().to_owned();
        let ask = |path: &str, root| {
            let file = FileToSend {
                path: path.into(),
                replaces: None,
            };
            let picked = BTreeSet::from(["picked.key".to_owned(), full("picked.key")]);
            look(file, root, &picked).map(|(coming, _)| (coming.path, coming.picked))
        };
        assert_eq!(ask("a.txt", Some(dir.path())), Ok(("a.txt".into(), false)));
        assert_eq!(ask(&full("a.txt"), None), Ok(("a.txt".into(), false)));
        let key = ask("picked.key", Some(dir.path()));
        assert_eq!(key, Ok(("picked.key".into(), true)));
        for (path, root, why) in [
            ("app.key", Some(dir.path()), "a key or certificate"),
            (&*full("app.key"), None, "a key or certificate"),
            (&*full("picked.key"), None, "a key or certificate"),
            ("sub", Some(dir.path()), "is not a file"),
            (&*full("sub"), None, "is not a file"),
            ("../a.txt", Some(dir.path()), "not a file of the project"),
            ("a.txt", None, "not a full path"),
            ("gone.txt", Some(dir.path()), "not there any more"),
        ] {
            let said = ask(path, root).unwrap_err();
            assert!(said.contains(why), "{path}: {said}");
        }
    }

    #[test]
    fn what_did_not_work_is_told_first() {
        let said = Placed {
            placed: vec!["a".into()],
            replaced: vec![".env".into()],
            renamed: vec![("a.zip".into(), "a (2).zip".into())],
            stayed: vec!["b (changed there meanwhile)".into()],
        };
        assert_eq!(
            notes("Laptop", &said),
            [
                "The old .env of Laptop is in its Recycle Bin.",
                "Not put there: b (changed there meanwhile).",
                "a.zip is there as a (2).zip, as the name was taken.",
            ]
        );
    }
}
