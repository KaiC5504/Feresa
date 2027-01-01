//! One phone for all of the owner's devices. Each tells the others which phones it takes and which
//! were removed, how phones reach it, and Apple's key; so a phone paired with one is paired with
//! all, reaches each by itself, and is a stranger to all once one removes it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex};

use feresa_phone_protocol::{AppInfo, OtherDevice, PushSetup};
use feresa_protocol::DeviceId;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use super::push::Sender;
use super::secrets::{AppleKey, Key, Secrets, is_apple_key};
use super::{PhoneNet, Phones, Standing, are_short, is_short, lock, pairing, store};
use crate::Core;
use crate::moves::wire::{Answer, Ask};
use crate::store::{now_ms, prefs};

const KEPT: &str = "phone.everywhere";

/// What a device says of the owner's phones.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Told {
    /// Grows with each one a device makes, as they may arrive out of order.
    stamp: i64,
    phones: Vec<ToldPhone>,
    /// Phones that were removed, and when.
    gone: BTreeMap<String, i64>,
    /// And when the owner gave it to Feresa.
    apple: Option<(AppleKey, i64)>,
    /// How phones reach the device, once they do.
    reach: Option<OtherDevice>,
    /// The two are about to be unpaired.
    leaving: bool,
}

/// It holds keys, which may not end up in a log.
impl fmt::Debug for Told {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Told({} phones)", self.phones.len())
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct ToldPhone {
    id: String,
    name: String,
    app: AppInfo,
    push_key: Key,
    paired_ms: i64,
    /// It read its code there. Only then does another device take it: two that heard of it from a
    /// third could otherwise go on vouching for each other once that one is gone.
    here: bool,
}

#[derive(Default)]
pub(super) struct Everywhere {
    kept: Mutex<Kept>,
    /// Another device takes a phone now, or does not any more, or this one has a new name.
    changed: watch::Sender<()>,
    /// Held while something another device told is taken in.
    taking: tokio::sync::Mutex<()>,
    /// The latest stamp made here, and those heard from each device.
    stamps: Mutex<(i64, HashMap<String, i64>)>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    /// So that a device that was off meanwhile does not bring a removed phone back.
    gone: BTreeMap<String, i64>,
    /// Which device told of a phone that read no code here.
    via: BTreeMap<String, String>,
    others: BTreeMap<String, Other>,
    /// When the owner chose Apple's key.
    apple_ms: i64,
    /// The device it came from.
    apple_from: Option<String>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Other {
    reach: OtherDevice,
    /// The phones it takes.
    takes: BTreeSet<String>,
}

impl Kept {
    /// Whether anything here came from that device.
    fn has_from(&self, device: &DeviceId) -> bool {
        self.others.contains_key(&device.0)
            || self.apple_from.as_ref() == Some(&device.0)
            || self.via.values().any(|via| *via == device.0)
    }
}

impl Everywhere {
    pub fn load(&self, db: &Connection) -> anyhow::Result<()> {
        *lock(&self.kept) = prefs::get(db, KEPT)?.unwrap_or_default();
        Ok(())
    }

    pub fn changes(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    /// The other devices that take this phone.
    pub fn others(&self, phone: &str) -> Vec<OtherDevice> {
        let kept = lock(&self.kept);
        let others = kept.others.values();
        let taking = others.filter(|other| other.takes.contains(phone));
        taking.map(|other| other.reach.clone()).collect()
    }

    /// When a phone that pairs here now is paired, which is after it was last removed: the clocks
    /// of two devices may differ.
    pub fn paired_at(&self, phone: &str) -> i64 {
        let gone = lock(&self.kept).gone.get(phone).copied();
        gone.map_or(now_ms(), |gone| now_ms().max(gone + 1))
    }

    fn next_stamp(&self) -> i64 {
        let mut stamps = lock(&self.stamps);
        stamps.0 = now_ms().max(stamps.0 + 1);
        stamps.0
    }

    /// `false` when the device has said something newer.
    fn is_latest(&self, device: &DeviceId, stamp: i64) -> bool {
        let mut stamps = lock(&self.stamps);
        let latest = stamps.1.entry(device.0.clone()).or_insert(stamp);
        let is_latest = stamp >= *latest;
        *latest = stamp.max(*latest);
        is_latest
    }
}

impl Phones {
    /// Changes what is kept of it, and saves it as it is by then.
    async fn keep_everywhere(&self, core: &Arc<Core>, change: impl FnOnce(&mut Kept)) {
        change(&mut lock(&self.everywhere.kept));
        let saving = core.clone();
        let saved = core.store.call(move |db| {
            let kept = lock(&saving.phones.everywhere.kept).clone();
            prefs::set(db, KEPT, &kept)
        });
        if let Err(err) = saved.await {
            tracing::error!("saving what other devices say of phones failed: {err:#}");
        }
        self.everywhere.changed.send_replace(());
    }

