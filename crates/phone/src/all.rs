//! All the devices this phone is paired with. Each has its own pairing, connection and files; here
//! they become one Home, and what is asked of a chat goes to the device it is on.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard};

use feresa_phone_protocol::{HomeSession, OtherDevice, PushSetup};

use crate::device::{Device, Own};
use crate::messages::SavedMessage;
use crate::saved::{self, Pairing};
use crate::state::News;
use crate::{HomeView, LinkPath, LinkState, PairedDevice, PhoneError, Transfer, home, lock};

/// The devices but the first, whose files are in the phone's own folder.
const DEVICES: &str = "devices";

pub struct All {
    dir: PathBuf,
    own: Own,
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    /// The first is always there, paired or not.
    devices: Vec<Arc<Device>>,
    /// The device each chat is on, as notifications said, and when they did.
    said: HashMap<String, (String, i64)>,
    /// There is one more device, or one less.
    changed: bool,
    /// Open chats of devices that went.
    left: Vec<String>,
    /// Each device is being told of it, so none may go before that.
    unpairing: bool,
}

impl All {
    pub fn new(dir: PathBuf, own: Own) -> std::io::Result<Self> {
        let mut devices = vec![Device::new(dir.clone(), &own)?];
        let others = fs::read_dir(dir.join(DEVICES));
        let mut others: Vec<PathBuf> = others
            .into_iter()
            .flatten()
            .flatten()
            .map(|it| it.path())
            .collect();
        others.sort();
        for other in others {
            let device = Device::new(other.clone(), &own)?;
            if device.id().is_some() {
                devices.push(device);
            } else {
                // The app was ended while the pairing did.
                device.finish();
                let _ = fs::remove_dir_all(other);
            }
        }
        drop_copies(&devices);
        pass_old_copies(&devices);
        let all = Self {
            dir,
            own,
            held: Mutex::new(Held {
                devices,
                ..Held::default()
            }),
        };
        all.count();
        Ok(all)
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        lock(&self.held)
    }

    /// The one that is there without a pairing too.
    pub fn first(&self) -> Arc<Device> {
        self.held().devices[0].clone()
    }

    pub fn every(&self) -> Vec<Arc<Device>> {
        self.held().devices.clone()
    }

    pub fn paired(&self) -> Vec<Arc<Device>> {
        let mut devices = self.every();
        devices.retain(|device| device.id().is_some());
        devices
    }

    /// What is said of a device names it from the second one on.
    fn count(&self) {
        let several = self.paired().len() > 1;
        self.own.several.store(several, Ordering::Relaxed);
    }

    /// Those that are paired, or the first when none is.
    fn shown(&self) -> Vec<Arc<Device>> {
        let paired = self.paired();
        match paired.is_empty() {
            true => vec![self.first()],
            false => paired,
        }
    }

    /// The device with that key, or without one the first that is paired.
    pub fn one(&self, id: Option<&str>) -> Result<Arc<Device>, PhoneError> {
        let mut paired = self.paired().into_iter();
        let found = match id {
            Some(id) => paired.find(|device| device.is(id)),
            None => paired.next(),
        };
        found.ok_or(PhoneError::NotPaired)
    }

    /// The device that chat is on, as far as anything here says.
    pub fn with_chat(&self, thread_id: &str) -> Arc<Device> {
        let mut devices = self.shown();
        if devices.len() == 1 {
            return devices.remove(0);
        }
        let said = self.held().said.get(thread_id).cloned();
        let is_said = |device: &Device| said.as_ref().is_some_and(|(id, _)| device.is(id));
        let counts = counts_on(&devices, thread_id);
        if let Some((device, session, told)) = &counts
            && session.moved_to.is_none()
        {
            // A notification can tell of a move before Home here has heard of it.
            let later = said
                .as_ref()
                .is_some_and(|(_, at)| Some(*at) > told.seen_ms);
            let sayer = devices.iter().find(|it| later && is_said(it));
            return sayer.unwrap_or(device).clone();
        }
        let has_newest =
            |device: &Arc<Device>| counts.as_ref().is_some_and(|it| Arc::ptr_eq(&it.0, device));
        let connected = |device: &Device| {
            let link = device.shared.lock().link_state;
            matches!(link, LinkState::Connected { .. })
        };
        let sure = |device: &Arc<Device>| {
            let knows = device.knows(thread_id);
            (
                is_said(device),
                knows,
                has_newest(device),
                connected(device),
            )
        };
        let mut best = devices.remove(0);
        for device in devices {
            if sure(&device) > sure(&best) {
                best = device;
            }
        }
        best
    }

