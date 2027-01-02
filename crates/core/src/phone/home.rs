//! Home as every phone and the pushes see it, kept up to date from what the core broadcasts and
//! from the chats that are at work.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use feresa_phone_protocol::{Ask, AskState, Group, HomeSession, Mark, PlanProgress, Waits};
use feresa_protocol::{
    AlertKind, Item, ItemBody, ItemId, Project, ProjectId, RpcError, Session, SessionId,
    SessionPlace, SessionStatus, Thread, ThreadEvent, ThreadEventData, ThreadId, ThreadStatus,
    TodoStatus,
};
use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use futures_util::stream::FuturesUnordered;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use super::chat::place_of;
use super::pulls::{self, Checks};
use super::rows;
use super::{Client, GATHER, Heard};
use crate::events::OUTBOUND_QUEUE;
use crate::store::threads::UNDER_WAY;
use crate::store::{items, projects, sessions, threads};
use crate::threads::{Command, Watched as Snapshot};
use crate::{Core, project_icons};

/// `None` until it is first known, and while no phone is paired.
pub(crate) type Home = Option<Arc<Known>>;

#[derive(Default, PartialEq)]
pub(crate) struct Known {
    /// Every session on Home, in Home's order.
    pub sessions: Vec<HomeSession>,
    /// Chats at work that have not yet said what waits in them, so nothing here does either.
    pub unheard: BTreeSet<String>,
}

/// Where a stopped chat's last words are looked for.
const ENDING_TAIL: u32 = 30;
const RETRY: Duration = Duration::from_secs(1);
const RETRY_LAST: Duration = Duration::from_secs(60);

type Answer = (ThreadId, u64, Result<Snapshot, RpcError>);

pub(super) async fn keep(core: Arc<Core>, home: watch::Sender<Home>) {
    loop {
        match follow(&core, &home).await {
            Ok(()) => tracing::warn!("Home fell behind; reading it again"),
            Err(err) => tracing::error!("keeping Home for phones failed: {err:#}"),
        }
        tokio::time::sleep(RETRY).await;
    }
}

