//! Tells every paired phone what waits for the owner, by pushes through Apple.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use feresa_phone_protocol::HomeSession;
use feresa_protocol::{Empty, RpcError};
use futures_util::future::join_all;
use tokio::sync::watch;

use super::cards::Plan;
use super::push::{Push, PushError};
use super::secrets::AppleKey;
use super::{PushPhone, PushTo};
use crate::Core;
use crate::router::unavailable;
use crate::store::{now_ms, phones as store};

const RETRY_FIRST_MS: i64 = 5_000;
const RETRY_LAST_MS: i64 = 5 * 60_000;
/// Apple saying a token is gone calls for another way to tell; this ends it if there is always one more.
const WAYS: usize = 4;

/// One phone and what it has been told.
struct Told {
    phone: PushPhone,
    plan: Plan,
    /// The plan as it is saved.
    saved: String,
    wake_ms: Option<i64>,
    /// Nothing is sent before this, after a push that did not go.
    paused_ms: Option<i64>,
    retry_ms: i64,
}

/// Runs for as long as the core does; with no phone paired it only waits for one.
pub(super) async fn keep(core: Arc<Core>) {
    let mut home = core.phones.home();
    let mut to = core.phones.push_to();
    let mut told: HashMap<String, Told> = HashMap::new();
    let mut key = None;
    loop {
        let now_to = to.borrow_and_update().clone();
        // Before Home is read an empty one would take every card down.
        let now_home = home.borrow_and_update().clone();
        if key != now_to.key {
            key = now_to.key.clone();
            for told in told.values_mut() {
                told.resume();
            }
        }
        let gone = meet(&core, &mut told, &now_to).await;
        if let Some(key) = &key {
            join_all(gone.into_iter().map(|told| told.goodbye(&core, key))).await;
            if let Some(home) = &now_home {
                let telling = told.values_mut().map(|told| told.tell(&core, key, home));
                join_all(telling).await;
            }
        }
        let wake_ms = told.values().filter_map(Told::next_ms).min();
        if !changed(&mut home, &mut to, wake_ms).await {
            return;
        }
    }
}

/// Takes in who is paired now; returns those who no longer are.
async fn meet(core: &Arc<Core>, told: &mut HashMap<String, Told>, to: &PushTo) -> Vec<Told> {
    let left: Vec<String> = told
        .keys()
        .filter(|id| !to.phones.iter().any(|phone| phone.id == **id))
        .cloned()
        .collect();
    let gone = left.iter().filter_map(|id| told.remove(id)).collect();
    for phone in &to.phones {
        if let Some(known) = told.get_mut(&phone.id) {
            known.phone = phone.clone();
            continue;
        }
        let id = phone.id.clone();
        let saved = core.store.call(move |db| store::plan(db, &id)).await;
        let saved = saved.unwrap_or_else(|err| {
            tracing::error!("reading what a phone was told failed: {err:#}");
            None
        });
        let saved = saved.unwrap_or_default();
        let new = Told {
            phone: phone.clone(),
            plan: serde_json::from_str(&saved).unwrap_or_default(),
            saved,
            wake_ms: None,
            paused_ms: None,
            retry_ms: RETRY_FIRST_MS,
        };
        told.insert(phone.id.clone(), new);
    }
    gone
}