    /// The device the session is on now; `None` when no Home lists it any more.
    pub fn with_session(&self, session_id: &str) -> Option<Arc<Device>> {
        newest_copy(&self.shown(), session_id).map(|(device, ..)| device)
    }

    /// The other devices that still have the files of a session that left them.
    pub fn leftovers(&self, session_id: &str, but: &Arc<Device>) -> Vec<String> {
        let is_left = |it: &HomeSession| it.session_id == session_id && it.moved_to.is_some();
        let others = self.shown().into_iter();
        let others = others.filter(|device| !Arc::ptr_eq(device, but));
        others
            .filter(|device| device.shared.lock().home().iter().any(is_left))
            .filter_map(|device| device.view())
            .map(|device| device.name)
            .collect()
    }

    /// Once a newer copy of a session was seen on another device, an old one does not count again,
    /// also when the newer one is gone.
    pub fn pass_old_copies(&self) {
        pass_old_copies(&self.paired());
    }

    /// Has each message that no device can have yet go to the one its chat's session is on now,
    /// which may have moved since it was written.
    pub fn place_messages(&self) {
        let devices = self.shown();
        let mut to_place = devices.clone();
        to_place.retain(|device| device.shared.lock().is_to_place());
        for from in devices.iter().filter(|_| devices.len() > 1) {
            let unclaimed = from.shared.lock().unclaimed();
            for message in unclaimed {
                let to = self.moved_to(&devices, from, &message);
                // One that cannot go holds up the rest, which keep their order.
                if to.is_some_and(|to| !from.hand_over(&to, message)) {
                    break;
                }
            }
        }
        for device in to_place {
            device.shared.with(|state| state.placed());
        }
    }

    /// Where a message of `from` is to go instead, as a Home says that was told since it was
    /// written. What was known before that led to `from`.
    fn moved_to(
        &self,
        devices: &[Arc<Device>],
        from: &Arc<Device>,
        message: &SavedMessage,
    ) -> Option<Arc<Device>> {
        let thread_id = &message.thread_id;
        let session_id = session_of(devices, thread_id)
            .or_else(|| Some(from.shared.saved_chat(thread_id)?.session_id))?;
        let (device, session, told) = newest_copy(devices, &session_id)?;
        let said = self.held().said.get(thread_id).map(|(_, at_ms)| *at_ms);
        if told.seen_ms < said.max(Some(message.at_ms)) {
            return None;
        }
        let to = match &session.moved_to {
            None => device,
            Some(name) => {
                let is_it = |it: &&Arc<Device>| it.view().is_some_and(|it| it.name == *name);
                devices.iter().find(is_it)?.clone()
            }
        };
        (!Arc::ptr_eq(&to, from)).then_some(to)
    }

    /// The device whose page of the chat is open, else as `with_chat`.
    pub fn with_page(&self, thread_id: &str) -> Arc<Device> {
        let every = self.every().into_iter();
        let mut open = every.filter(|device| device.shared.lock().is_open(thread_id));
        open.next().unwrap_or_else(|| self.with_chat(thread_id))
    }

    /// Closes the chat on every device but this one: its session moved while it was open.
    pub fn leave_elsewhere(&self, device: &Arc<Device>, thread_id: &str) {
        let others = self.every().into_iter();
        for other in others.filter(|it| !Arc::ptr_eq(it, device)) {
            other.shared.with(|state| state.close_chat(thread_id));
        }
    }