    /// Who a push from here comes from.
    pub(super) fn sender(&self, core: &Core) -> Sender {
        let id = self.secrets().and_then(|secrets| secrets.link());
        Sender {
            id: id.map(|key| key.public()).unwrap_or_default(),
            name: self.own_name(core),
        }
    }

    /// This device's name, when a phone has several.
    pub(super) fn own_name(&self, core: &Core) -> Option<String> {
        let one_of_many = !lock(&self.everywhere.kept).others.is_empty();
        one_of_many.then(|| core.devices.own_name())
    }

    /// The owner gave this device another name.
    pub(crate) fn renamed(&self) {
        self.everywhere.changed.send_replace(());
    }

    /// A phone read the code here, so it stays when the devices are unpaired.
    pub(super) async fn paired_here(&self, core: &Arc<Core>, phone: &str) {
        self.keep_everywhere(core, |kept| {
            kept.gone.remove(phone);
            kept.via.remove(phone);
        })
        .await;
    }

    /// From here on no device can bring back the phone as it was paired so far.
    pub(super) async fn bury(&self, core: &Arc<Core>, phone: &str) {
        let paired_ms = self.paired_ms(phone).unwrap_or_default();
        self.keep_everywhere(core, |kept| {
            kept.gone
                .insert(phone.to_owned(), now_ms().max(paired_ms + 1));
            kept.via.remove(phone);
        })
        .await;
    }

    pub(super) async fn chose_apple(&self, core: &Arc<Core>) {
        self.keep_everywhere(core, |kept| {
            // The clock of the device the last one came from may be ahead.
            kept.apple_ms = now_ms().max(kept.apple_ms + 1);
            kept.apple_from = None;
        })
        .await;
    }

    fn paired_ms(&self, phone: &str) -> Option<i64> {
        let state = self.lock();
        let known = state.phones.iter().find(|known| known.phone.id == phone);
        known.map(|known| known.phone.paired_ms)
    }

    /// Has every other device that is on hear how things stand, but not the one they came from.
    pub(super) fn tell_others(&self, core: &Arc<Core>, but: Option<&DeviceId>) {
        for device in core.devices.list().devices {
            if device.online && but != Some(&device.id) {
                self.compare(core, device.id);
            }
        }
    }

    /// Tells the device how things stand here, and takes in how they stand there.
    pub(crate) fn compare(&self, core: &Arc<Core>, with: DeviceId) {
        if self.net == PhoneNet::Off {
            return;
        }
        let asking = core.clone();
        self.spawn(async move {
            let phones = &asking.phones;
            // Until they are read this device would say that it takes no phone.
            if phones.secrets().is_none() {
                return;
            }
            let told = phones.to_tell(&asking).await;
            match asking.devices.ask(&with, Ask::Phones(Box::new(told))).await {
                Ok(Answer::Phones(theirs)) => phones.take_in(&asking, &with, *theirs).await,
                // One with an older Feresa knows nothing of it.
                Ok(_) => {}
                Err(err) => tracing::debug!("a device was not told of phones: {err}"),
            }
        });
    }

    /// Answers a device that says how things stand there.
    pub(crate) async fn compared(&self, core: &Arc<Core>, from: &DeviceId, theirs: Told) -> Answer {
        if self.net == PhoneNet::Off || self.secrets().is_none() {
            return Answer::Refused("The other device does not take phones now.".into());
        }
        self.take_in(core, from, theirs).await;
        Answer::Phones(Box::new(self.to_tell(core).await))
    }

