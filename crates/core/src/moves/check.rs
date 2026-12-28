//! What stands between a session and its move, looked at on both devices with nothing stopped.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use feresa_protocol::{
    Device, DeviceId, MissingProject, MoveCheck, Project, ProjectCheck, ProjectId, RpcError,
    RunningKind, RunningThing, Session, SessionId, SessionPlace, ThreadId,
};

use super::ignored;
use super::plan::Target;
use super::wire::{Answer, Ask, Check, Found, ProjectMarks};
use super::{conversations, work};
use crate::Core;
use crate::claude_home::HomeStatus;
use crate::claude_update::newer;
use crate::git;
use crate::router::{internal, not_found};
use crate::store::{new_id, projects, sessions, threads};
use crate::worktrees::path_key;

/// The first git with `--attr-source`.
const OLDEST_GIT: (u32, u32) = (2, 41);
/// Reading a long history, or every file's size, takes longer than most of what git does.
const LONG: Duration = Duration::from_secs(120);
/// The most commits told to the other device; beyond them a bundle only gets larger.
const MOST_TIPS: usize = 50_000;

/// What a check found, and what the packing then needs of it.
pub(super) struct Looked {
    pub session: Session,
    pub device: Device,
    pub problem: Option<String>,
    pub running: Vec<RunningThing>,
    pub shares_folder: Vec<String>,
    pub ready: Option<Ready>,
}

pub(super) struct Ready {
    pub found: Found,
    pub marks: ProjectMarks,
    pub home: HomeStatus,
    pub project_bytes: u64,
}

impl Looked {
    pub fn missing(&self) -> Option<MissingProject> {
        let ready = self.ready.as_ref()?;
        match &ready.found {
            Found::Here { .. } => None,
            Found::Missing { folder } => Some(MissingProject {
                bytes: ready.project_bytes,
                folder: folder.clone(),
            }),
        }
    }
}

pub(crate) async fn check(
    core: &Arc<Core>,
    session: &SessionId,
    to: &DeviceId,
    from_chat: Option<&ThreadId>,
) -> Result<MoveCheck, RpcError> {
    let looked = look(core, session, to, from_chat, None).await?;
    Ok(MoveCheck {
        missing_project: looked.missing(),
        problem: looked.problem,
        running: looked.running,
        shares_folder: looked.shares_folder,
    })
}

pub(super) async fn look(
    core: &Arc<Core>,
    session: &SessionId,
    to: &DeviceId,
    from_chat: Option<&ThreadId>,
    folder: Option<String>,
) -> Result<Looked, RpcError> {
    let session = core.session_here(session).await?;
    let paired = core.devices.list().devices;
    let device = paired
        .into_iter()
        .find(|it| it.id == *to)
        .ok_or_else(|| not_found("That device is not paired."))?;
    let shares_folder = sharing(core, &session).await.map_err(internal)?;
    let running = running(core, &session, from_chat).await.map_err(internal)?;
    let (problem, ready) = match ready(core, &session, &device, folder).await {
        Ok(ready) => (None, Some(ready)),
        Err(NotReady::Because(why)) => (Some(why), None),
        Err(NotReady::Broke(err)) => return Err(internal(err)),
    };
    Ok(Looked {
        shares_folder: shares_folder.into_iter().map(|it| it.title).collect(),
        session,
        device,
        problem,
        running,
        ready,
    })
}

pub(super) enum NotReady {
    /// In words for the owner.
    Because(String),
    Broke(anyhow::Error),
}

impl<E: Into<anyhow::Error>> From<E> for NotReady {
    fn from(err: E) -> NotReady {
        NotReady::Broke(err.into())
    }
}

fn because<T>(why: impl Into<String>) -> Result<T, NotReady> {
    Err(NotReady::Because(why.into()))
}