    /// `at_ms` is when that was so, without one now.
    pub fn said(&self, thread_id: String, device: String, at_ms: Option<i64>) {
        let at_ms = at_ms.unwrap_or_else(|| self.first().shared.lock().now_ms());
        self.held().said.insert(thread_id, (device, at_ms));
    }

    /// Changes them all with the list locked: a device that is met meanwhile takes after the first.
    pub fn each(&self, change: impl Fn(&Device)) {
        let held = self.held();
        held.devices.iter().for_each(|device| change(device));
    }

    // What the listener is told

    pub fn take_news(&self) -> (Vec<(Arc<Device>, News)>, bool) {
        let mut held = self.held();
        let changed = std::mem::take(&mut held.changed);
        let mut told = Vec::new();
        for device in &held.devices {
            let news = std::mem::take(&mut device.shared.lock().news);
            if news.any() {
                told.push((device.clone(), news));
            }
        }
        (told, changed)
    }

    pub fn take_left(&self) -> Vec<String> {
        std::mem::take(&mut self.held().left)
    }

    pub fn link(&self) -> LinkState {
        let links = self.shown().into_iter();
        let links = links.map(|device| device.shared.lock().link_state);
        links
            .max_by_key(|link| nearness(*link))
            .unwrap_or(LinkState::Unpaired)
    }

    pub fn devices(&self) -> Vec<PairedDevice> {
        let paired = self.paired();
        paired.iter().filter_map(|device| device.view()).collect()
    }

    pub fn home(&self) -> HomeView {
        let shown = self.shown().into_iter();
        let views = shown.map(|device| device.shared.lock().home_view());
        let mut views: Vec<HomeView> = views.collect();
        let devices = self.devices();
        let mut all = views.remove(0);
        if !views.is_empty() {
            all.link = self.link();
            let told = |view: &HomeView| Told {
                current: view.current,
                seen_ms: view.seen_ms,
            };
            let mut homes = vec![(told(&all), std::mem::take(&mut all.sessions))];
            for view in views {
                let told = told(&view);
                all.current |= view.current;
                all.seen_ms = all.seen_ms.max(view.seen_ms);
                all.waiting.extend(view.waiting);
                homes.push((told, view.sessions));
            }
            all.waiting.sort_by_key(|message| message.at_ms);
            let ids = devices.iter().map(|device| device.id.as_str());
            (all.sessions, all.on) = as_one(ids.zip(homes));
            all.sessions.retain(|session| {
                let left = has_left(session, &devices);
                if left {
                    all.on.remove(&session.session_id);
                }
                !left
            });
        }
        all.devices = devices;
        all
    }

    pub fn transfers(&self) -> Vec<Transfer> {
        let shown = self.shown();
        let mut transfers: Vec<Transfer> =
            shown.iter().flat_map(|device| device.transfers()).collect();
        if shown.len() > 1 {
            transfers.sort_by_key(|transfer| std::cmp::Reverse(transfer.at_ms));
        }
        transfers
    }

    // Which devices there are

    /// A device told which others take this phone: new ones are reached from now on, and those
    /// nobody tells of any more are let go.
    pub fn meet(&self, teller: &Device, told: &[OtherDevice]) {
        let Some(by) = teller.id() else {
            return;
        };
        for other in told.iter().filter(|other| other.id != by) {
            match self.one(Some(&other.id)) {
                Ok(known) => known.shared.with(|state| state.hear_of(other, &by)),
                Err(_) => self.add(other, &by),
            }
        }
        let names = |device: &Device| told.iter().any(|other| device.is(&other.id));
        let paired = self.paired().into_iter();
        for device in paired.filter(|device| !names(device)) {
            if !device.keep_tellers(|teller| *teller != by) {
                device.forget();
                self.clear_ended();
            }
        }
    }

