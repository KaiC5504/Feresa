//! The side that has the files.

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use feresa_link::Stream;
use feresa_protocol::{
    Device, DeviceId, DeviceSendFilesParams, FileToSend, FilesGoTo, FilesSent, FilesSentState,
    ProjectId, RpcError,
};
use tokio::sync::Notify;
use tokio::time::sleep;

use super::take::is_inside;
use super::{Batch, Coming, Goal, MOST, Place, Placed, Sum, are_same, lock, no_answer};
use crate::devices::{Unreachable, note};
use crate::moves::wire::{self, Answer, NotSent, Opening, Reply, STANDSTILL, one_line};
use crate::moves::{Hashes, link_on_the_way, marks, never_sent};
use crate::router::{bad_request, blocking, conflict, internal, not_found};
use crate::store::{now_ms, projects};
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

pub(super) struct Ready {
    pub(super) batch: Batch,
    pub(super) sources: Vec<Source>,
    /// The name of where they go.
    pub(super) to: String,
    pub(super) project: Option<ProjectId>,
}

impl Ready {
    pub(super) fn about_to_go(&self) -> FilesSentState {
        let total = self.batch.files.iter().map(|it| it.bytes).sum();
        FilesSentState::Sending { sent: 0, total }
    }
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
    let device = core.devices.paired(&params.device_id)?;
    if !device.online {
        return Err(conflict(format!("{} is off.", device.name)));
    }
    let ready = ready(core, &device, params).await?;
    let way = OnItsWay::begin(core, &device)?;
    let shown = FilesSent {
        count: ready.sources.len() as u32,
        to: ready.to.clone(),
        whole_project: false,
        state: ready.about_to_go(),
    };
    show(core, &device.id, shown.clone()).await;
    let sending = core.clone();
    core.devices.state().mind(async move {
        let core = &sending;
        let _counted = core.devices.files.count();
        let _awake = awake::ask("Feresa is sending files to another of your devices.");
        let state = match go(core, &device, &ready, &shown, &way).await {
            Ok((said, hashes)) => {
                if let Some(project) = ready.project {
                    let same = said.placed.iter();
                    let same = same.filter_map(|path| hashes.get_key_value(path));
                    let same = same.map(|(path, hash)| (path.clone(), hash.clone()));
                    keep_same(core, &device.id, project, same.collect()).await;
                }
                FilesSentState::Done {
                    ended_ms: now_ms(),
                    placed: said.placed.len() as u32,
                    notes: notes(&device.name, &said),
                }
            }
            Err(End::Stopped) => FilesSentState::Stopped,
            Err(End::Failed(why)) => FilesSentState::Failed { why },
        };
        // Before the owner hears that it is over, so the next batch can start at once.
        drop(way);
        show(core, &device.id, FilesSent { state, ..shown }).await;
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
    core: Arc<Core>,
    to: DeviceId,
    pub(super) stopped: Arc<Notify>,
}

impl OnItsWay {
    pub(super) fn begin(core: &Arc<Core>, to: &Device) -> Result<OnItsWay, RpcError> {
        let mut leaving = lock(&core.devices.files.leaving);
        if leaving.contains_key(&to.id) {
            let why = format!("Files are on their way to {} already.", to.name);
            return Err(conflict(why));
        }
        let new = Leaving::default();
        let stopped = new.wake.clone();
        leaving.insert(to.id.clone(), new);
        Ok(OnItsWay {
            core: core.clone(),
            to: to.id.clone(),
            stopped,
        })
    }

    /// From here on nothing stops it; `false` when it was stopped before.
    fn place(&self) -> bool {
        let mut leaving = lock(&self.core.devices.files.leaving);
        let Some(way) = leaving.get_mut(&self.to) else {
            return false;
        };
        way.placing = !way.stopping;
        way.placing
    }
}

impl Drop for OnItsWay {
    fn drop(&mut self) {
        lock(&self.core.devices.files.leaving).remove(&self.to);
    }
}

pub(super) async fn show(core: &Arc<Core>, to: &DeviceId, files: FilesSent) {
    let to = to.clone();
    note(core, move |_, state| {
        if state.paired.iter().any(|it| it.id == to) {
            state.files.insert(to, files);
        }
        Ok(())
    })
    .await;
}

async fn keep_same(core: &Arc<Core>, to: &DeviceId, project: ProjectId, same: Hashes) {
    let to = to.clone();
    let kept = core.store.call(move |db| are_same(db, &to, &project, same));
    if let Err(err) = kept.await {
        tracing::error!("cannot note which files are the same: {err:#}");
    }
}

async fn ready(
    core: &Arc<Core>,
    device: &Device,
    params: DeviceSendFilesParams,
) -> Result<Ready, RpcError> {
    let DeviceSendFilesParams { to, files, .. } = params;
    if files.is_empty() {
        return Err(bad_request("Pick a file to send."));
    }
    if files.len() > MOST {
        return Err(bad_request(format!(
            "That is {} files, and {MOST} can go at once.",
            files.len()
        )));
    }
    let (goal, to, root, project) = match to {
        FilesGoTo::Project { project_id } => {
            let id = project_id.clone();
            let project = core.store.call(move |db| projects::get(db, &id)).await;
            let project = project
                .map_err(internal)?
                .ok_or_else(|| not_found("That project is not in Feresa any more."))?;
            let marks = marks(&project).await.map_err(internal)?;
            let root = PathBuf::from(project.path);
            (
                Goal::Project(marks),
                project.name,
                Some(root),
                Some(project_id),
            )
        }
        FilesGoTo::Folder { path } => {
            let named = path.rsplit(['/', '\\']).find(|part| !part.is_empty());
            let name = named.unwrap_or(&path).to_owned();
            (Goal::Folder(path), name, None, None)
        }
    };
    let looking = move || {
        let looked = files.into_iter().map(|file| look(file, root.as_deref()));
        looked.collect::<Result<Vec<_>, String>>()
    };
    let looked = blocking(looking).await?.map_err(bad_request)?;
    let (files, sources) = looked.into_iter().unzip();
    Ok(Ready {
        batch: Batch {
            called: device.name.clone(),
            to: goal,
            files,
        },
        sources,
        to,
        project,
    })
}

/// A file by its full path. The error is a sentence for the owner.
pub(crate) fn look_at(path: &str) -> Result<Coming, String> {
    let file = FileToSend {
        path: path.to_owned(),
        replaces: None,
    };
    look(file, None).map(|(coming, _)| coming)
}

/// `root` is the project's folder. The error is a sentence for the owner.
fn look(asked: FileToSend, root: Option<&Path>) -> Result<(Coming, Source), String> {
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
    if let Some(what) = never_sent(&file) {
        return Err(format!("{path} is {what}, which is never sent."));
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
    let modified = about.modified().ok();
    let since = modified.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    let coming = Coming {
        path,
        bytes: about.len(),
        modified_ms: since.and_then(|it| it.as_millis().try_into().ok()),
        replaces,
    };
    Ok((coming, Source { file, modified }))
}

/// What the other device made of them, and the hashes of what was sent.
pub(super) async fn go(
    core: &Arc<Core>,
    device: &Device,
    ready: &Ready,
    shown: &FilesSent,
    way: &OnItsWay,
) -> Result<(Placed, Hashes), End> {
    let (mut stream, hashes) = tokio::select! {
        sent = send_all(core, device, ready, shown) => sent?,
        () = way.stopped.notified() => return Err(End::Stopped),
    };
    if !way.place() {
        return Err(End::Stopped);
    }
    let placing = FilesSent {
        state: FilesSentState::Placing,
        ..shown.clone()
    };
    show(core, &device.id, placing).await;
    let placed = async {
        wire::write(&mut stream, &Place {}).await?;
        answer(core, device, &mut stream).await
    };
    match placed.await {
        Ok(Reply::Answer(Answer::Placed(placed))) => Ok((placed, hashes)),
        Ok(Reply::Answer(Answer::Refused(why))) => failed(why),
        Ok(_) => failed(format!(
            "{} gave an answer that makes no sense.",
            device.name
        )),
        Err(err) => {
            tracing::warn!("a device did not say whether it has put files in place: {err}");
            let name = &device.name;
            failed(if shown.whole_project {
                format!("{name} stopped answering while it set the project up, so it may be there.")
            } else {
                format!(
                    "{name} stopped answering while it put them in place, so some may be there."
                )
            })
        }
    }
}

/// The next thing the device says that is not that it is still working.
async fn answer(core: &Core, device: &Device, stream: &mut Stream) -> io::Result<Reply> {
    loop {
        match core.devices.reply(stream, &device.id, STANDSTILL).await? {
            Reply::Working => {}
            reply => return Ok(reply),
        }
    }
}

/// Returns once the device has all of them, with none of them in place.
async fn send_all(
    core: &Arc<Core>,
    device: &Device,
    ready: &Ready,
    shown: &FilesSent,
) -> Result<(Stream, Hashes), End> {
    let gone = |err: io::Error| {
        tracing::warn!("files did not reach another device: {err}");
        End::Failed(format!("{} stopped answering.", device.name))
    };
    let opening = Opening::Files(Box::new(ready.batch.clone()));
    let mut stream = core
        .devices
        .open(&device.id, &opening)
        .await
        .map_err(gone)?;
    let ready_there = answer(core, device, &mut stream).await;
    let ready_there = ready_there.map_err(|err| match shown.whole_project {
        true => End::Failed(no_answer(&device.name, &Unreachable(err))),
        false => gone(err),
    });
    match ready_there? {
        Reply::Answer(Answer::SendThem) => {}
        Reply::Answer(Answer::Refused(why)) => return failed(why),
        _ => {
            return failed(format!(
                "{} gave an answer that makes no sense.",
                device.name
            ));
        }
    }

    let total = ready.batch.files.iter().map(|it| it.bytes).sum();
    let sent = AtomicU64::new(0);
    let telling = async {
        loop {
            sleep(TOLD_EVERY).await;
            let sent = sent.load(Ordering::Relaxed);
            let state = FilesSentState::Sending { sent, total };
            show(
                core,
                &device.id,
                FilesSent {
                    state,
                    ..shown.clone()
                },
            )
            .await;
        }
    };
    let sending = async {
        let mut hashes = Hashes::new();
        let mut before = 0;
        for (coming, source) in ready.batch.files.iter().zip(&ready.sources) {
            let progress = |bytes| sent.store(before + bytes, Ordering::Relaxed);
            let one = send_one(&mut stream, coming, source, progress).await;
            let hash = match one {
                Ok(hash) => hash,
                Err(NotSent::Unread(err)) if err.kind() == ErrorKind::InvalidData => {
                    let path = &coming.path;
                    return failed(format!(
                        "{path} changed while it was being sent. Try again."
                    ));
                }
                Err(NotSent::Unread(err)) => {
                    tracing::warn!("cannot read a file to send: {err}");
                    return failed(format!("{} could not be read.", coming.path));
                }
                // One that gives up says why before it stops reading.
                Err(NotSent::Stopped(err)) => match answer(core, device, &mut stream).await {
                    Ok(Reply::Answer(Answer::Refused(why))) => return failed(why),
                    _ => return Err(gone(err)),
                },
            };
            hashes.insert(coming.path.clone(), hash);
            before += coming.bytes;
        }
        match answer(core, device, &mut stream).await.map_err(gone)? {
            Reply::Received => Ok(hashes),
            Reply::Answer(Answer::Refused(why)) => failed(why),
            _ => failed(format!(
                "{} gave an answer that makes no sense.",
                device.name
            )),
        }
    };
    let hashes = tokio::select! {
        done = sending => done?,
        () = telling => unreachable!("it goes on until all is sent"),
    };
    Ok((stream, hashes))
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
        for name in ["a.txt", "app.key"] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let ask = |path: &str, root| {
            let file = FileToSend {
                path: path.into(),
                replaces: None,
            };
            look(file, root).map(|(coming, _)| (coming.path, coming.bytes))
        };
        let full = |name: &str| dir.path().join(name).to_str().unwrap().to_owned();
        assert_eq!(ask("a.txt", Some(dir.path())), Ok(("a.txt".into(), 1)));
        assert_eq!(ask(&full("a.txt"), None), Ok(("a.txt".into(), 1)));
        for (path, root, why) in [
            ("app.key", Some(dir.path()), "a key or certificate"),
            (&*full("app.key"), None, "a key or certificate"),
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