/// Returns once it has fallen behind and has to start over.
async fn follow(core: &Arc<Core>, home: &watch::Sender<Home>) -> anyhow::Result<()> {
    let (frames, mut queue) = mpsc::channel(OUTBOUND_QUEUE);
    let client = Client::open(core, frames);
    let (events, conn) = (core.events.clone(), client.conn.clone());
    let mut icons = core.icons.changes();
    // The database is held meanwhile, so no change falls between the reading and the listening.
    let mut model = core
        .store
        .call(move |db| {
            events.said_hello(&conn);
            Model::read(db)
        })
        .await?;
    let mut checks = core.phones.pulls.checks();
    model.checks.clone_from(&checks.borrow_and_update());
    let mut asked = FuturesUnordered::<BoxFuture<Answer>>::new();
    let mut again = FuturesUnordered::<BoxFuture<(ThreadId, u64)>>::new();
    let mut watches = 0;
    let mut watch = |model: &mut Model, id: ThreadId| -> BoxFuture<'static, _> {
        watches += 1;
        let watch = watches;
        let failures = model.watched.get(&id).map_or(0, |before| before.failures);
        let watched = Watched {
            watch,
            failures,
            ..Watched::default()
        };
        model.watched.insert(id.clone(), watched);
        let conn = client.conn.clone();
        let snapshot = core.threads.ask(core, &id, move |reply| Command::Watch {
            conn: conn.clone(),
            wanted: Arc::new(is_going_on),
            reply,
        });
        Box::pin(async move { (id, watch, snapshot.await) })
    };
    for id in model.at_work() {
        asked.push(watch(&mut model, id));
    }
    let patience = Instant::now() + core.config.phone_waits.first_home;
    let mut told = false;
    let mut due = Some(Instant::now());
    loop {
        tokio::select! {
            message = queue.recv() => {
                let Some(heard) = message.as_ref().and_then(Heard::parse) else { continue };
                if model.is_new_pull(&heard) {
                    core.phones.pulls.look_again();
                }
                let Some(changed) = model.hear(heard) else { continue };
                for id in changed {
                    let at_work = model.threads.get(&id).is_some_and(|thread| model.works(thread));
                    if at_work && !model.watched.contains_key(&id) {
                        asked.push(watch(&mut model, id));
                    } else if !at_work && model.watched.remove(&id).is_some() {
                        // A subscriber keeps a chat loaded.
                        let conn = client.conn.id();
                        core.threads.tell(&id, Command::Unsubscribe { conn });
                        core.phones.pulls.look_again();
                    }
                }
            }
            Ok(()) = checks.changed() => model.checks.clone_from(&checks.borrow_and_update()),
            Ok(()) = icons.changed() => model.icons.clone_from(&icons.borrow_and_update()),
            Some((id, watch, snapshot)) = asked.next(), if !asked.is_empty() => {
                let watched = model.watched.get_mut(&id).filter(|watched| watched.watch == watch);
                match (watched, snapshot) {
                    (Some(watched), Ok(snapshot)) => watched.read(snapshot),
                    (Some(watched), Err(err)) => {
                        tracing::warn!(thread = %id.0, "a chat cannot be watched for phones: {}", err.message);
                        let wait = RETRY_LAST.min(RETRY * (1 << watched.failures.min(6)));
                        watched.failures += 1;
                        again.push(Box::pin(async move {
                            tokio::time::sleep(wait).await;
                            (id, watch)
                        }));
                    }
                    (None, _) => {}
                }
            }
            Some((id, failed)) = again.next(), if !again.is_empty() => {
                if model.watched.get(&id).is_some_and(|watched| watched.watch == failed) {
                    asked.push(watch(&mut model, id));
                }
            }
            () = tokio::time::sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {
                due = None;
                if told || asked.is_empty() || Instant::now() >= patience {
                    told = true;
                    let known = model.home();
                    home.send_if_modified(|home| {
                        let changed = home.as_ref().is_none_or(|home| **home != known);
                        if changed {
                            *home = Some(Arc::new(known));
                        }
                        changed
                    });
                    continue;
                }
            }
            () = client.conn.stalled() => return Ok(()),
        }
        due.get_or_insert_with(|| Instant::now() + GATHER);
    }
}

struct Model {
    projects: HashMap<ProjectId, Project>,
    sessions: HashMap<SessionId, Session>,
    threads: HashMap<ThreadId, Thread>,
    watched: HashMap<ThreadId, Watched>,
    /// How chats that stopped ended, as far as it is known.
    endings: HashMap<ThreadId, String>,
    checks: Checks,
    icons: project_icons::Known,
}

/// What a chat at work asks and does, from its own events.
#[derive(Default)]
struct Watched {
    /// Which asking for its snapshot this is, so one asked for before is not taken for it.
    watch: u64,
    /// `None` until the chat has answered; its events are held until then.
    seq: Option<u64>,
    held: Vec<ThreadEventData>,
    /// How often in a row it could not be asked.
    failures: u32,
    waiting: Vec<Item>,
    doing: Vec<(ItemId, String)>,
    plan: Option<PlanProgress>,
    /// The step of its plan it is at, in its own words.
    step: Option<String>,
    /// The commands it waits for in the background, by name.
    waits_for: Vec<String>,
}

/// How far the main agent's list of steps is; one that is all done says nothing of what it does now.
fn progress(item: &Item) -> Option<Option<PlanProgress>> {
    let ItemBody::Todo { entries } = &item.body else {
        return None;
    };
    if item.parent_id.is_some() {
        return None;
    }
    let done = entries.iter().filter(|it| it.status == TodoStatus::Done);
    let (done, steps) = (done.count() as u32, entries.len() as u32);
    Some((done < steps).then_some(PlanProgress { done, steps }))
}

