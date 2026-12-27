//! All the devices this phone is paired with. Each has its own pairing, connection and files; here
//! they become one Home, and what is asked of a chat goes to the device it is on.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use feresa_phone_protocol::{HomeSession, OtherDevice, PushSetup};

use crate::device::{Device, Knows, Own};
use crate::saved::{self, Pairing};
use crate::state::News;
use crate::{HomeView, LinkPath, LinkState, PairedDevice, PhoneError, Transfer, home};

/// The devices but the first, whose files are in the phone's own folder.
const DEVICES: &str = "devices";

pub struct All {
    dir: PathBuf,
    own: Own,
    held: Mutex<Held>,
}

struct Held {
    /// The first is always there, paired or not.
    devices: Vec<Arc<Device>>,
    /// The app is on screen.
    front: bool,
    log: Option<(bool, String)>,
    into: Option<String>,
    keeps_moving: bool,
    /// The device each chat is on, as notifications said.
    said: HashMap<String, String>,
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
        let all = Self {
            dir,
            own,
            held: Mutex::new(Held {
                devices,
                front: false,
                log: None,
                into: None,
                keeps_moving: false,
                said: HashMap::new(),
                changed: false,
                left: Vec::new(),
                unpairing: false,
            }),
        };
        all.count();
        Ok(all)
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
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
        let is_said = |device: &Device| said.as_ref().is_some_and(|id| device.is(id));
        let connected = |device: &Device| {
            let link = device.shared.lock().link_state;
            matches!(link, LinkState::Connected { .. })
        };
        let sure = |device: &Arc<Device>| {
            let knows = device.knows(thread_id);
            let first = knows == Knows::Lists;
            (first, is_said(device), knows, connected(device))
        };
        let mut best = devices.remove(0);
        for device in devices {
            if sure(&device) > sure(&best) {
                best = device;
            }
        }
        best
    }

    /// The device whose page of the chat is open, else as `with_chat`.
    pub fn with_page(&self, thread_id: &str) -> Arc<Device> {
        let every = self.every().into_iter();
        let mut open = every.filter(|device| device.has_open(thread_id));
        open.next().unwrap_or_else(|| self.with_chat(thread_id))
    }

    pub fn said(&self, thread_id: String, device: String) {
        self.held().said.insert(thread_id, device);
    }

    pub fn set_front(&self, front: bool) -> Vec<Arc<Device>> {
        let mut held = self.held();
        held.front = front;
        held.devices.clone()
    }

    pub fn set_log(&self, on: bool, version: &str) {
        let mut held = self.held();
        held.log = Some((on, version.to_owned()));
        for device in &held.devices {
            device.keep_log(on, version.to_owned());
        }
    }

    pub fn receive_into(&self, folder: &str) {
        let mut held = self.held();
        held.into = Some(folder.to_owned());
        for device in &held.devices {
            device.receive_into(folder.to_owned());
        }
    }

    pub fn keep_moving(&self, on: bool) {
        let mut held = self.held();
        held.keeps_moving = on;
        for device in &held.devices {
            device.keep_moving(on);
        }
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
        let mut views: Vec<HomeView> = self.shown().iter().map(|device| device.home()).collect();
        let devices = self.devices();
        let mut all = views.remove(0);
        if !views.is_empty() {
            all.link = self.link();
            all.current |= views.iter().any(|view| view.current);
            all.seen_ms = all
                .seen_ms
                .max(views.iter().filter_map(|it| it.seen_ms).max());
            all.waiting.extend(
                views
                    .iter_mut()
                    .flat_map(|it| std::mem::take(&mut it.waiting)),
            );
            all.waiting.sort_by_key(|message| message.at_ms);
            let first = std::mem::take(&mut all.sessions);
            let rest = views.into_iter().map(|view| view.sessions);
            let ids = devices.iter().map(|device| device.id.as_str());
            (all.sessions, all.on) = as_one(ids.zip([first].into_iter().chain(rest)));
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
                Ok(known) => known.hear_of(other, &by),
                Err(_) => self.add(other, &by),
            }
        }
        let names = |device: &Device| told.iter().any(|other| device.is(&other.id));
        let paired = self.paired().into_iter();
        for device in paired.filter(|device| !names(device)) {
            if !device.is_still_told_of(&by) {
                self.drop_one(&device);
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
        device.pair_as(Pairing {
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
        if let Some((on, version)) = &held.log {
            device.keep_log(*on, version.clone());
        }
        if let Some(into) = &held.into {
            device.receive_into(into.clone());
        }
        if held.keeps_moving {
            device.keep_moving(true);
        }
        if held.front {
            device.to_front();
        }
        held.devices.push(device);
        held.changed = true;
        drop(held);
        self.count();
    }

    /// The phone's own, without the card, which is one device's.
    fn push_setup(&self) -> Option<PushSetup> {
        let every = self.every();
        let push = every.iter().find_map(|device| device.push_setup())?;
        Some(PushSetup { card: None, ..push })
    }

    fn folder(&self, id: &str) -> PathBuf {
        saved::named(&self.dir.join(DEVICES), id, "d")
    }

    /// Ends the pairing with one device, on this side only.
    fn drop_one(&self, device: &Arc<Device>) {
        device.forget();
        self.clear_ended();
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
            let untold = paired.iter().filter(|device| !device.has_teller(&ids));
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

/// The sessions of every device in one list, and the device of each. One that moved is on both
/// its devices, and counts where it is now.
fn as_one<'a>(
    homes: impl Iterator<Item = (&'a str, Vec<HomeSession>)>,
) -> (Vec<HomeSession>, HashMap<String, String>) {
    let mut sessions: Vec<HomeSession> = Vec::new();
    let mut on: HashMap<String, String> = HashMap::new();
    for (device, home) in homes {
        for session in home {
            let there = sessions
                .iter_mut()
                .find(|it| it.session_id == session.session_id);
            let id = session.session_id.clone();
            match there {
                Some(there) if there.moved_to.is_some() => *there = session,
                Some(_) => continue,
                None => sessions.push(session),
            }
            on.insert(id, device.to_owned());
        }
    }
    home::sort(&mut sessions);
    (sessions, on)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_that_moved_counts_where_it_is_now() {
        let session = |id: &str, moved_to: Option<&str>, at_ms| HomeSession {
            session_id: id.into(),
            moved_to: moved_to.map(Into::into),
            at_ms,
            ..HomeSession::default()
        };
        let pc = vec![
            session("went", Some("Laptop"), 1),
            session("came", None, 4),
            session("gone", Some("Third"), 2),
        ];
        let laptop = vec![session("went", None, 3), session("came", Some("PC"), 1)];
        for turned in [false, true] {
            let mut homes = vec![("pc", pc.clone()), ("laptop", laptop.clone())];
            if turned {
                homes.reverse();
            }
            let (sessions, on) = as_one(homes.into_iter());
            let ids: Vec<&str> = sessions.iter().map(|it| it.session_id.as_str()).collect();
            assert_eq!(ids, ["came", "went", "gone"]);
            assert_eq!((on["came"].as_str(), on["went"].as_str()), ("pc", "laptop"));
        }
    }
}
