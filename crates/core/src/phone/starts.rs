//! Sessions started from a phone: what they can start with, and making one with its first message.

use std::sync::Arc;

use feresa_agents::claude::map::newest_of_family;
use feresa_phone_protocol::{Failure, NewSession, OpenIssue, Reply, StartOptions, StartProject};
use feresa_protocol::{
    AgentKind, Empty, GithubKind, GithubLink, GithubListParams, GithubSummary, ImageInput, ItemId,
    ProjectId, RpcError, SessionCreateParams, SessionDelete, SessionDeleteParams, SessionId,
    ThreadCreateParams, ThreadId,
};

use super::acts::put_message;
use super::answers::refused;
use super::once::once;
use super::{about, store};
use crate::events::Conn;
use crate::handlers::{sessions as make_session, threads as make_chat};
use crate::local_issues::HOW_TO_READ;
use crate::router::{bad_request, internal};
use crate::store::{is_id, items, now_ms, projects, sessions, threads};
use crate::threads::Command;
use crate::{Core, github, prefs, start_settings};

pub(super) async fn options(core: &Arc<Core>) -> Result<Reply, RpcError> {
    let read = core
        .store
        .call(|db| Ok((prefs::seed_meta(db)?, projects::list(db)?)));
    let (mut meta, projects) = read.await.map_err(internal)?;
    let newest = meta
        .model
        .as_deref()
        .and_then(|model| newest_of_family(model, &meta.models));
    if let Some(newest) = newest {
        meta.model = Some(newest.to_owned());
    }
    let project = |project: feresa_protocol::Project| StartProject {
        id: project.id.0,
        name: project.name,
        is_git: project.is_git,
        has_issues: project.is_git,
    };
    Ok(Reply::StartOptions(StartOptions {
        projects: projects.into_iter().map(project).collect(),
        models: about::models(&meta),
        modes: about::choices(&meta.modes),
        model: meta.model,
        effort: meta.effort,
        mode: meta.mode,
    }))
}

pub(super) async fn issues(
    core: &Arc<Core>,
    project_id: String,
    query: String,
) -> Result<Reply, RpcError> {
    let project_id = ProjectId(project_id);
    let params = GithubListParams {
        project_id: project_id.clone(),
        kind: GithubKind::Issue,
        closed: false,
        query,
        cursor: None,
        priority_first: None,
        cached: None,
    };
    let found = github::list(core, &params).await?.items;
    let issues = core
        .store
        .call(move |db| {
            let issue = |issue: GithubSummary| {
                let place = if issue.url.is_empty() {
                    HOW_TO_READ
                } else {
                    &issue.url
                };
                let text = format!("Work on issue #{}: {}\n{place}", issue.number, issue.title);
                Ok(OpenIssue {
                    message: start_settings::with_skill(db, &project_id, &text)?,
                    number: issue.number,
                    title: issue.title,
                    url: issue.url,
                    labels: issue.labels.into_iter().map(|label| label.name).collect(),
                    has_session: issue.session_id.is_some(),
                })
            };
            found.into_iter().map(issue).collect()
        })
        .await
        .map_err(internal)?;
    Ok(Reply::Issues { issues })
}

/// The first message, checked, and the session it is for.
pub(super) struct Starting {
    pub send_id: String,
    pub session: NewSession,
    pub text: String,
    pub images: Vec<ImageInput>,
}

/// Makes the session with its first message, or finds out that it did so before.
pub(super) fn start(
    core: &Arc<Core>,
    conn: &Conn,
    phone: &str,
    starting: Starting,
) -> impl Future<Output = Reply> + Send + use<> {
    let key = format!("{phone}/{}", starting.send_id);
    let (working, conn, mine) = (core.clone(), conn.clone(), key.clone());
    once(core, key, async move {
        match begin(&working, &conn, mine, starting).await {
            Ok(()) => Reply::Sent {},
            Err(err) if working.handing_over() => Reply::Failed {
                code: Failure::Unavailable,
                message: err.message,
            },
            // The phone would try what may work later again by itself, making a worktree each time.
            Err(err) => match refused(err) {
                Reply::Failed { message, .. } => Reply::Failed {
                    code: Failure::Other,
                    message,
                },
                other => other,
            },
        }
    })
}

