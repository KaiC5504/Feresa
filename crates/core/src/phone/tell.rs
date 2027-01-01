//! Tells every paired phone what waits for the owner, by pushes through Apple.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feresa_phone_protocol::{HomeSession, NotifyTrouble};
use feresa_protocol::{Empty, RpcError};
use futures_util::future::join_all;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::cards::{Outgoing, Plan};
use super::home::Known;
use super::push::{Push, PushError, Sender};
use super::secrets::AppleKey;
use super::{PushPhone, PushTo, lock};
use crate::Core;
use crate::router::unavailable;
use crate::store::{now_ms, phones as store};

const RETRY_LAST: Duration = Duration::from_secs(5 * 60);
/// The longest pause while something waits that the owner was not told of.
pub(super) const RETRY_LAST_OWED: Duration = Duration::from_secs(60);
/// Apple turning a push down calls for another way to tell; this ends it if there is always one more.
const WAYS: usize = 4;
/// How long the core's stop waits for a push on its way to be answered and written down, so the
/// next core does not send it again.
const STOP_WAIT: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct Telling {
    stop: watch::Sender<bool>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl Telling {
    pub fn start(&self, core: &Arc<Core>) {
        let task = tokio::spawn(keep(core.clone(), self.stop.subscribe()));
        *lock(&self.task) = Some(task);
    }

    pub async fn stop(&self) {
        self.stop.send_replace(true);
        let task = lock(&self.task).take();
        if let Some(mut task) = task
            && tokio::time::timeout(STOP_WAIT, &mut task).await.is_err()
        {
            task.abort();
        }
    }
}

/// One phone and what it has been told.
struct Told {
    phone: PushPhone,
    /// Why it cannot be notified, as last logged.
    trouble: Option<NotifyTrouble>,
    plan: Plan,
    /// The plan as it is saved.
    saved: String,
    /// What has waited since the last try, so a new one is tried at once.
    waiting: BTreeSet<String>,
    wake: Option<Instant>,
    /// Nothing is sent before this, after a push that did not go.
    paused: Option<Instant>,
    retry_first: Duration,
    retry: Duration,
}

/// Runs until the core stops; with no phone paired it only waits for one.
async fn keep(core: Arc<Core>, mut stop: watch::Receiver<bool>) {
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
        for told in told.values_mut() {
            told.log_trouble(&core);
        }
        let mut wake = None;
        if let Some(key) = &key {
            let line = Line {
                core: &core,
                from: core.phones.sender(&core),
                key,
                stop: &stop,
            };
            let goodbyes = join_all(gone.into_iter().map(|told| told.goodbye(&line)));
            let telling = async {
                if let Some(home) = &now_home {
                    join_all(told.values_mut().map(|told| told.tell(&line, home))).await;
                }
            };
            tokio::join!(goodbyes, telling);
            if now_home.is_some() {
                wake = told.values().filter_map(Told::next).min();
            }
        }
        let sleep = async {
            match wake {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        let goes_on = tokio::select! {
            _ = stop.wait_for(|stop| *stop) => false,
            changed = home.changed() => changed.is_ok(),
            changed = to.changed() => changed.is_ok(),
            () = sleep => true,
        };
        if !goes_on {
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
            if known.phone.setup != phone.setup || known.phone.app != phone.app {
                known.resume();
            }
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
        let retry_first = core.config.phone_waits.push_again;
        let new = Told {
            phone: phone.clone(),
            trouble: None,
            plan: serde_json::from_str(&saved).unwrap_or_default(),
            saved,
            waiting: BTreeSet::new(),
            wake: None,
            paused: None,
            retry_first,
            retry: retry_first,
        };
        told.insert(phone.id.clone(), new);
    }
    gone
}

/// The way to Apple, for as long as the core does not stop.
struct Line<'a> {
    core: &'a Arc<Core>,
    from: Sender,
    key: &'a AppleKey,
    stop: &'a watch::Receiver<bool>,
}

impl Line<'_> {
    async fn send(&self, phone: &PushPhone, out: &Outgoing, now_ms: i64) -> Result<(), PushError> {
        if *self.stop.borrow() {
            return Err(PushError::Unreachable("Feresa is stopping.".into()));
        }
        let push = out.push(&self.from, &phone.key.0, now_ms);
        send(self.core, self.key, phone, &out.token, &push).await
    }
}

/// Every push says something of whether the phone can be notified, whatever it was for.
async fn send(
    core: &Arc<Core>,
    key: &AppleKey,
    phone: &PushPhone,
    token: &str,
    push: &Push,
) -> Result<(), PushError> {
    let phones = &core.phones;
    let sent = phones.apple().send(key, &phone.app, token, push).await;
    if let Err(PushError::Unreachable(why)) = &sent {
        phones.missed_apple(core, &phone.id, why).await;
        return sent;
    }
    phones.reached_apple(core, &phone.id).await;
    match &sent {
        Ok(()) => phones.set_push_problem(core, None).await,
        Err(PushError::KeyRefused(why)) => {
            phones.set_push_problem(core, Some(why.clone())).await;
        }
        Err(PushError::Gone) => {
            tracing::warn!("Apple no longer knows one of a phone's tokens");
            phones.drop_token(core, &phone.id, token).await;
        }
        Err(err) => tracing::error!("a push did not go: {err}"),
    }
    sent
}

impl Told {
    fn next(&self) -> Option<Instant> {
        self.paused.or(self.wake)
    }

    /// Says once why nothing goes out, as what waits is not even tried then.
    fn log_trouble(&mut self, core: &Core) {
        let trouble = core.phones.trouble(&self.phone.id);
        if trouble == self.trouble {
            return;
        }
        self.trouble = trouble;
        match trouble {
            Some(NotifyTrouble::SwitchedOff) => tracing::info!("a phone wants no notifications"),
            Some(why) => tracing::warn!("a phone cannot be notified: {why:?}"),
            None => tracing::info!("a phone can be notified"),
        }
    }

    fn resume(&mut self) {
        self.paused = None;
        self.retry = self.retry_first;
    }

    fn pause(&mut self, home: &Known) {
        let last = match self.plan.owes(home) {
            true => RETRY_LAST_OWED,
            false => RETRY_LAST,
        };
        self.paused = Some(Instant::now() + self.retry.min(last));
        self.retry = (self.retry * 2).min(RETRY_LAST);
    }

    async fn tell(&mut self, line: &Line<'_>, home: &Known) {
        let waiting = home.sessions.iter().flat_map(HomeSession::waiting);
        let waiting: BTreeSet<String> = waiting.map(|ask| ask.item_id.clone()).collect();
        if !waiting.is_subset(&self.waiting) {
            self.resume();
        }
        self.waiting = waiting;
        if self.paused.is_some_and(|until| Instant::now() < until) {
            return;
        }
        self.paused = None;
        for _ in 0..WAYS {
            let again = self.tell_once(line, home).await;
            self.save(line.core).await;
            if !again {
                return;
            }
        }
        self.pause(home);
    }

    /// `true` when Apple turned a push down for good, so that what it was to tell must go
    /// another way.
    async fn tell_once(&mut self, line: &Line<'_>, home: &Known) -> bool {
        let now = now_ms();
        self.plan.device.clone_from(&line.from.name);
        let next = self.plan.next(home, &self.phone.setup, now);
        self.wake = next.wake_ms.map(|at| {
            let wait = Duration::from_millis((at - now).max(0) as u64);
            Instant::now() + wait
        });
        let mut again = false;
        let mut pause = false;
        let mut failed = false;
        for out in &next.send {
            // Every push behind one that Apple cannot be given would only wait as long again.
            let sent = match failed {
                true => Err(PushError::Unreachable(String::new())),
                false => line.send(&self.phone, out, now).await,
            };
            let Err(err) = sent else {
                self.retry = self.retry_first;
                continue;
            };
            self.plan.not_sent(out, &err, &mut self.phone.setup);
            match err {
                PushError::Gone => again = true,
                PushError::KeyRefused(_) | PushError::Unreachable(_) => failed = true,
                PushError::TooLong(_) | PushError::Refused(_) => {
                    // Nothing stands in for a notification.
                    match out.is_note() {
                        true => pause = true,
                        false => again = true,
                    }
                }
            }
        }
        if failed || pause {
            self.pause(home);
            return false;
        }
        again
    }

    /// Takes the card of a phone that was removed off its screen.
    async fn goodbye(mut self, line: &Line<'_>) {
        let now = now_ms();
        let nothing = Known::default();
        for out in self.plan.next(&nothing, &self.phone.setup, now).send {
            // iOS ends the card by itself if this does not arrive.
            let _ = line.send(&self.phone, &out, now).await;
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

/// Wakes every phone once now that this PC can be reached, for what its owner left to be sent.
pub(super) async fn wake(core: &Arc<Core>) {
    let to = core.phones.push_to().borrow().clone();
    let Some(key) = &to.key else {
        return;
    };
    join_all(to.phones.iter().map(|phone| wake_one(core, key, phone))).await;
}

async fn wake_one(core: &Arc<Core>, key: &AppleKey, phone: &PushPhone) {
    let Some(token) = &phone.setup.device_token else {
        return;
    };
    let push = Push::wake(now_ms());
    let mut pause = core.config.phone_waits.push_again;
    loop {
        match send(core, key, phone, token, &push).await {
            // A PC that has just started may not be on the internet yet.
            Err(PushError::Unreachable(_)) => tokio::time::sleep(pause).await,
            _ => return,
        }
        pause = (pause * 2).min(RETRY_LAST);
    }
}

/// Tells the owner on their phone that files wait for it here.
pub(super) async fn files_wait(core: &Arc<Core>, phone: &str, count: u32) {
    let to = core.phones.push_to().borrow().clone();
    let Some(phone) = to.phones.iter().find(|known| known.id == phone) else {
        return;
    };
    let from = core.phones.sender(core);
    let push = Push::files(count, phone.setup.sound, &from, &phone.key.0);
    send_once(core, &to, phone, &push, "files").await;
}

/// Tells the owner on every phone that a project's app could not be installed yet.
pub(crate) async fn app_waits(core: &Arc<Core>, project: &str, needs: &str) {
    let to = core.phones.push_to().borrow().clone();
    let from = core.phones.sender(core);
    let told = to.phones.iter().map(async |phone| {
        let push = Push::app_waits(project, needs, phone.setup.sound, &from, &phone.key.0);
        send_once(core, &to, phone, &push, "an app that waits").await;
    });
    join_all(told).await;
}

/// One push that is not tried again, `of` something for the log.
async fn send_once(core: &Arc<Core>, to: &PushTo, phone: &PushPhone, push: &Push, of: &str) {
    let token = phone.setup.device_token.as_ref();
    let (Some(key), Some(token)) = (&to.key, token.filter(|_| phone.setup.notify)) else {
        match core.phones.trouble(&phone.id) {
            Some(NotifyTrouble::SwitchedOff) => {}
            trouble => tracing::warn!("a phone was not told of {of}: {trouble:?}"),
        }
        return;
    };
    if let Err(err) = send(core, key, phone, token, push).await {
        tracing::warn!("a phone was not told of {of}: {err}");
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
        let push = Push::test(&core.phones.sender(core), &phone.key.0);
        let sent = send(core, key, phone, token, &push).await;
        sent.map_err(|err| unavailable(err.to_string()))?;
        reached = true;
    }
    if !reached {
        return Err(unavailable(
            "Open Feresa on your iPhone and allow notifications first.",
        ));
    }
    Ok(Empty {})
}

#[cfg(test)]
mod tests {
    use feresa_phone_protocol::{AppleService, Group, PushSetup};

    use super::super::cards::samples::{permission, session};
    use super::super::{AppInfo, Key};
    use super::*;

    #[test]
    fn pauses_grow_but_stay_short_while_an_ask_is_untold() {
        let app = AppInfo {
            bundle_id: "app.example.phone".into(),
            team_id: "EXAMPLE123".into(),
            apple: AppleService::Test,
            version: "1.0".into(),
        };
        let first = Duration::from_secs(5);
        let mut told = Told {
            phone: PushPhone {
                id: "phone".into(),
                app,
                setup: PushSetup::default(),
                key: Key([7; 32]),
            },
            trouble: None,
            plan: Plan::default(),
            saved: String::new(),
            waiting: BTreeSet::new(),
            wake: None,
            paused: None,
            retry_first: first,
            retry: first,
        };
        let waits = Known {
            sessions: vec![session(Group::NeedsYou, vec![permission("a", 1, "ls")])],
            unheard: BTreeSet::new(),
        };
        let mut pause = |home: &Known| {
            told.pause(home);
            (told.paused.unwrap() - Instant::now())
                .as_secs_f64()
                .round()
        };
        let owed: Vec<f64> = (0..6).map(|_| pause(&waits)).collect();
        assert_eq!(owed, [5.0, 10.0, 20.0, 40.0, 60.0, 60.0]);
        assert_eq!(pause(&Known::default()), 300.0);
    }
}
