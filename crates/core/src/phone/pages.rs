//! The parts of a chat a phone asks for.

use std::future::Future;
use std::sync::Arc;

use feresa_phone_protocol::ChatPage;
use feresa_protocol::{
    AfterMerge, IssueDraft, Item, ItemBody, Project, ProjectId, RpcError, Session, SessionId,
    Thread, ThreadId, ThreadItems, ThreadItemsParams, ThreadOpen, ThreadOpenParams, ThreadSnapshot,
    TodoEntry,
};

use super::about::plan_in;
use super::chat;
use super::rows::{self, Place};
use crate::Core;
use crate::events::Conn;
use crate::github;
use crate::landing::after;
use crate::router::no_such_chat;
use crate::store::{drafts, items, projects, sessions, threads};

/// The most items one page is made from, however few of them have rows.
const PAGE_ITEMS: u32 = 1000;
const PAGE_ASKED: u32 = 200;
/// A page with fewer rows than this looks further back: a sub-agent's steps are items too.
const PAGE_ROWS: usize = 12;

pub(super) struct Opened {
    pub snapshot: ThreadSnapshot,
    pub place: Place,
    pub project_id: ProjectId,
    /// The session's chats, oldest first.
    pub chats: Vec<Thread>,
    /// The latest list of steps, which can be older than the page.
    pub plan: Vec<TodoEntry>,
}

/// Opens a chat for `conn`, which hears of its events from then on. Asked for when this returns.
pub(super) fn open(
    core: &Arc<Core>,
    conn: &Conn,
    thread_id: ThreadId,
    asked: u32,
) -> impl Future<Output = Result<Opened, RpcError>> + Send + use<> {
    let (core, conn) = (core.clone(), conn.clone());
    let ask = move |core: &Arc<Core>, tail: u32| {
        let params = ThreadOpenParams {
            thread_id: thread_id.clone(),
            tail: Some(tail),
        };
        core.phones.call::<ThreadOpen>(core, &conn, params)
    };
    let mut tail = asked.clamp(1, PAGE_ASKED);
    let first = ask(&core, tail);
    async move {
        let mut snapshot = first.await?;
        while snapshot.first_index > 0 && tail < PAGE_ITEMS && is_sparse(&snapshot.items, asked) {
            tail = (tail * 4).min(PAGE_ITEMS);
            snapshot = ask(&core, tail).await?;
        }
        let (session, project) = placed(&core, snapshot.thread.session_id.clone()).await?;
        let (session_id, thread_id) = (session.id.clone(), snapshot.thread.id.clone());
        let project_id = session.project_id.clone();
        let known = plan_in(&snapshot.items).map(<[TodoEntry]>::to_vec);
        let drafts = draft_ids(&snapshot.items);
        let suggested = rows::suggested(&snapshot.items).cloned().collect();
        let more = core.db(move |db| {
            let plan = match known {
                Some(plan) => plan,
                None => items::last_plan(db, &thread_id)?
                    .and_then(|item| plan_in(&[item]).map(<[TodoEntry]>::to_vec))
                    .unwrap_or_default(),
            };
            Ok((
                threads::list(db, &session_id)?,
                plan,
                read_drafts(db, &drafts)?,
            ))
        });
        let (chats, plan, drafts) = more.await?;
        let place = Place {
            drafts,
            suggestions: suggestions(&core, suggested).await,
            issue_titles: github::known_titles(&core, &project_id).await,
            device: core.phones.own_name(&core),
            ..chat::place_of(&snapshot.thread, &session, project.as_ref())
        };
        Ok(Opened {
            snapshot,
            place,
            project_id,
            chats,
            plan,
        })
    }
}

/// The page that ends just before item `before`.
pub(super) fn older(
    core: &Arc<Core>,
    conn: &Conn,
    thread_id: ThreadId,
    before: u32,
    asked: u32,
) -> impl Future<Output = Result<ChatPage, RpcError>> + Send + use<> {
    let (core, conn) = (core.clone(), conn.clone());
    async move {
        let mut start = before.saturating_sub(asked.clamp(1, PAGE_ASKED));
        let items = loop {
            let params = ThreadItemsParams {
                thread_id: thread_id.clone(),
                start,
                limit: before - start,
            };
            let items = core
                .phones
                .call::<ThreadItems>(&core, &conn, params)
                .await?;
            if start == 0 || before - start >= PAGE_ITEMS || !is_sparse(&items, asked) {
                break items;
            }
            start = before.saturating_sub(((before - start) * 4).min(PAGE_ITEMS));
        };
        let thread = core.chat(&thread_id).await?;
        let (session, project) = placed(&core, thread.session_id.clone()).await?;
        let ids = draft_ids(&items);
        let suggested = rows::suggested(&items).cloned().collect();
        let place = Place {
            drafts: core.db(move |db| read_drafts(db, &ids)).await?,
            suggestions: suggestions(&core, suggested).await,
            issue_titles: github::known_titles(&core, &session.project_id).await,
            device: core.phones.own_name(&core),
            ..chat::place_of(&thread, &session, project.as_ref())
        };
        Ok(chat::page(&thread, &place, start, items).0)
    }
}

async fn placed(
    core: &Arc<Core>,
    session: SessionId,
) -> Result<(Session, Option<Project>), RpcError> {
    let placed = core.db(move |db| {
        let Some(session) = sessions::get(db, &session)? else {
            return Ok(None);
        };
        let project = projects::get(db, &session.project_id)?;
        Ok(Some((session, project)))
    });
    placed.await?.ok_or_else(no_such_chat)
}

fn draft_ids(items: &[Item]) -> Vec<String> {
    let id = |item: &Item| match &item.body {
        ItemBody::IssueDraft { draft_id, .. } => draft_id.clone(),
        _ => None,
    };
    items.iter().filter_map(id).collect()
}

fn read_drafts(db: &rusqlite::Connection, ids: &[String]) -> anyhow::Result<Vec<IssueDraft>> {
    ids.iter()
        .filter_map(|id| drafts::get(db, id).transpose())
        .collect()
}

/// Those that are still kept.
pub(super) async fn suggestions(core: &Core, ids: Vec<String>) -> Vec<AfterMerge> {
    let mut found = Vec::new();
    for id in ids {
        match after::get(core, id).await {
            Ok(it) => found.push(it),
            Err(err) => tracing::debug!("a suggested command was not read: {}", err.message),
        }
    }
    found
}

/// Whether so few of `items` have rows that a page of them would look empty.
fn is_sparse(items: &[Item], asked: u32) -> bool {
    rows::rows(items, &Place::default()).len() < PAGE_ROWS.min(asked as usize)
}
