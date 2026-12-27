//! What the sessions' Claudes have running: each command with everything it started, followed from
//! its start, and ended only with proof. The owner's list and Claude's two tools read the same.
//!
//! A program that leaves its chat's job, such as a service or an app Windows opens for it, is not
//! seen, and whoever shows the list says so.

mod apps;
mod behind;
mod follow;
mod mac;
mod port;
mod quick;
mod words;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use feresa_agents::driver::HookAsk;
use feresa_protocol::{
    AppProgram, ChatPrograms, OnPrograms, ProgramId, ProgramStopped, Programs as Listed, RpcError,
    SessionId, Thread, ThreadId,
};
use serde_json::Value;

use crate::Core;
use crate::commands::Shell;
use crate::events::{Conn, ConnId};
use crate::live::Owner;
use crate::load::{Family, Lent};
use crate::router::{conflict, internal, not_found, unavailable};
use crate::runs::By;
use crate::store::threads;
pub(crate) use apps::app_of;
pub(crate) use follow::{Earlier, Follower, MAC, OnEnd, Ran};
pub(crate) use quick::Quick;
pub(crate) use words::past_ssh_to;

/// Tells the window what of the chats' commands it has a part in.
pub(crate) async fn keep_telling(core: Arc<Core>) {
    tokio::join!(
        mac::keep_telling(core.clone()),
        apps::keep_telling(core.clone())
    );
}

#[derive(Default)]
pub(crate) struct Programs {
    chats: Mutex<HashMap<ThreadId, Chat>>,
    watchers: Mutex<HashMap<ConnId, Watcher>>,
}

struct Chat {
    session: SessionId,
    /// `None` when its agent runs and cannot be followed.
    follower: Option<Arc<Follower>>,
}

struct Watcher {
    conn: Conn,
    chat: ThreadId,
    sent: Option<ChatPrograms>,
    /// The list is brought up to date with each reading of the load.
    _read: Lent,
}

impl Programs {
    /// The chat's agent runs as this process from now on.
    /// `earlier` are the commands it has running already.
    pub fn follow(
        &self,
        chat: &ThreadId,
        session: &SessionId,
        agent: u32,
        folder: &str,
        earlier: &[Earlier],
        on_end: OnEnd,
    ) {
        let follower = Follower::of(agent, folder, earlier, Some(on_end));
        if follower.is_none() {
            tracing::warn!(thread = %chat.0, "the programs of a chat cannot be followed");
        }
        let mut chats = self.chats();
        chats.retain(|_, chat| {
            let ended = |it: &Arc<Follower>| it.family().ended();
            !chat.follower.as_ref().is_some_and(ended)
        });
        let session = session.clone();
        chats.insert(chat.clone(), Chat { session, follower });
        // What was running already was found before the chat was here.
        follow::changed();
    }

    pub fn family(&self, chat: &ThreadId) -> Option<Arc<Family>> {
        self.follower(chat).map(|it| it.family().clone())
    }

    /// Claude Code runs the command as soon as this is answered.
    pub fn asked(&self, chat: &ThreadId, ask: &HookAsk) {
        let text = |field: &str| ask.input.get(field).and_then(Value::as_str);
        let (Some(call), Some(command)) = (&ask.call, text("command")) else {
            return;
        };
        if let Some(follower) = self.follower(chat) {
            let bash = Shell::of(&ask.tool) == Shell::Bash;
            follower.asked(call, command, text("description"), bash);
        }
    }

    pub fn answered(&self, chat: &ThreadId, ask: &HookAsk) {
        if let (Some(call), Some(follower)) = (&ask.call, self.follower(chat)) {
            follower.answered(call);
        }
    }

    pub fn watch(&self, core: &Core, conn: Conn, chat: Option<ThreadId>) {
        let id = conn.id();
        let watcher = chat.map(|chat| Watcher {
            conn,
            chat,
            sent: None,
            _read: core.load.lend(),
        });
        let mut watchers = self.watchers();
        match watcher {
            Some(watcher) => watchers.insert(id, watcher),
            None => watchers.remove(&id),
        };
    }

    pub fn left(&self, conn: ConnId) {
        self.watchers().remove(&conn);
    }

    /// Tells the windows what changed in the chats they show.
    pub async fn show(&self) {
        let mut chats: Vec<ThreadId> = self.watchers().values().map(|it| it.chat.clone()).collect();
        chats.sort_by(|a, b| a.0.cmp(&b.0));
        chats.dedup();
        for chat in chats {
            let now = match self.of_chat(&chat) {
                Some(Some(follower)) => list(vec![follower]).await,
                Some(None) => cannot_follow(),
                None => Listed::default(),
            };
            let now = ChatPrograms {
                thread_id: chat,
                now,
            };
            for watcher in self.watchers().values_mut() {
                if watcher.chat == now.thread_id && watcher.sent.as_ref() != Some(&now) {
                    watcher.conn.send::<OnPrograms>(&now);
                    watcher.sent = Some(now.clone());
                }
            }
        }
    }

    fn of_chat(&self, chat: &ThreadId) -> Option<Option<Arc<Follower>>> {
        self.chats().get(chat).map(|it| it.follower.clone())
    }

    fn follower(&self, chat: &ThreadId) -> Option<Arc<Follower>> {
        self.of_chat(chat).flatten()
    }