    fn add(&self, other: &OtherDevice, by: &str) {
        let dir = self.folder(&other.id);
        let device = match Device::new(dir, &self.own) {
            Ok(device) => device,
            Err(err) => {
                let first = self.first();
                let text = format!("no room for one more device: {}", err.kind());
                first.shared.with(|state| {
                    state.note(feresa_phone_protocol::LogLevel::Error, "link", &text);
                });
                return;
            }
        };
        device.shared.pair(Pairing {
            pc: other.id.clone(),
            relay: other.relay.clone(),
            addrs: other.addrs.clone(),
            name: other.name.clone(),
            laptop: other.laptop,
            via: Some(vec![by.to_owned()]),
        });
        if let Some(push) = self.push_setup() {
            drop(device.shared.with(|state| state.set_push(push)));
        }
        let mut held = self.held();
        device.take_after(&held.devices[0]);
        held.devices.push(device);
        held.changed = true;
        drop(held);
        self.count();
    }

    /// The phone's own, without the card, which is one device's.
    fn push_setup(&self) -> Option<PushSetup> {
        let every = self.every();
        let push = every
            .iter()
            .find_map(|device| device.shared.lock().push_to_save())?;
        Some(PushSetup {
            card: None,
            ..push.setup
        })
    }

    fn folder(&self, id: &str) -> PathBuf {
        saved::named(&self.dir.join(DEVICES), id, "d")
    }

    /// While on, no device goes because the one that told of it did.
    pub fn set_unpairing(&self, on: bool) {
        self.held().unpairing = on;
    }

    /// Ends the pairings that nobody vouches for any more: a phone removed on the device that
    /// read its code is removed on all, and may have to be paired anew from there.
    fn forget_untold(&self) {
        loop {
            let paired = self.paired();
            let ids: Vec<String> = paired.iter().filter_map(|device| device.id()).collect();
            let untold = paired
                .iter()
                .filter(|device| !device.keep_tellers(|teller| ids.contains(teller)));
            let untold: Vec<_> = untold.collect();
            if untold.is_empty() {
                return;
            }
            for device in untold {
                device.forget();
            }
        }
    }

    /// Lets go of devices whose pairing has ended. The first stays, for the next pairing.
    pub fn clear_ended(&self) {
        let unpairing = self.held().unpairing;
        if !unpairing {
            self.forget_untold();
        }
        self.count();
        let ended: Vec<Arc<Device>> = {
            let mut held = self.held();
            let mut at = 0;
            let ended = held.devices.extract_if(.., |device| {
                at += 1;
                at > 1 && device.id().is_none()
            });
            let ended: Vec<_> = ended.collect();
            held.changed |= !ended.is_empty();
            ended
        };
        if ended.is_empty() {
            return;
        }
        for device in ended {
            let left = std::mem::take(&mut device.shared.lock().news.left);
            self.held().left.extend(left);
            device.finish();
            let _ = fs::remove_dir_all(&device.shared.dir);
        }
        // What was newer may have been on one of those.
        self.each(|device| device.shared.with(|state| state.count_all_copies()));
        self.own.stir.send_replace(());
    }

    /// A new pairing starts over: the other devices come back as it tells of them.
    pub fn drop_all_but_first(&self) {
        for device in self.every().iter().skip(1) {
            device.forget();
        }
        self.clear_ended();
    }

    pub fn finish(&self) {
        for device in self.every() {
            device.finish();
        }
    }
}

fn nearness(link: LinkState) -> u8 {
    match link {
        LinkState::Unpaired => 0,
        LinkState::Away => 1,
        LinkState::Connecting => 2,
        LinkState::Connected { path } => match path {
            LinkPath::Relay => 3,
            LinkPath::Internet => 4,
            LinkPath::SameNetwork => 5,
        },
    }
}

/// How fresh what a device told of its Home is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Told {
    /// It tells of every change there.
    pub current: bool,
    pub seen_ms: Option<i64>,
}