async fn ready(
    core: &Arc<Core>,
    session: &Session,
    device: &Device,
    folder: Option<String>,
) -> Result<Ready, NotReady> {
    let workdir = PathBuf::from(&session.workdir);
    let (home, id) = (can_send(core, device, &workdir).await?, session.id.clone());
    let project = session.project_id.clone();
    let (project, epoch) = core
        .store
        .call(move |db| {
            let (_, epoch) = sessions::place(db, &id)?.unwrap_or_default();
            Ok((projects::get(db, &project)?, epoch))
        })
        .await?;
    let Some(project) = project else {
        return because("This session's project is not in Feresa any more.");
    };
    let marks = marks(&project).await?;
    let project_bytes = history_bytes(Path::new(&project.path)).await?;
    let asked = Check {
        called: device.name.clone(),
        session_id: session.id.clone(),
        epoch,
        project: marks.clone(),
        folder,
        claude: home.version.clone(),
        work_bytes: work_bytes(core, session, &home).await?,
        project_bytes,
    };
    Ok(Ready {
        found: ask_there(core, device, asked).await?,
        marks,
        home,
        project_bytes,
    })
}

/// Whether a session of the project could start on the device, for one that is not made yet.
pub(crate) async fn check_project(
    core: &Arc<Core>,
    project: &ProjectId,
    to: &DeviceId,
) -> Result<ProjectCheck, RpcError> {
    let paired = core.devices.list().devices;
    let device = paired
        .into_iter()
        .find(|it| it.id == *to)
        .ok_or_else(|| not_found("That device is not paired."))?;
    let id = project.clone();
    let project = core
        .store
        .call(move |db| projects::get(db, &id))
        .await
        .map_err(internal)?
        .ok_or_else(|| not_found("That project is not in Feresa."))?;
    let looking = async {
        let folder = Path::new(&project.path);
        let home = can_send(core, &device, folder).await?;
        let project_bytes = history_bytes(folder).await?;
        let asked = Check {
            called: device.name.clone(),
            session_id: SessionId(new_id()),
            epoch: 0,
            project: marks(&project).await?,
            folder: None,
            claude: home.version,
            work_bytes: 0,
            project_bytes,
        };
        Ok(match ask_there(core, &device, asked).await? {
            Found::Here { .. } => None,
            Found::Missing { folder } => Some(MissingProject {
                bytes: project_bytes,
                folder,
            }),
        })
    };
    match looking.await {
        Ok(missing_project) => Ok(ProjectCheck {
            problem: None,
            missing_project,
        }),
        Err(NotReady::Because(why)) => Ok(ProjectCheck {
            problem: Some(why),
            missing_project: None,
        }),
        Err(NotReady::Broke(err)) => Err(internal(err)),
    }
}

/// What has to be right on this device before anything of `workdir` can go to the other.
async fn can_send(core: &Core, device: &Device, workdir: &Path) -> Result<HomeStatus, NotReady> {
    if !device.online {
        return because(format!("{} is off.", device.name));
    }
    if let Some(why) = work::refuse_reason(workdir).await? {
        return because(why);
    }
    if !git_is_new_enough().await {
        return because("Update Git on this device first.");
    }
    let home = match core.config.claude_home.status().await {
        Ok(home) => home,
        Err(err) => {
            tracing::warn!("cannot ask Claude Code about its conversations: {err:#}");
            return because("Claude Code does not answer on this device.");
        }
    };
    if home.projects_dir.as_os_str().is_empty() {
        return because("Claude Code is signed out on this device. Sign in, then move.");
    }
    Ok(home)
}

async fn ask_there(core: &Arc<Core>, device: &Device, asked: Check) -> Result<Found, NotReady> {
    let name = &device.name;
    match core.devices.ask(&device.id, Ask::Check(asked)).await {
        Ok(Answer::Checked(found)) => Ok(found),
        Ok(Answer::Refused(why)) => because(why),
        Ok(_) => because(format!("{name} gave an answer that makes no sense.")),
        Err(err) => {
            tracing::warn!("a check for a move got no answer: {err}");
            because(format!("{name} did not answer."))
        }
    }
}

/// What works in the session or in its folder. The turn of `except`, the chat that asks, is left
/// out.
pub(super) async fn running(
    core: &Arc<Core>,
    session: &Session,
    except: Option<&ThreadId>,
) -> anyhow::Result<Vec<RunningThing>> {
    let mut running = core.threads.running(core, &session.id, except).await?;
    let (busy, id) = (core.clone(), session.id.clone());
    let busy = tokio::task::spawn_blocking(move || busy.terminals.busy(&id)).await?;
    running.extend(busy.into_iter().map(|terminal| RunningThing {
        kind: RunningKind::Terminal,
        name: terminal.title,
        can_wait: false,
        can_stop: true,
        started_ms: None,
    }));
    for other in sharing(core, session).await? {
        let at_work = core.threads.running(core, &other.id, None).await?;
        let mut writing = at_work.iter().filter(|thing| {
            use RunningKind::{BackgroundAgent, Chat, Question};
            matches!(thing.kind, Chat | Question | BackgroundAgent)
        });
        let Some(first) = writing.next() else {
            continue;
        };
        running.push(RunningThing {
            kind: RunningKind::OtherSession,
            name: other.title,
            can_wait: first.can_wait && writing.all(|thing| thing.can_wait),
            can_stop: false,
            started_ms: None,
        });
    }
    Ok(running)
}