    /// The commands' connections to the Mac: the process of each, its chat and session, and what its
    /// command is for.
    fn to_mac(&self) -> Vec<(u32, ThreadId, SessionId, String)> {
        let chats = self.chats();
        let followed = chats
            .iter()
            .filter_map(|(id, chat)| Some((id, &chat.session, chat.follower.as_ref()?)));
        followed
            .flat_map(|(id, session, follower)| {
                let to_mac = follower.to_mac().into_iter();
                to_mac.map(|(pid, what)| (pid, id.clone(), session.clone(), what))
            })
            .collect()
    }

    /// The apps with a tab that the commands run.
    fn apps(&self) -> Vec<AppProgram> {
        let chats = self.chats();
        let followed = chats
            .iter()
            .filter_map(|(id, chat)| Some((id, &chat.session, chat.follower.as_ref()?)));
        let apps = followed.flat_map(|(thread_id, session_id, follower)| {
            let apps = follower.apps().into_iter();
            apps.map(|(pid, app, program, what)| AppProgram {
                thread_id: thread_id.clone(),
                session_id: session_id.clone(),
                app,
                pid,
                program,
                what,
            })
        });
        let mut apps: Vec<AppProgram> = apps.collect();
        // The window is only told again when they are others.
        apps.sort_by_key(|it| it.pid);
        apps
    }

    /// Those of the session's chats, and whether one of them cannot be followed.
    fn of_session(&self, session: &SessionId) -> (Vec<Arc<Follower>>, bool) {
        let chats = self.chats();
        let chats = chats.values().filter(|it| it.session == *session);
        let followers: Vec<_> = chats.map(|it| it.follower.clone()).collect();
        let all = followers.iter().all(Option::is_some);
        (followers.into_iter().flatten().collect(), !all)
    }

    fn chats(&self) -> MutexGuard<'_, HashMap<ThreadId, Chat>> {
        self.chats.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn watchers(&self) -> MutexGuard<'_, HashMap<ConnId, Watcher>> {
        self.watchers.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn cannot_follow() -> Listed {
    Listed {
        programs: Vec::new(),
        unsure: vec!["Feresa cannot follow the programs of this session.".into()],
    }
}

async fn list(followers: Vec<Arc<Follower>>) -> Listed {
    let read = move || {
        let mut all = Listed::default();
        for now in followers.iter().map(|it| it.list()) {
            all.programs.extend(now.programs);
            all.unsure.extend(now.unsure);
        }
        all.programs.sort_by_key(|it| it.started_ms);
        all
    };
    tokio::task::spawn_blocking(read)
        .await
        .unwrap_or_else(|err| {
            tracing::error!("listing the programs of a chat failed: {err}");
            cannot_follow()
        })
}

async fn session_of(core: &Core, chat: &ThreadId) -> Result<SessionId, RpcError> {
    let chat = chat.clone();
    let thread = core.store.call(move |db| threads::get(db, &chat)).await;
    let thread = thread.map_err(internal)?;
    let thread = thread.ok_or_else(|| not_found("That chat does not exist."))?;
    Ok(thread.session_id)
}

/// Everything of the chat's session, here and on other devices.
pub(crate) async fn of_session(core: &Core, chat: &ThreadId) -> Result<Listed, RpcError> {
    let session = session_of(core, chat).await?;
    let (followers, some_missing) = core.programs.of_session(&session);
    let there = core.runs.tasks.programs(&session);
    let (mut all, there) = tokio::join!(list(followers), there);
    all.programs.extend(there.programs);
    all.unsure.extend(there.unsure);
    if some_missing {
        all.unsure.extend(cannot_follow().unsure);
    }
    if being_taken_back(core, &session).await? {
        all.unsure
            .push("Feresa was just updated and has not looked at all of this session yet.".into());
    }
    Ok(all)
}

/// Whether a chat of the session still runs from before this core started, not followed yet.
async fn being_taken_back(core: &Core, session: &SessionId) -> Result<bool, RpcError> {
    let session = session.clone();
    let chats = core.store.call(move |db| threads::list(db, &session)).await;
    let chats = chats.map_err(internal)?;
    let left = |it: &Thread| core.left_running(&Owner::Chat(it.id.clone()));
    Ok(chats.iter().any(left))
}

/// Ends one of the session's own programs with all it started.
pub(crate) async fn stop(
    core: &Core,
    chat: &ThreadId,
    program: ProgramId,
    by: By,
) -> Result<ProgramStopped, RpcError> {
    let session = session_of(core, chat).await?;
    if let Some(stopped) = core
        .runs
        .tasks
        .stop_program(&session, program.0.trim(), by)
        .await
    {
        return stopped;
    }
    let (followers, _) = core.programs.of_session(&session);
    let not_all = being_taken_back(core, &session).await?;
    let unknown = || {
        if not_all {
            return unavailable(
                "Feresa was just updated and has not looked at all of this session yet. Nothing was stopped; try again.",
            );
        }
        not_found(format!(
            "{} is no program of this session that Feresa follows, so nothing was stopped.",
            program.0
        ))
    };
    let id = program.0.trim().to_owned();
    let end = move || {
        let its = followers.into_iter().find(|it| it.knows(&id))?;
        Some(its.stop(&id))
    };
    let stopped = tokio::task::spawn_blocking(end).await;
    let stopped = stopped.map_err(|err| internal(err.into()))?;
    let stopped = stopped.ok_or_else(unknown)?.ok_or_else(|| {
        conflict("Claude Code runs that for itself, as it does MCP servers. Nothing was stopped.")
    })?;
    core.programs.show().await;
    Ok(stopped)
}
