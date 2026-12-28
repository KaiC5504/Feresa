use std::any::Any;
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::pin::Pin;
use std::sync::Arc;

use feresa_protocol::{ErrorCode, Method, Project, ProjectId, RpcError, Thread, ThreadId};
use futures_util::FutureExt;
use rusqlite::Connection;
use serde::Serialize;
use serde_json::Value;

use crate::Core;
use crate::events::{Conn, Outbox};
use crate::store::{projects, threads};

/// What a handler gets besides its params: the core, and the connection that asked.
pub struct Ctx {
    pub core: Arc<Core>,
    pub conn: Conn,
}

type Reply = Result<Value, RpcError>;
type Handler = Box<dyn Fn(Ctx, Value) -> Pin<Box<dyn Future<Output = Reply> + Send>> + Send + Sync>;

/// Maps method names to typed handlers.
#[derive(Default)]
pub struct Router {
    handlers: HashMap<&'static str, Handler>,
}

impl Router {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on<M, F, Fut>(&mut self, handler: F)
    where
        M: Method,
        F: Fn(Ctx, M::Params) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<M::Result, RpcError>> + Send + 'static,
    {
        let erased: Handler =
            Box::new(
                move |ctx, params| match serde_json::from_value::<M::Params>(params) {
                    Ok(params) => Box::pin(encode(handler(ctx, params))),
                    Err(err) => Box::pin(std::future::ready(Err(bad_request(format!(
                        "Bad params for {}: {err}.",
                        M::NAME
                    ))))),
                },
            );
        let previous = self.handlers.insert(M::NAME, erased);
        assert!(previous.is_none(), "{} is registered twice", M::NAME);
    }

    /// Calls the handler for `method` now and returns the rest of its work. Whatever a handler
    /// does before its first await happens in the order requests are dispatched, which is how
    /// thread commands from one connection keep their order. A handler that panics answers
    /// `internal`.
    pub(crate) fn dispatch(
        &self,
        ctx: Ctx,
        method: &str,
        params: Value,
    ) -> impl Future<Output = Reply> + Send + use<> {
        let started = match self.handlers.get(method) {
            Some(handler) => {
                std::panic::catch_unwind(AssertUnwindSafe(|| handler(ctx, params))).map(Some)
            }
            None => Ok(None),
        };
        let method = method.to_owned();
        async move {
            let panic = match started {
                Ok(Some(reply)) => match AssertUnwindSafe(reply).catch_unwind().await {
                    Ok(reply) => return reply,
                    Err(panic) => panic,
                },
                Ok(None) => return Err(bad_request(format!("Unknown method `{method}`."))),
                Err(panic) => panic,
            };
            tracing::error!("the {method} handler panicked: {}", panic_message(&*panic));
            Err(internal_error())
        }
    }
}

async fn encode<R: Serialize>(reply: impl Future<Output = Result<R, RpcError>>) -> Reply {
    let result = reply.await?;
    serde_json::to_value(result).map_err(|err| internal(err.into()))
}

fn panic_message(panic: &(dyn Any + Send)) -> &str {
    if let Some(message) = panic.downcast_ref::<&str>() {
        message
    } else if let Some(message) = panic.downcast_ref::<String>() {
        message
    } else {
        "no message"
    }
}

impl Core {
    /// [`Store::call`](crate::store::Store::call) for a request: what went wrong is only logged.
    pub(crate) async fn db<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Connection) -> anyhow::Result<T> + Send + 'static,
    ) -> Result<T, RpcError> {
        self.store.call(f).await.map_err(internal)
    }

    /// [`Core::commit`] for a request: what went wrong is only logged.
    pub(crate) async fn change<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Connection, &mut Outbox) -> anyhow::Result<T> + Send + 'static,
    ) -> Result<T, RpcError> {
        self.commit(f).await.map_err(internal)
    }

    pub(crate) async fn project(&self, id: &ProjectId) -> Result<Project, RpcError> {
        let id = id.clone();
        let project = self.db(move |db| projects::get(db, &id)).await?;
        project.ok_or_else(no_such_project)
    }

    pub(crate) async fn chat(&self, id: &ThreadId) -> Result<Thread, RpcError> {
        let id = id.clone();
        let thread = self.db(move |db| threads::get(db, &id)).await?;
        thread.ok_or_else(no_such_chat)
    }
}

/// Runs blocking work (file system checks) off the async threads.
pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, RpcError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|err| internal(err.into()))
}

fn error(code: ErrorCode, message: impl Into<String>) -> RpcError {
    RpcError {
        code,
        message: message.into(),
    }
}

pub(crate) fn bad_request(message: impl Into<String>) -> RpcError {
    error(ErrorCode::BadRequest, message)
}

pub(crate) fn not_found(message: impl Into<String>) -> RpcError {
    error(ErrorCode::NotFound, message)
}

pub(crate) fn conflict(message: impl Into<String>) -> RpcError {
    error(ErrorCode::Conflict, message)
}

pub(crate) fn agent_missing(message: impl Into<String>) -> RpcError {
    error(ErrorCode::AgentMissing, message)
}

pub(crate) fn agent_busy(message: impl Into<String>) -> RpcError {
    error(ErrorCode::AgentBusy, message)
}

pub(crate) fn unavailable(message: impl Into<String>) -> RpcError {
    error(ErrorCode::Unavailable, message)
}

pub(crate) fn github_unavailable(message: impl Into<String>) -> RpcError {
    error(ErrorCode::GithubUnavailable, message)
}

pub(crate) fn no_such_project() -> RpcError {
    not_found("That project is not in Feresa.")
}

pub(crate) fn no_such_chat() -> RpcError {
    not_found("That chat does not exist.")
}

/// An answer on its way through `anyhow`.
#[derive(Debug)]
struct Refused(RpcError);

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.message)
    }
}

impl std::error::Error for Refused {}

/// Ends work on the database, which fails with `anyhow`, with an answer for the client.
pub(crate) fn refuse(answer: RpcError) -> anyhow::Error {
    Refused(answer).into()
}

/// Logs `err` with its causes; the client gets a message with none of its detail. What
/// [`refuse`] made is the answer itself.
pub(crate) fn internal(err: anyhow::Error) -> RpcError {
    match err.downcast() {
        Ok(Refused(answer)) => answer,
        Err(err) => {
            tracing::error!("{err:#}");
            internal_error()
        }
    }
}

fn internal_error() -> RpcError {
    error(
        ErrorCode::Internal,
        "Something went wrong inside Feresa. The core log has the details.",
    )
}