/// The other sessions that work in the same folder.
pub(super) async fn sharing(core: &Core, session: &Session) -> anyhow::Result<Vec<Session>> {
    let (id, folder) = (session.id.clone(), path_key(Path::new(&session.workdir)));
    core.store
        .call(move |db| {
            let mut all = sessions::list(db, None)?;
            all.retain(|it| {
                it.id != id
                    && !it.archived
                    && it.place.is_here()
                    && path_key(Path::new(&it.workdir)) == folder
            });
            Ok(all)
        })
        .await
}

async fn git_is_new_enough() -> bool {
    let said = git::output(&std::env::temp_dir(), &["--version"]).await;
    said.is_ok_and(|said| {
        version_of(&String::from_utf8_lossy(&said.stdout)).is_some_and(|it| it >= OLDEST_GIT)
    })
}

/// Of `git version 2.45.1.windows.1`.
fn version_of(said: &str) -> Option<(u32, u32)> {
    let mut numbers = said.split_whitespace().nth(2)?.split('.');
    Some((numbers.next()?.parse().ok()?, numbers.next()?.parse().ok()?))
}

pub(crate) async fn marks(project: &Project) -> anyhow::Result<ProjectMarks> {
    let folder = Path::new(&project.path);
    Ok(ProjectMarks {
        name: project.name.clone(),
        path: project.path.clone(),
        github: git::github_origin(folder).await,
        roots: roots(folder).await?,
    })
}

async fn roots(repo: &Path) -> anyhow::Result<Vec<String>> {
    let args = ["rev-list", "--max-parents=0", "HEAD"];
    let said = git::output_within(repo, &args, LONG).await?;
    git::succeeded(repo, &args, said.status, &said.stderr)?;
    let said = String::from_utf8_lossy(&said.stdout);
    Ok(said.lines().map(str::to_owned).collect())
}

/// What the project's commits take on the disk.
pub(crate) async fn history_bytes(repo: &Path) -> anyhow::Result<u64> {
    let said = git::run(repo, &["count-objects", "-v"]).await?;
    let kilobytes: u64 = String::from_utf8_lossy(&said)
        .lines()
        .filter_map(|line| line.split_once(": "))
        .filter(|(what, _)| matches!(*what, "size" | "size-pack"))
        .filter_map(|(_, size)| size.trim().parse::<u64>().ok())
        .sum();
    Ok(kilobytes * 1024)
}

/// What the session's files take: those of its folder that go along, and its conversations.
async fn work_bytes(core: &Core, session: &Session, home: &HomeStatus) -> anyhow::Result<u64> {
    let folder = PathBuf::from(&session.workdir);
    let args = ["ls-files", "-z", "-c", "-o", "--exclude-standard"];
    let said = git::output_within(&folder, &args, LONG).await?;
    git::succeeded(&folder, &args, said.status, &said.stderr)?;
    let mut ignored = ignored::pick(&folder).await?.files;
    let id = session.id.clone();
    let chats = core
        .store
        .call(move |db| threads::list(db, &id))
        .await?
        .into_iter()
        .filter_map(|thread| thread.agent_session_id);
    let (chats, projects_dir): (Vec<_>, _) = (chats.collect(), home.projects_dir.clone());
    let sum = tokio::task::spawn_blocking(move || {
        let listed = String::from_utf8_lossy(&said.stdout);
        let listed: HashSet<_> = listed.split('\0').filter(|path| !path.is_empty()).collect();
        ignored.extend(listed.into_iter().map(PathBuf::from));
        let files = ignored.into_iter().map(|path| folder.join(path));
        let found = chats
            .iter()
            .filter_map(|id| conversations::find(&projects_dir, id))
            .map(|found| found.transcript);
        files
            .chain(found)
            .filter_map(|file| file.symlink_metadata().ok())
            .map(|about| about.len())
            .sum()
    });
    Ok(sum.await?)
}

