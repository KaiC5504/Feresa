//! What a phone asks for that must happen once, however often its connection makes it ask.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use feresa_phone_protocol::{Failure, Reply};
use futures_util::FutureExt;
use futures_util::future::{BoxFuture, Shared};
use tokio::sync::oneshot;

use super::lock;
use crate::Core;

/// What is being done now, by the phone's id and that of what it asked, with `/` between.
pub(super) type Doing = Mutex<HashMap<String, Shared<BoxFuture<'static, Reply>>>>;

/// Does `work` to its end, also when the phone goes away meanwhile. The same `key` again before
/// then waits along with the first.
pub(super) fn once(
    core: &Arc<Core>,
    key: String,
    work: impl Future<Output = Reply> + Send + 'static,
) -> Shared<BoxFuture<'static, Reply>> {
    let mut doing = lock(&core.phones.doing);
    if let Some(first) = doing.get(&key) {
        return first.clone();
    }
    let (reply, replied) = oneshot::channel();
    let (working, mine) = (core.clone(), key.clone());
    let started = core.phones.spawn(async move {
        let result = work.await;
        lock(&working.phones.doing).remove(&mine);
        let _ = reply.send(result);
    });
    let replied = async move {
        replied.await.unwrap_or_else(|_| Reply::Failed {
            code: Failure::Unavailable,
            message: "Feresa is stopping.".into(),
        })
    };
    let replied = replied.boxed().shared();
    if started.is_some() {
        doing.insert(key, replied.clone());
    }
    replied
}