/// Each step is passed over when an earlier try, cut off with its core, has done it.
async fn begin(
    core: &Arc<Core>,
    conn: &Conn,
    key: String,
    starting: Starting,
) -> Result<(), RpcError> {
    let session = &starting.session;
    if !is_id(&session.session_id) || !is_id(&session.thread_id) {
        return Err(bad_request("That session has no proper id."));
    }
    let id = key.clone();
    let earlier = core.store.call(move |db| store::sent::<()>(db, &id)).await;
    if earlier.map_err(internal)?.is_some() {
        return Ok(());
    }
    let session_id = SessionId(session.session_id.clone());
    let made = make(core, &session_id, session).await?;
    if let Err(err) = fill(core, &session_id, starting).await {
        if made && !core.handing_over() {
            take_back(core, conn, session_id).await;
        }
        return Err(err);
    }
    let kept = core
        .store
        .call(move |db| store::keep_sent(db, &key, &(), now_ms()));
    if let Err(err) = kept.await {
        tracing::error!("keeping that a phone's session was started failed: {err:#}");
    }
    Ok(())
}

/// `false` when it was there already.
async fn make(core: &Arc<Core>, id: &SessionId, new: &NewSession) -> Result<bool, RpcError> {
    let _making = core.phones.making.read().await;
    let wanted = id.clone();
    let there = core.store.call(move |db| sessions::get(db, &wanted)).await;
    if there.map_err(internal)?.is_some() {
        return Ok(false);
    }
    let params = SessionCreateParams {
        project_id: ProjectId(new.project_id.clone()),
        title: None,
        worktree: new.worktree,
        from: new.issue.clone().map(|issue| GithubLink {
            kind: GithubKind::Issue,
            number: issue.number,
            title: issue.title,
            url: issue.url,
            state: None,
            head: None,
        }),
        more_issues: Vec::new(),
    };
    make_session::make_as(core, id.clone(), params).await?;
    Ok(true)
}

/// The chat, on the model and mode picked for it, with the message in it.
async fn fill(
    core: &Arc<Core>,
    session_id: &SessionId,
    starting: Starting,
) -> Result<(), RpcError> {
    let Starting {
        send_id,
        session,
        text,
        images,
    } = starting;
    let id = ThreadId(session.thread_id);
    let (wanted, message) = (id.clone(), ItemId(send_id.clone()));
    let there = core.store.call(move |db| {
        let chat = threads::get(db, &wanted)?;
        Ok((chat, items::has(db, &wanted, &message)?))
    });
    let (chat, has_message) = there.await.map_err(internal)?;
    match chat {
        Some(chat) if chat.session_id != *session_id => {
            return Err(bad_request("That chat belongs to another session."));
        }
        // It has had the message, and may have gone on from there.
        Some(_) if has_message => return Ok(()),
        Some(_) => {}
        None => {
            let params = ThreadCreateParams {
                session_id: session_id.clone(),
                agent: AgentKind::Claude,
            };
            make_chat::make_as(core, id.clone(), params).await?;
        }
    }
    if let Some(model) = session.model {
        let effort = session.effort;
        let set = core.threads.ask(core, &id, move |reply| Command::SetModel {
            model: model.clone(),
            effort: effort.clone(),
            reply,
        });
        let Empty {} = set.await?;
    }
    if let Some(mode) = session.mode {
        let set = core.threads.ask(core, &id, move |reply| Command::SetMode {
            mode: mode.clone(),
            reply,
        });
        let Empty {} = set.await?;
    }
    put_message(core, id, send_id, text, images).await
}

/// Nothing of the owner's is in it yet: its agent never got the message.
async fn take_back(core: &Arc<Core>, conn: &Conn, session_id: SessionId) {
    let params = SessionDeleteParams {
        session_id,
        delete_branch: true,
        force: true,
        agreed: None,
    };
    let deleted = core.phones.call::<SessionDelete>(core, conn, params).await;
    if let Err(err) = deleted {
        tracing::error!("a session that did not start stays behind: {}", err.message);
    }
}