/// Whether the session of another device could come here. The error is a sentence for its owner
/// over there.
pub(super) async fn answer(core: &Arc<Core>, check: Check) -> Answer {
    let you = check.called.clone();
    match could_come(core, check).await {
        Ok(found) => Answer::Checked(found),
        Err(why) => Answer::Refused(in_words(&you, why)),
    }
}

fn in_words(you: &str, why: NotReady) -> String {
    match why {
        NotReady::Because(why) => why,
        NotReady::Broke(err) => {
            tracing::error!("cannot tell whether something could come here: {err:#}");
            format!("Something went wrong in Feresa on {you}.")
        }
    }
}

async fn could_come(core: &Arc<Core>, check: Check) -> Result<Found, NotReady> {
    let you = &check.called;
    if !git_is_new_enough().await {
        return because(format!("Update Git on {you} first."));
    }
    let home = match core.config.claude_home.status().await {
        Ok(home) => home,
        Err(err) => {
            tracing::warn!("cannot ask Claude Code whether it is signed in: {err:#}");
            return because(format!("Claude Code does not answer on {you}."));
        }
    };
    if !home.signed_in {
        return because(format!(
            "Claude Code is signed out on {you}. Sign in there, then move."
        ));
    }
    if newer(&check.claude, &home.version) {
        return because(format!(
            "Claude Code on {you} is older than on this device. Update it there first."
        ));
    }
    let target = place_for(
        core,
        you,
        &check.session_id,
        check.epoch,
        &check.project,
        check.folder.as_deref(),
    )
    .await?;
    // Once as it arrives and once where it lands.
    let mut needed = check.work_bytes.saturating_mul(2);
    if let Target::New { .. } = target {
        needed = needed.saturating_add(check.project_bytes.saturating_mul(2));
    }
    has_room(core, you, target.repo(), needed, "the move needs").await?;
    Ok(match target {
        Target::Here { path, .. } => {
            let mut tips = work::tips(&path).await?;
            tips.truncate(MOST_TIPS);
            Found::Here { tips }
        }
        Target::New { folder } => Found::Missing {
            folder: folder.to_string_lossy().into_owned(),
        },
    })
}

/// Refuses what does not fit on the drive the parts arrive on, nor on the one they land on.
pub(super) async fn has_room(
    core: &Core,
    you: &str,
    landing: &Path,
    needed: u64,
    what_needs: &str,
) -> Result<(), NotReady> {
    let free_space = core.config.free_space;
    let folders = [core.config.data_dir.clone(), landing.to_owned()];
    let free = tokio::task::spawn_blocking(move || {
        let free = |folder: &PathBuf| {
            let there = folder.ancestors().find(|it| it.exists());
            free_space(there.unwrap_or(folder))
        };
        let [arrives, lands] = [free(&folders[0])?, free(&folders[1])?];
        io::Result::Ok(arrives.min(lands))
    })
    .await??;
    if free < needed {
        return because(format!(
            "There is not enough room on {you}: {what_needs} {}, and {} are free.",
            size(needed),
            size(free)
        ));
    }
    Ok(())
}

/// `has_room` for files. The error is a sentence for the owner of the device they come from.
pub(crate) async fn room_for(
    core: &Core,
    you: &str,
    landing: &Path,
    needed: u64,
) -> Result<(), String> {
    let room = has_room(core, you, landing, needed, "the files need").await;
    room.map_err(|why| in_words(you, why))
}

fn size(bytes: u64) -> String {
    const GB: u64 = 1_000_000_000;
    if bytes >= GB {
        return format!("{:.1} GB", bytes as f64 / GB as f64);
    }
    format!("{} MB", bytes.div_ceil(1_000_000))
}

