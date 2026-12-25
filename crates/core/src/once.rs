//! Does what a request with a `once` asks a single time, however often it is asked, also when
//! another core did it: an agent asks again when it lost the core before the answer.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use feresa_protocol::{MAYBE_DONE, RpcError, UPDATING};
use serde_json::Value;
use tokio::sync::watch;

use crate::Core;
use crate::router::{internal, unavailable};
use crate::store::once::{Before, answered, begin, forget};

type Reply = Result<Value, RpcError>;

/// A page's picture takes megabytes, and every backup would carry it.
const LONGEST_KEPT: usize = 64 * 1024;
const NOT_KEPT: &str = "Feresa went through with this, but its answer was lost on the way. Look at how it went before you do it again.";

#[derive(Default)]
pub(crate) struct Once {
    running: Mutex<HashMap<String, watch::Receiver<Option<Reply>>>>,
}

impl Once {
    fn running(&self) -> MutexGuard<'_, HashMap<String, watch::Receiver<Option<Reply>>>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Takes the request off the list, also when its work is dropped.
struct Running<'a> {
    once: &'a Once,
    id: &'a str,
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.once.running().remove(self.id);
    }
}

pub(crate) async fn once<F: Future<Output = Reply>>(
    core: &Arc<Core>,
    id: &str,
    work: impl FnOnce() -> F,
) -> Reply {
    let (tell, told) = watch::channel(None);
    let other = {
        let mut running = core.once.running();
        let other = running.get(id).cloned();
        if other.is_none() {
            running.insert(id.to_owned(), told);
        }
        other
    };
    if let Some(mut other) = other {
        let reply = match other.wait_for(Option::is_some).await {
            Ok(reply) => reply.clone(),
            Err(_) => None,
        };
        return reply.unwrap_or_else(|| Err(unavailable(MAYBE_DONE)));
    }
    let running = Running {
        once: &core.once,
        id,
    };
    let reply = first(core, id, work).await;
    // Nobody can join any more from here on, so a picture is copied only for those who did.
    drop(running);
    if !tell.is_closed() {
        tell.send_replace(Some(reply.clone()));
    }
    reply
}

/// What is written down of an answer.
fn kept(reply: &Reply) -> serde_json::Result<String> {
    match serde_json::to_string(reply) {
        Ok(answer) if answer.len() > LONGEST_KEPT => {
            serde_json::to_string(&Reply::Err(unavailable(NOT_KEPT)))
        }
        answer => answer,
    }
}

async fn first<F: Future<Output = Reply>>(
    core: &Core,
    id: &str,
    work: impl FnOnce() -> F,
) -> Reply {
    let key = id.to_owned();
    match core.store.call(move |db| begin(db, &key)).await {
        Ok(Before::Never) => {}
        Ok(Before::Begun) => return Err(unavailable(MAYBE_DONE)),
        Ok(Before::Answered(answer)) => {
            return serde_json::from_str(&answer).unwrap_or_else(|err| Err(internal(err.into())));
        }
        Err(err) => return Err(internal(err)),
    }
    let reply = work().await;
    let key = id.to_owned();
    let kept = match &reply {
        Err(refused) if refused.message == UPDATING => None,
        reply => Some(kept(reply)),
    };
    let kept = core.store.call(move |db| match kept {
        Some(answer) => answered(db, &key, &answer?),
        None => forget(db, &key),
    });
    if let Err(err) = kept.await {
        tracing::error!("keeping an answer failed: {err:#}");
    }
    reply
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use serde_json::json;
    use tokio::sync::Notify;

    use super::*;
    use crate::router::Router;
    use crate::{CoreConfig, RunningCore, start};

    async fn a_core() -> (tempfile::TempDir, RunningCore) {
        let dir = tempfile::tempdir().unwrap();
        let config = CoreConfig::new(dir.path().to_path_buf(), true);
        let running = start(config, Router::new()).await.unwrap();
        (dir, running)
    }

    #[tokio::test]
    async fn one_asked_again_while_it_runs_waits_for_the_one_answer() {
        let (_dir, running) = a_core().await;
        let (began, goes_on) = (Notify::new(), Notify::new());
        let first = once(&running.core, "a", || async {
            began.notify_one();
            goes_on.notified().await;
            Ok(json!("done"))
        });
        let again = async {
            began.notified().await;
            let again = once(&running.core, "a", || async { Ok(json!("done twice")) });
            let mut again = std::pin::pin!(again);
            assert!(futures_util::poll!(&mut again).is_pending());
            goes_on.notify_one();
            again.await
        };
        let (first, again) = tokio::join!(first, again);
        assert_eq!(first, Ok(json!("done")));
        assert_eq!(again, first);
    }

    #[tokio::test]
    async fn only_a_short_answer_or_a_refusal_is_kept() {
        let (_dir, running) = a_core().await;
        let picture = json!("x".repeat(LONGEST_KEPT));
        let refusal = Err(unavailable("No."));
        let not_kept = Err(unavailable(NOT_KEPT));
        for (id, reply, later) in [
            ("short", Ok(json!(7)), Ok(json!(7))),
            ("refused", refusal.clone(), refusal),
            ("long", Ok(picture.clone()), not_kept),
        ] {
            let times = Cell::new(0);
            let ask = || {
                once(&running.core, id, || async {
                    times.set(times.get() + 1);
                    reply.clone()
                })
            };
            assert_eq!(ask().await, reply);
            assert_eq!(ask().await, later);
            assert_eq!(times.get(), 1, "{id}");
        }
    }

    #[tokio::test]
    async fn one_refused_for_an_update_is_done_when_asked_again() {
        let (_dir, running) = a_core().await;
        let refused = once(&running.core, "a", || async { Err(unavailable(UPDATING)) });
        assert_eq!(refused.await, Err(unavailable(UPDATING)));
        let again = once(&running.core, "a", || async { Ok(json!("done")) });
        assert_eq!(again.await, Ok(json!("done")));
    }

    #[tokio::test]
    async fn one_that_was_cut_off_is_not_done_again() {
        let (_dir, running) = a_core().await;
        let began = Notify::new();
        tokio::select! {
            _ = once(&running.core, "a", || async {
                began.notify_one();
                std::future::pending().await
            }) => unreachable!(),
            () = began.notified() => {}
        }
        let again = once(&running.core, "a", || async { Ok(json!("done twice")) });
        assert_eq!(again.await, Err(unavailable(MAYBE_DONE)));
    }
}