/// The step the main agent is at, when the item is its list of them.
fn step(item: &Item) -> Option<Option<String>> {
    let ItemBody::Todo { entries } = &item.body else {
        return None;
    };
    if item.parent_id.is_some() {
        return None;
    }
    let mut at = entries.iter();
    let at = at.find(|it| it.status == TodoStatus::InProgress);
    Some(at.and_then(|it| rows::step_line(&it.text)))
}

/// Whether it is a message of the owner's that the agent starts on.
fn is_begun_on(item: &Item) -> bool {
    let ItemBody::UserMessage { worked, .. } = &item.body else {
        return false;
    };
    worked.is_some_and(|worked| worked.ms == 0 && worked.since_ms.is_some())
}

fn doing(item: &Item) -> Option<String> {
    match item.parent_id {
        None => rows::doing(&item.body),
        Some(_) => None,
    }
}

fn is_going_on(item: &Item) -> bool {
    rows::ask_state(&item.body) == Some(AskState::Pending)
        || doing(item).is_some()
        || progress(item).is_some()
}

fn issues(session: &Session) -> Vec<u32> {
    let links = session.issue.iter().chain(&session.more_issues);
    links.map(|link| link.number).collect()
}

fn is_at_work(thread: &Thread) -> bool {
    UNDER_WAY.contains(&thread.status) || thread.background_agents > 0
}

impl Model {
    fn read(db: &rusqlite::Connection) -> anyhow::Result<Model> {
        let threads = threads::all(db)?;
        let mut endings = HashMap::new();
        for thread in &threads {
            let failed = thread.status == ThreadStatus::Failed;
            if (failed || thread.unread) && !is_at_work(thread) {
                let last = items::last(db, &thread.id, ENDING_TAIL)?;
                if let Some(ending) = rows::ending(&last, failed) {
                    endings.insert(thread.id.clone(), ending);
                }
            }
        }
        Ok(Model {
            projects: by(projects::list(db)?, |project| project.id.clone()),
            sessions: by(sessions::list(db, None)?, |session| session.id.clone()),
            threads: by(threads, |thread| thread.id.clone()),
            watched: HashMap::new(),
            endings,
            checks: Checks::new(),
            icons: projects::icons(db)?,
        })
    }

    fn at_work(&self) -> Vec<ThreadId> {
        let at_work = self.threads.values().filter(|thread| self.works(thread));
        at_work.map(|thread| thread.id.clone()).collect()
    }

    /// A chat whose session was locked in the middle of a turn keeps that turn's status, but
    /// nothing works on it here.
    fn works(&self, thread: &Thread) -> bool {
        let session = self.sessions.get(&thread.session_id);
        is_at_work(thread) && session.is_none_or(|session| session.place.is_here())
    }

    /// A pull request is linked some time after the turn that opened it has ended.
    fn is_new_pull(&self, heard: &Heard) -> bool {
        let Heard::Session(session) = heard else {
            return false;
        };
        let number = |session: &Session| session.pull.as_ref().map(|pull| pull.number);
        let known = self.sessions.get(&session.id).and_then(number);
        number(session).is_some_and(|number| known != Some(number))
    }