/// Which project here the session belongs to, or the folder its project would go into. Refuses a
/// session that cannot come here at all.
pub(super) async fn place_for(
    core: &Core,
    you: &str,
    session: &SessionId,
    epoch: u64,
    marks: &ProjectMarks,
    folder: Option<&str>,
) -> Result<Target, NotReady> {
    let id = session.clone();
    let (place, older, all) = core
        .store
        .call(move |db| {
            Ok((
                sessions::place(db, &id)?,
                sessions::get(db, &id)?,
                projects::list(db)?,
            ))
        })
        .await?;
    match place {
        None => {}
        Some((SessionPlace::Here, _)) => {
            return because(format!("This session runs on {you} already."));
        }
        Some((SessionPlace::Moving { .. } | SessionPlace::Arriving { .. }, _)) => {
            return because(format!("This session is still moving on {you}."));
        }
        Some((SessionPlace::Moved { .. }, known)) if known > epoch => {
            return because(format!("{you} knows a newer copy of this session."));
        }
        Some((SessionPlace::Moved { .. }, _)) => {}
    }
    let here = |project: &Project| Target::Here {
        id: project.id.clone(),
        path: PathBuf::from(&project.path),
    };
    let last = older.and_then(|older| all.iter().find(|it| it.id == older.project_id));
    if let Some(project) = last.filter(|it| is_usable(it)) {
        return Ok(here(project));
    }
    match alike(&all, marks, folder).await {
        Alike::One(project) => return Ok(here(project)),
        Alike::None => {}
        Alike::More(folders) => {
            return because(format!(
                "{you} has this project in more than one folder: {folders}. Ask Claude to move the session and name the folder to use."
            ));
        }
    }
    let (path, name, data_dir) = (
        marks.path.clone(),
        marks.name.clone(),
        core.config.data_dir.clone(),
    );
    let folder = folder.map(str::to_owned);
    let you = you.to_owned();
    let chosen = tokio::task::spawn_blocking(move || match folder {
        Some(folder) => usable_folder(&you, Path::new(&folder), &data_dir),
        None => Ok(suggested(Path::new(&path), &name)),
    })
    .await?;
    match chosen {
        Ok(folder) => Ok(Target::New { folder }),
        Err(why) => because(why),
    }
}

fn is_usable(project: &Project) -> bool {
    git::is_repo(Path::new(&project.path))
}

enum Alike<'a> {
    None,
    One(&'a Project),
    /// Their folders.
    More(String),
}

/// The project here that is the one of another device. Of several it is the one in `folder`, or
/// else the one in the same folder as there.
async fn alike<'a>(all: &'a [Project], marks: &ProjectMarks, folder: Option<&str>) -> Alike<'a> {
    let mut same = Vec::new();
    for project in all.iter().filter(|it| is_usable(it)) {
        if is_same(project, marks).await {
            same.push(project);
        }
    }
    if let [one] = same[..] {
        return Alike::One(one);
    }
    let named = |path: &str| {
        let key = path_key(Path::new(path));
        let is_named = |project: &&&Project| path_key(Path::new(&project.path)) == key;
        same.iter().find(is_named).copied()
    };
    if let Some(project) = folder.and_then(named).or_else(|| named(&marks.path)) {
        return Alike::One(project);
    }
    if same.is_empty() {
        return Alike::None;
    }
    let folders: Vec<_> = same.iter().map(|it| it.path.as_str()).collect();
    Alike::More(folders.join(", "))
}

/// The project here that is the one of another device. The error is a sentence for its owner.
pub(crate) async fn project_like(
    core: &Core,
    you: &str,
    marks: &ProjectMarks,
) -> Result<Project, String> {
    let found = find_project(core, you, marks).await?;
    found.ok_or_else(|| format!("{you} does not have this project."))
}

/// `project_like`, with `None` when there is no such project here.
pub(crate) async fn find_project(
    core: &Core,
    you: &str,
    marks: &ProjectMarks,
) -> Result<Option<Project>, String> {
    let all = core.store.call(|db| projects::list(db)).await;
    let all = all.map_err(|err| in_words(you, NotReady::Broke(err)))?;
    match alike(&all, marks, None).await {
        Alike::One(project) => Ok(Some(project.clone())),
        Alike::None => Ok(None),
        Alike::More(folders) => Err(format!(
            "{you} has this project in more than one folder: {folders}."
        )),
    }
}