/// Whether `new` knows better than `old` where their session is now.
fn is_newer(new: (&HomeSession, Told), old: (&HomeSession, Told)) -> bool {
    let ((new, told), (old, was)) = (new, old);
    if let (Some(new), Some(old)) = (home::epoch(new), home::epoch(old))
        && new != old
    {
        return new > old;
    }
    if new.moved_to.is_some() != old.moved_to.is_some() {
        return old.moved_to.is_some();
    }
    if told.current && was.current {
        // Should both say they have it, the one where it does something is of more use.
        return new.group < old.group;
    }
    told > was
}

/// The sessions of every device in one list, and the device of each. One that moved is on both
/// its devices, and counts where it is now.
fn as_one<'a>(
    homes: impl Iterator<Item = (&'a str, (Told, Vec<HomeSession>))>,
) -> (Vec<HomeSession>, HashMap<String, String>) {
    let mut newest: HashMap<String, (&str, Told, HomeSession)> = HashMap::new();
    for (device, (told, home)) in homes {
        for session in home {
            let known = newest.get(&session.session_id);
            if known.is_none_or(|(_, was, old)| is_newer((&session, told), (old, *was))) {
                newest.insert(session.session_id.clone(), (device, told, session));
            }
        }
    }
    let on = newest.iter();
    let on = on.map(|(id, (device, ..))| (id.clone(), (*device).to_owned()));
    let on = on.collect();
    let mut sessions: Vec<HomeSession> = newest.into_values().map(|(.., it)| it).collect();
    home::sort(&mut sessions);
    (sessions, on)
}

/// Whether the session went to a device that tells of all it has. Listed here still, that device
/// has it no more: it was deleted or archived there.
fn has_left(session: &HomeSession, devices: &[PairedDevice]) -> bool {
    let Some(to) = &session.moved_to else {
        return false;
    };
    let mut there = devices.iter().filter(|it| it.name == *to).peekable();
    there.peek().is_some() && there.all(|device| device.current)
}

/// The app can end after a message is kept at the device it goes to and before it is gone from the
/// one it was for.
fn drop_copies(devices: &[Arc<Device>]) {
    let mut newest: HashMap<String, u32> = HashMap::new();
    let all = devices.iter();
    for message in all.flat_map(|it| it.shared.lock().messages_to_save()) {
        let most = newest.entry(message.send_id).or_default();
        *most = message.handed_over.max(*most);
    }
    for device in devices {
        let unclaimed = device.shared.lock().unclaimed();
        for message in unclaimed {
            if message.handed_over < newest[&message.send_id] {
                drop(device.shared.with(|it| it.give_away(&message.send_id)));
            }
        }
    }
}

fn pass_old_copies(devices: &[Arc<Device>]) {
    let mut newest: HashMap<String, u64> = HashMap::new();
    for device in devices {
        for session in device.shared.lock().home() {
            if let Some(epoch) = home::epoch(session) {
                let most = newest.entry(session.session_id.clone()).or_default();
                *most = epoch.max(*most);
            }
        }
    }
    for device in devices {
        if device.shared.lock().pass_copies_below(&newest) {
            device.shared.unsaved.notify_one();
        }
    }
}

/// The session a chat is in.
fn session_of(devices: &[Arc<Device>], thread_id: &str) -> Option<String> {
    let mut devices = devices.iter();
    devices.find_map(|device| device.shared.lock().session_of(thread_id))
}

/// The newest copy of the session a chat is in, and its device.
fn counts_on(devices: &[Arc<Device>], thread_id: &str) -> Option<(Arc<Device>, HomeSession, Told)> {
    newest_copy(devices, &session_of(devices, thread_id)?)
}

fn newest_copy(devices: &[Arc<Device>], id: &str) -> Option<(Arc<Device>, HomeSession, Told)> {
    let copies = devices.iter().filter_map(|device| {
        let state = device.shared.lock();
        let session = state.counting().find(|it| it.session_id == id)?;
        Some((device.clone(), session.clone(), state.told()))
    });
    copies.reduce(
        |old, new| match is_newer((&new.1, new.2), (&old.1, old.2)) {
            true => new,
            false => old,
        },
    )
}