    async fn to_tell(&self, core: &Arc<Core>) -> Told {
        let endpoint = self.running.lock().await.endpoint.clone();
        let reach = match endpoint {
            Some(endpoint) => {
                let (relay, addrs) = self.reached_at(&endpoint).await;
                Some(OtherDevice {
                    id: endpoint.id().to_string(),
                    name: core.devices.own_name(),
                    laptop: core.devices.is_laptop(),
                    relay,
                    addrs,
                })
            }
            None => None,
        };
        let secrets = self.secrets();
        let state = self.lock();
        let kept = lock(&self.everywhere.kept);
        let phones = state.phones.iter().filter(|known| known.is_paired());
        let phones = phones.filter_map(|known| {
            Some(ToldPhone {
                id: known.phone.id.clone(),
                name: known.phone.name.clone(),
                app: known.phone.app.clone(),
                push_key: secrets?.push_key(&known.phone.id)?,
                paired_ms: known.phone.paired_ms,
                here: !kept.via.contains_key(&known.phone.id),
            })
        });
        let phones = phones.collect();
        let apple = secrets.and_then(|secrets| secrets.apple());
        Told {
            stamp: self.everywhere.next_stamp(),
            phones,
            gone: kept.gone.clone(),
            apple: apple.map(|key| (key, kept.apple_ms)),
            reach,
            leaving: false,
        }
    }

    async fn take_in(&self, core: &Arc<Core>, from: &DeviceId, theirs: Told) {
        let _taking = self.everywhere.taking.lock().await;
        // It may have been unpaired while this was on its way.
        if !core.devices.is_paired(from) || self.secrets().is_none() {
            return;
        }
        if theirs.leaving {
            self.drop_from(core, from).await;
            return self.tell_others(core, Some(from));
        }
        if !self.everywhere.is_latest(from, theirs.stamp) {
            return;
        }
        let mut news = self.take_apple(core, from, theirs.apple).await;
        for (id, at) in theirs.gone {
            let here = self.paired_ms(&id);
            let known = lock(&self.everywhere.kept).gone.get(&id).copied();
            if here.is_some_and(|paired| paired > at)
                || known.is_some_and(|known| known >= at)
                || !are_short([&id])
            {
                continue;
            }
            self.keep_everywhere(core, |kept| {
                kept.gone.insert(id.clone(), at);
                kept.via.remove(&id);
            })
            .await;
            if here.is_some() {
                report(self.let_go_of(core, &id, None).await.map(drop));
            }
            news = true;
        }
        let mut takes = BTreeSet::new();
        for phone in theirs.phones {
            takes.insert(phone.id.clone());
            news |= phone.here && self.take_phone(core, from, phone).await;
        }
        let before = lock(&self.everywhere.kept).others.get(&from.0).cloned();
        // One whose link is not open yet is reached as before: a phone forgets a device it is no
        // longer told of, and what waits for it.
        let known = before.as_ref().filter(|_| !takes.is_empty());
        let reach = theirs.reach.or(known.map(|other| other.reach.clone()));
        let other = reach.map(|reach| Other { reach, takes });
        if before != other {
            self.keep_everywhere(core, |kept| {
                match other {
                    Some(other) => kept.others.insert(from.0.clone(), other),
                    None => kept.others.remove(&from.0),
                };
            })
            .await;
            // A push names its device once there are several.
            self.tell_pushes();
        }
        if news {
            self.settle(core).await;
            self.announce(core).await;
            self.tell_others(core, Some(from));
        }
    }

    /// Takes the newer of two keys; `true` when that is theirs.
    async fn take_apple(
        &self,
        core: &Arc<Core>,
        from: &DeviceId,
        theirs: Option<(AppleKey, i64)>,
    ) -> bool {
        let Some((key, at_ms)) = theirs else {
            return false;
        };
        let own = self.secrets().and_then(|secrets| secrets.apple());
        let own_ms = lock(&self.everywhere.kept).apple_ms;
        if (own.is_some() && own_ms >= at_ms) || !is_apple_key(&key.pem) {
            return false;
        }
        if own.as_ref() != Some(&key) {
            let taken = key.clone();
            let kept = self
                .keep_secret(move |secrets| secrets.set_apple(taken))
                .await;
            if kept.is_err() {
                report(kept);
                return false;
            }
            self.lock().push_problem = None;
            self.tell_pushes();
        }
        let is_new = own.as_ref() != Some(&key);
        self.keep_everywhere(core, |kept| {
            kept.apple_ms = at_ms;
            if is_new {
                kept.apple_from = Some(from.0.clone());
            }
        })
        .await;
        true
    }