/// The same repository on GitHub, or when one of them is not on it, the same beginning.
async fn is_same(project: &Project, marks: &ProjectMarks) -> bool {
    let folder = Path::new(&project.path);
    let same = |one: &str, other: &str| one.eq_ignore_ascii_case(other);
    match (git::github_origin(folder).await, &marks.github) {
        (Some(here), Some(there)) => {
            same(&here.owner, &there.owner) && same(&here.repo, &there.repo)
        }
        _ => match roots(folder).await {
            Ok(roots) => roots.iter().any(|root| marks.roots.contains(root)),
            Err(err) => {
                tracing::warn!("cannot read where a project's history starts: {err:#}");
                false
            }
        },
    }
}

/// Where a project of another device that is not here would go.
pub(crate) async fn suggested_folder(marks: &ProjectMarks) -> anyhow::Result<PathBuf> {
    let (path, name) = (marks.path.clone(), marks.name.clone());
    let looking = move || suggested(Path::new(&path), &name);
    Ok(tokio::task::spawn_blocking(looking).await?)
}

/// The folder a new project is to go into. The error is a sentence for the owner of the device it
/// comes from.
pub(crate) async fn usable_new_folder(
    core: &Core,
    you: &str,
    folder: &str,
) -> Result<PathBuf, String> {
    let (folder, data_dir) = (PathBuf::from(folder), core.config.data_dir.clone());
    let called = you.to_owned();
    let looking = move || usable_folder(&called, &folder, &data_dir);
    let looked = tokio::task::spawn_blocking(looking).await;
    looked.unwrap_or_else(|err| Err(in_words(you, err.into())))
}

fn has_drive(folder: &Path) -> bool {
    folder.is_absolute() && folder.ancestors().last().is_some_and(Path::exists)
}

fn is_free(folder: &Path) -> bool {
    match std::fs::read_dir(folder) {
        Ok(mut inside) => inside.next().is_none(),
        Err(err) => err.kind() == io::ErrorKind::NotFound,
    }
}

fn suggested(same: &Path, name: &str) -> PathBuf {
    if has_drive(same) && is_free(same) {
        return same.to_owned();
    }
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
    let root = home.unwrap_or_else(std::env::temp_dir).join("Feresa");
    // A project's name is that of its folder on the other device.
    let name = name.replace(['/', '\\', ':'], "-");
    (1..)
        .map(|n| match n {
            1 => root.join(&name),
            n => root.join(format!("{name}-{n}")),
        })
        .find(|folder| is_free(folder))
        .expect("the numbered names never run out")
}

fn usable_folder(you: &str, folder: &Path, data_dir: &Path) -> Result<PathBuf, String> {
    let shown = folder.display();
    if !folder.is_absolute() {
        return Err(format!(
            "Give the full path of a folder on {you}, not {shown}."
        ));
    }
    if !has_drive(folder) {
        return Err(format!("{you} has no drive for {shown}."));
    }
    let folder: PathBuf = folder.components().collect();
    if folder.file_name().is_none() || folder.starts_with(data_dir) {
        return Err(format!("The project cannot go into {shown} on {you}."));
    }
    if !is_free(&folder) {
        return Err(format!(
            "{shown} on {you} is already there and is not empty."
        ));
    }
    Ok(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_of_git_is_read() {
        assert_eq!(version_of("git version 2.45.1.windows.1\n"), Some((2, 45)));
        assert_eq!(version_of("git version 2.9\n"), Some((2, 9)));
        assert_eq!(version_of("no git here"), None);
        assert!((2, 9) < OLDEST_GIT && (2, 41) >= OLDEST_GIT && (3, 0) >= OLDEST_GIT);
    }

    #[test]
    fn a_folder_that_is_in_use_is_not_suggested() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("app");
        assert_eq!(suggested(&folder, "app"), folder);
        std::fs::create_dir(&folder).unwrap();
        assert_eq!(suggested(&folder, "app"), folder);
        std::fs::write(folder.join("a.txt"), "mine").unwrap();
        assert_ne!(suggested(&folder, "app"), folder);

        let data = dir.path().join("data");
        let refused = |folder: &Path| usable_folder("Laptop", folder, &data).unwrap_err();
        assert!(refused(&folder).ends_with("is already there and is not empty."));
        assert!(refused(Path::new("app")).starts_with("Give the full path"));
        assert!(refused(&data.join("app")).starts_with("The project cannot go"));
        let free = dir.path().join("free");
        assert_eq!(usable_folder("Laptop", &free, &data), Ok(free));
    }
}