/// Waits for a change or for `wake_ms`; `false` once the core is gone.
async fn changed<A, B>(
    home: &mut watch::Receiver<A>,
    to: &mut watch::Receiver<B>,
    wake_ms: Option<i64>,
) -> bool {
    let sleep = async {
        match wake_ms {
            Some(at) => {
                let wait = (at - now_ms()).clamp(0, RETRY_LAST_MS);
                tokio::time::sleep(Duration::from_millis(wait as u64)).await;
            }
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        changed = home.changed() => changed.is_ok(),
        changed = to.changed() => changed.is_ok(),
        () = sleep => true,
    }
}

impl Told {
    fn next_ms(&self) -> Option<i64> {
        self.paused_ms.or(self.wake_ms)
    }

    fn resume(&mut self) {
        self.paused_ms = None;
        self.retry_ms = RETRY_FIRST_MS;
    }

    fn pause(&mut self) {
        self.paused_ms = Some(now_ms() + self.retry_ms);
        self.retry_ms = (self.retry_ms * 2).min(RETRY_LAST_MS);
    }

    async fn tell(&mut self, core: &Arc<Core>, key: &AppleKey, home: &[HomeSession]) {
        if self.paused_ms.is_some_and(|until| now_ms() < until) {
            return;
        }
        self.paused_ms = None;
        for _ in 0..WAYS {
            let again = self.tell_once(core, key, home).await;
            self.save(core).await;
            if !again {
                break;
            }
        }
    }

    /// `true` when a token was gone, so that what it was to tell must go another way.
    async fn tell_once(&mut self, core: &Arc<Core>, key: &AppleKey, home: &[HomeSession]) -> bool {
        let now = now_ms();
        let next = self.plan.next(home, &self.phone.setup, now);
        self.wake_ms = next.wake_ms;
        let mut gone = false;
        let mut failed = false;
        for out in &next.send {
            // Every push behind one that Apple cannot be given would only wait as long again.
            let sent = match failed {
                true => Err(PushError::Unreachable(String::new())),
                false => {
                    let push = out.push(&self.phone.key.0, now);
                    let apple = core.phones.apple();
                    apple.send(key, &self.phone.app, &out.token, &push).await
                }
            };
            let Err(err) = sent else {
                self.retry_ms = RETRY_FIRST_MS;
                core.phones.set_push_problem(core, None).await;
                continue;
            };
            self.plan.not_sent(out, &err, &mut self.phone.setup);
            match err {
                PushError::Gone => {
                    gone = true;
                    let id = &self.phone.id;
                    core.phones.drop_token(core, id, &out.token).await;
                }
                PushError::KeyRefused(why) => {
                    failed = true;
                    core.phones.set_push_problem(core, Some(why)).await;
                }
                PushError::Unreachable(_) => failed = true,
                PushError::TooLong(_) | PushError::Refused(_) => {
                    tracing::error!("a push did not go: {err}");
                    failed = true;
                }
            }
        }
        if failed {
            self.pause();
        }
        gone && !failed
    }

    /// Takes the card of a phone that was removed off its screen.
    async fn goodbye(mut self, core: &Arc<Core>, key: &AppleKey) {
        let now = now_ms();
        for out in self.plan.next(&[], &self.phone.setup, now).send {
            let push = out.push(&self.phone.key.0, now);
            let apple = core.phones.apple();
            // iOS ends the card by itself if this does not arrive.
            let _ = apple.send(key, &self.phone.app, &out.token, &push).await;
        }
    }

    async fn save(&mut self, core: &Arc<Core>) {
        let plan = serde_json::to_string(&self.plan).expect("a plan is plain JSON");
        if plan == self.saved {
            return;
        }
        let (id, json) = (self.phone.id.clone(), plan.clone());
        match core
            .store
            .call(move |db| store::keep_plan(db, &id, &json))
            .await
        {
            Ok(()) => self.saved = plan,
            Err(err) => tracing::error!("saving what a phone was told failed: {err:#}"),
        }
    }
}

/// Sends every paired phone a notification, so the owner sees that they arrive.
pub(crate) async fn test(core: &Arc<Core>) -> Result<Empty, RpcError> {
    let to = core.phones.push_to().borrow().clone();
    let key = to.key.as_ref();
    let key = key.ok_or_else(|| unavailable("Choose your Apple push key first."))?;
    let mut reached = false;
    for phone in &to.phones {
        let Some(token) = &phone.setup.device_token else {
            continue;
        };
        let push = Push::test(&phone.key.0);
        match core
            .phones
            .apple()
            .send(key, &phone.app, token, &push)
            .await
        {
            Ok(()) => reached = true,
            Err(err) => {
                if err == PushError::Gone {
                    core.phones.drop_token(core, &phone.id, token).await;
                }
                if let PushError::KeyRefused(why) = &err {
                    core.phones.set_push_problem(core, Some(why.clone())).await;
                }
                return Err(unavailable(err.to_string()));
            }
        }
    }
    if !reached {
        return Err(unavailable(
            "Open Feresa on your iPhone and allow notifications first.",
        ));
    }
    core.phones.set_push_problem(core, None).await;
    Ok(Empty {})
}