    /// `true` when that says something new of the phone.
    async fn take_phone(&self, core: &Arc<Core>, from: &DeviceId, phone: ToldPhone) -> bool {
        let ToldPhone {
            id,
            name,
            app,
            push_key,
            paired_ms,
            here: _,
        } = phone;
        let gone = lock(&self.everywhere.kept).gone.get(&id).copied();
        if gone.is_some_and(|gone| gone >= paired_ms) || !are_short([&id]) || !is_short(&app) {
            return false;
        }
        let here = {
            let state = self.lock();
            let known = state.phones.iter().find(|known| known.phone.id == id);
            known.map(|known| (known.phone.clone(), known.standing))
        };
        let (push, last_seen_ms) = match here {
            // It is on its way out, and then others hear of that.
            Some((_, Standing::Removing)) => return false,
            Some((own, Standing::Paired)) if own.paired_ms >= paired_ms => return false,
            Some((own, _)) => (own.push, own.last_seen_ms),
            None => (PushSetup::default(), None),
        };
        // Before it is listed, or this device could say meanwhile that it read its code here.
        self.keep_everywhere(core, |kept| {
            kept.gone.remove(&id);
            // Also for one that once read a code here: only its newest pairing counts.
            kept.via.insert(id.clone(), from.0.clone());
        })
        .await;
        let kept = async {
            self.make_link_key().await?;
            let phone = store::Phone {
                id: id.clone(),
                name: pairing::name_of(&name),
                app,
                push,
                paired_ms,
                last_seen_ms,
            };
            self.keep_phone(core, phone, push_key).await
        };
        if let Err(err) = kept.await {
            tracing::error!("keeping a phone of another device failed: {err:#}");
            return false;
        }
        true
    }

    /// Has a device that is about to be unpaired let go of the phones it knows from here.
    pub(crate) async fn say_goodbye(&self, core: &Arc<Core>, to: &DeviceId) {
        let is_on = core.devices.paired(to).is_ok_and(|device| device.online);
        if self.net == PhoneNet::Off || !is_on {
            return;
        }
        let told = Told {
            leaving: true,
            ..Told::default()
        };
        let asked = core.devices.ask(to, Ask::Phones(Box::new(told))).await;
        if let Err(err) = asked {
            tracing::warn!("a device keeps the phones it knows from here: {err}");
        }
    }

    /// The device was unpaired.
    pub(crate) async fn parted(&self, core: &Arc<Core>, from: &DeviceId) {
        if self.net == PhoneNet::Off || self.secrets().is_none() {
            return;
        }
        let _taking = self.everywhere.taking.lock().await;
        self.drop_from(core, from).await;
        // Another one may take a phone that was only known from there.
        self.tell_others(core, None);
    }

    /// A device that is still paired here has unpaired this one, which was out of reach then and
    /// got no goodbye.
    pub(crate) async fn refused(&self, core: &Arc<Core>, by: &DeviceId) {
        if self.net == PhoneNet::Off || self.secrets().is_none() {
            return;
        }
        let _taking = self.everywhere.taking.lock().await;
        // The owner may have paired the two again since.
        let is_on = core.devices.paired(by).is_ok_and(|device| device.online);
        if is_on || !lock(&self.everywhere.kept).has_from(by) {
            return;
        }
        tracing::info!("a device that unpaired this one takes its phones with it");
        self.drop_from(core, by).await;
        self.tell_others(core, None);
    }

    /// Lets go of every phone that is only known from that device, and of its key for pushes.
    async fn drop_from(&self, core: &Arc<Core>, device: &DeviceId) {
        let from_there: Vec<String> = {
            let kept = lock(&self.everywhere.kept);
            let via = kept.via.iter().filter(|(_, via)| **via == device.0);
            via.map(|(phone, _)| phone.clone()).collect()
        };
        for phone in &from_there {
            report(self.let_go_of(core, phone, None).await.map(drop));
        }
        lock(&self.everywhere.stamps).1.remove(&device.0);
        let apple_from = lock(&self.everywhere.kept).apple_from.clone();
        let its_key = apple_from.as_ref() == Some(&device.0);
        if its_key {
            report(self.keep_secret(Secrets::forget_apple).await);
        }
        self.keep_everywhere(core, |kept| {
            if its_key {
                (kept.apple_ms, kept.apple_from) = (0, None);
            }
            kept.others.remove(&device.0);
            kept.via.retain(|_, via| *via != device.0);
        })
        .await;
        self.tell_pushes();
        self.settle(core).await;
        self.announce(core).await;
    }
}

fn report(done: anyhow::Result<()>) {
    if let Err(err) = done {
        tracing::error!("what another device says of phones was not kept: {err:#}");
    }
}