    /// `None` when nothing on Home can have changed; else the chats that may have begun or
    /// stopped working.
    fn hear(&mut self, heard: Heard) -> Option<Vec<ThreadId>> {
        match heard {
            Heard::Event(data) => {
                let watched = self.watched.get_mut(&data.thread_id)?;
                watched.hear(data).then(Vec::new)
            }
            Heard::Thread(thread) => {
                let id = thread.id.clone();
                self.threads.insert(id.clone(), thread);
                Some(vec![id])
            }
            Heard::Session(session) => {
                let of_it = |thread: &&Thread| thread.session_id == session.id;
                let threads = self.threads.values().filter(of_it);
                let threads = threads.map(|thread| thread.id.clone()).collect();
                self.sessions.insert(session.id.clone(), session);
                Some(threads)
            }
            Heard::Project(project) => {
                self.projects.insert(project.id.clone(), project);
                Some(Vec::new())
            }
            Heard::SessionGone(gone) => {
                self.sessions.remove(&gone.session_id);
                self.drop_strays();
                Some(Vec::new())
            }
            Heard::ProjectGone(gone) => {
                self.sessions
                    .retain(|_, session| session.project_id != gone.project_id);
                self.projects.remove(&gone.project_id);
                self.drop_strays();
                Some(Vec::new())
            }
            Heard::Alert(alert)
                if matches!(alert.kind, AlertKind::Finished | AlertKind::Failed) =>
            {
                self.endings.insert(alert.thread_id, alert.text);
                Some(Vec::new())
            }
            Heard::Draft(_) | Heard::Suggestion(_) | Heard::Alert(_) => None,
        }
    }

    fn drop_strays(&mut self) {
        let sessions = &self.sessions;
        self.threads
            .retain(|_, thread| sessions.contains_key(&thread.session_id));
        let threads = &self.threads;
        self.watched.retain(|id, _| threads.contains_key(id));
        self.endings.retain(|id, _| threads.contains_key(id));
    }

    fn home(&self) -> Known {
        let mut threads: HashMap<&SessionId, Vec<&Thread>> = HashMap::new();
        for thread in self.threads.values() {
            threads.entry(&thread.session_id).or_default().push(thread);
        }
        let mut home: Vec<HomeSession> = self
            .sessions
            .values()
            .filter_map(|session| self.session(session, threads.get(&session.id)?))
            .collect();
        home.sort_by_cached_key(|session| {
            let at = match session.asks.first() {
                Some(oldest) => oldest.at_ms,
                None => -session.at_ms,
            };
            (session.group, at, session.session_id.clone())
        });
        let unheard = self.watched.iter().filter(|(_, w)| w.seq.is_none());
        Known {
            sessions: home,
            unheard: unheard.map(|(id, _)| id.0.clone()).collect(),
        }
    }