#[cfg(test)]
mod tests {
    use feresa_phone_protocol::Group;

    use super::*;

    const NOW: Told = Told {
        current: true,
        seen_ms: Some(9),
    };

    fn off(seen_ms: i64) -> Told {
        Told {
            current: false,
            seen_ms: Some(seen_ms),
        }
    }

    fn session(id: &str, moved_to: Option<&str>, epoch: impl Into<Option<u64>>) -> HomeSession {
        HomeSession {
            session_id: id.into(),
            moved_to: moved_to.map(Into::into),
            epoch: epoch.into(),
            ..HomeSession::default()
        }
    }

    /// The device that counts, whichever of the two is first in the list.
    fn counts(pc: (Told, HomeSession), laptop: (Told, HomeSession)) -> String {
        let mut homes = vec![
            ("pc", (pc.0, vec![pc.1])),
            ("laptop", (laptop.0, vec![laptop.1])),
        ];
        let (_, on) = as_one(homes.clone().into_iter());
        homes.reverse();
        let (sessions, turned) = as_one(homes.into_iter());
        assert_eq!((sessions.len(), &on), (1, &turned));
        on["it"].clone()
    }

    #[test]
    fn a_session_that_moved_counts_where_it_is_now() {
        let at = |session, at_ms| HomeSession { at_ms, ..session };
        let pc = vec![
            at(session("went", Some("Laptop"), None), 1),
            at(session("came", None, None), 4),
            at(session("gone", Some("Third"), None), 2),
        ];
        let laptop = vec![
            at(session("went", None, None), 3),
            at(session("came", Some("PC"), None), 1),
        ];
        for turned in [false, true] {
            let mut homes = vec![("pc", (NOW, pc.clone())), ("laptop", (NOW, laptop.clone()))];
            if turned {
                homes.reverse();
            }
            let (sessions, on) = as_one(homes.into_iter());
            let ids: Vec<&str> = sessions.iter().map(|it| it.session_id.as_str()).collect();
            assert_eq!(ids, ["came", "went", "gone"]);
            assert_eq!((on["came"].as_str(), on["went"].as_str()), ("pc", "laptop"));
        }
    }

    #[test]
    fn an_old_copy_from_before_a_move_does_not_count() {
        let here = |epoch| session("it", None, epoch);
        let gone = |to, epoch| session("it", Some(to), epoch);
        for told in [NOW, off(1)] {
            assert_eq!(counts((off(5), here(0)), (told, here(1))), "laptop");
            // It came back, and the laptop has not been heard since.
            assert_eq!(counts((told, here(2)), (off(5), here(1))), "pc");
            assert_eq!(counts((told, here(2)), (off(5), gone("PC", 1))), "pc");
            // It went on to a device not heard yet.
            assert_eq!(
                counts((off(5), here(0)), (told, gone("Third", 2))),
                "laptop"
            );
        }
    }

    #[test]
    fn a_session_on_its_way_counts_where_it_works() {
        let leaves = HomeSession {
            group: Group::Working,
            ..session("it", None, 2)
        };
        let arrives = || session("it", None, 2);
        assert_eq!(counts((NOW, leaves.clone()), (NOW, arrives())), "pc");
        assert_eq!(counts((off(5), leaves), (NOW, arrives())), "laptop");
        let left = session("it", Some("Laptop"), 3);
        assert_eq!(counts((NOW, left), (NOW, arrives())), "laptop");
    }

    #[test]
    fn without_a_number_the_device_heard_last_counts() {
        let here = |epoch: Option<u64>| session("it", None, epoch);
        for epoch in [None, Some(1)] {
            assert_eq!(counts((off(5), here(None)), (NOW, here(epoch))), "laptop");
            assert_eq!(
                counts((off(5), here(None)), (off(6), here(epoch))),
                "laptop"
            );
        }
    }
}