    fn session(&self, session: &Session, threads: &[&Thread]) -> Option<HomeSession> {
        let project = self.projects.get(&session.project_id);
        let mut asks: Vec<Ask> = threads
            .iter()
            .filter_map(|thread| Some((thread, self.watched.get(&thread.id)?)))
            .flat_map(|(thread, watched)| {
                let place = place_of(thread, session, project);
                let asks = watched.waiting.iter();
                asks.filter_map(move |item| rows::ask(item, &place))
            })
            .collect();
        asks.sort_by(|a, b| (a.at_ms, &a.item_id).cmp(&(b.at_ms, &b.item_id)));

        let newest = |of: &dyn Fn(&Thread) -> bool| {
            let of = threads.iter().filter(|thread| of(thread));
            of.max_by_key(|thread| (thread.updated_ms, &thread.id))
                .copied()
        };
        let elsewhere = match &session.place {
            SessionPlace::Here => None,
            SessionPlace::Moving { device } => {
                let line = Some(format!("Moving to {device}"));
                Some((Group::Working, Mark::Running, line))
            }
            SessionPlace::Moved { .. } | SessionPlace::Arriving { .. } => {
                Some((Group::Quiet, Mark::Idle, None))
            }
        };
        let base = HomeSession {
            session_id: session.id.0.clone(),
            title: session.title.clone(),
            project: project
                .map(|project| project.name.clone())
                .unwrap_or_default(),
            icon: self.icons.get(&session.project_id).cloned(),
            at_ms: session.updated_ms,
            branch: session.branch.clone(),
            issues: issues(session),
            pull: pulls::mark(session, &self.checks),
            moved_to: match &session.place {
                SessionPlace::Moved { device, .. } => Some(device.clone()),
                _ => None,
            },
            epoch: Some(session.epoch),
            ..HomeSession::default()
        };
        if let Some((group, mark, line)) = elsewhere {
            if group == Group::Quiet && session.archived {
                return None;
            }
            return Some(HomeSession {
                thread_id: newest(&|_| true)?.id.0.clone(),
                group,
                mark,
                line,
                ..base
            });
        }
        let (status, thread) = match asks.first() {
            Some(ask) => {
                let asking = threads.iter().find(|thread| thread.id.0 == ask.thread_id);
                (SessionStatus::NeedsYou, *asking?)
            }
            None => {
                // One that waits with nothing left to answer is about to carry on.
                let status = sessions::derive_status(threads.iter().map(|thread| {
                    let waits = rows::mark(thread, &session.place) == Mark::NeedsYou;
                    let status = if waits {
                        ThreadStatus::Running
                    } else {
                        thread.status
                    };
                    (status, thread.background_agents)
                }));
                let in_a_turn = |thread: &Thread| UNDER_WAY.contains(&thread.status);
                let at_work = newest(&in_a_turn).or_else(|| newest(&is_at_work));
                (status, at_work.or_else(|| newest(&|_| true))?)
            }
        };
        let unread = threads.iter().any(|thread| thread.unread);
        let (group, mark) = match status {
            SessionStatus::NeedsYou => (Group::NeedsYou, Mark::NeedsYou),
            SessionStatus::Running => (Group::Working, Mark::Running),
            SessionStatus::Failed if unread => (Group::Unread, Mark::Failed),
            SessionStatus::Failed => (Group::Quiet, Mark::Failed),
            // Its merge is still to come.
            SessionStatus::Idle if session.waiting.is_some() && !session.archived => {
                (Group::Working, Mark::Running)
            }
            SessionStatus::Idle if unread => (Group::Unread, Mark::Finished),
            SessionStatus::Idle => (Group::Quiet, Mark::Idle),
        };
        if group == Group::Quiet && session.archived {
            return None;
        }
        let ending = |otherwise: &str| {
            let ending = self.endings.get(&thread.id).cloned();
            Some(ending.unwrap_or_else(|| otherwise.to_owned()))
        };
        let waits = session.waiting.as_ref().filter(|_| mark == Mark::Running);
        let line = match mark {
            Mark::Running if status == SessionStatus::Idle => {
                let what = waits.and_then(|waits| waits.what.as_ref());
                what.map(|what| format!("Waits for {what}"))
            }
            Mark::NeedsYou | Mark::Idle => None,
            Mark::Running => Some(self.doing(thread)),
            Mark::Failed => ending("Failed"),
            Mark::Finished => ending("Finished"),
        };
        Some(HomeSession {
            thread_id: thread.id.0.clone(),
            group,
            mark,
            line,
            asks,
            plan: match mark {
                Mark::Running => self.watched.get(&thread.id).and_then(|w| w.plan),
                _ => None,
            },
            waits: waits.map(|waits| Waits {
                what: waits.what.clone(),
                until_ms: waits.until_ms,
            }),
            safe_to_remove: session.safe_to_remove
                && !matches!(mark, Mark::Running | Mark::NeedsYou | Mark::Failed),
            ..base
        })
    }

    fn doing(&self, thread: &Thread) -> String {
        let watched = self.watched.get(&thread.id);
        // It says what the work is about, where each single tool comes and goes in a moment.
        if let Some(step) = watched.and_then(|w| w.step.clone()) {
            return step;
        }
        let latest = watched.and_then(|w| w.doing.last());
        let commands = watched.map_or(&[][..], |w| &w.waits_for);
        let agents = thread.background_agents - thread.background_commands;
        match (latest, thread.status, agents) {
            (Some((_, doing)), ..) => doing.clone(),
            (None, ThreadStatus::Starting, _) => "Starting".into(),
            (None, ThreadStatus::Resuming, _) => "Carrying on".into(),
            (None, ThreadStatus::Idle | ThreadStatus::Failed, 0) => {
                let named = commands.iter().rev().find_map(|name| rows::step_line(name));
                let wakes = thread
                    .waiting
                    .as_ref()
                    .is_some_and(|it| it.until_ms.is_some());
                let otherwise = if wakes { "Waits to go on" } else { "Working" };
                named.unwrap_or_else(|| otherwise.into())
            }
            (None, ThreadStatus::Idle | ThreadStatus::Failed, 1) => {
                "1 agent in the background".into()
            }
            (None, ThreadStatus::Idle | ThreadStatus::Failed, n) => {
                format!("{n} agents in the background")
            }
            _ => "Working".into(),
        }
    }
}

impl Watched {
    fn read(&mut self, snapshot: Snapshot) {
        self.failures = 0;
        for item in snapshot.items {
            self.take(item);
        }
        self.waits_for = snapshot.waits_for;
        if snapshot.old_steps {
            (self.plan, self.step) = (None, None);
        }
        self.seq = Some(snapshot.seq);
        for data in std::mem::take(&mut self.held) {
            self.hear(data);
        }
    }

    /// Whether anything Home shows may have changed.
    fn hear(&mut self, data: ThreadEventData) -> bool {
        let Some(seq) = self.seq else {
            self.held.push(data);
            return false;
        };
        if data.seq <= seq {
            return false;
        }
        self.seq = Some(data.seq);
        match data.event {
            // A list left at some step stays in the chat, but says nothing of a new message.
            ThreadEvent::Upsert { item } if is_begun_on(&item) => {
                let (plan, step) = (self.plan.take(), self.step.take());
                plan.is_some() || step.is_some()
            }
            ThreadEvent::Upsert { item } => self.take(item),
            ThreadEvent::Meta { meta } => {
                let names = meta.commands_waited_for().map(|task| task.name.clone());
                let before = std::mem::replace(&mut self.waits_for, names.collect());
                before != self.waits_for
            }
            _ => false,
        }
    }

    fn take(&mut self, item: Item) -> bool {
        let plan = progress(&item).unwrap_or(self.plan);
        let goes_on = std::mem::replace(&mut self.plan, plan) != plan;
        let other_step = step(&item).is_some_and(|step| {
            let was = std::mem::replace(&mut self.step, step);
            was != self.step
        });
        let id = item.id.clone();
        let doing = doing(&item).map(|doing| (id.clone(), doing));
        let waits = rows::ask_state(&item.body) == Some(AskState::Pending);
        let does_other = put(&mut self.doing, |(of, _)| *of == id, doing);
        let asks_other = put(&mut self.waiting, |it| it.id == id, waits.then_some(item));
        does_other || asks_other || goes_on || other_step
    }
}

/// Puts `new` in the place of the one that `is_it`, or at the end; `None` takes that one out.
/// Whether this changed anything.
fn put<T: PartialEq>(all: &mut Vec<T>, is_it: impl Fn(&T) -> bool, new: Option<T>) -> bool {
    match (all.iter().position(is_it), new) {
        (Some(at), Some(new)) => {
            let changed = all[at] != new;
            all[at] = new;
            changed
        }
        (Some(at), None) => {
            all.remove(at);
            true
        }
        (None, Some(new)) => {
            all.push(new);
            true
        }
        (None, None) => false,
    }
}

fn by<K: std::hash::Hash + Eq, T>(all: Vec<T>, key: impl Fn(&T) -> K) -> HashMap<K, T> {
    all.into_iter().map(|one| (key(&one), one)).collect()
}

/// The sessions of `now` that are not as `told` has them, and those that left.
pub(super) fn difference(
    told: &[HomeSession],
    now: &[HomeSession],
) -> (Vec<HomeSession>, Vec<String>) {
    let changed = now.iter().filter(|session| !told.contains(session));
    let left = told
        .iter()
        .map(|session| &session.session_id)
        .filter(|id| now.iter().all(|session| session.session_id != **id));
    (changed.cloned().collect(), left.cloned().collect())
}
