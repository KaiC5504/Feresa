//! The phone's one way out to its devices: they all know it by the same key, so their connections
//! share an endpoint.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};

use iroh::endpoint::presets;
use iroh::{Endpoint, RelayMode, SecretKey};
use tokio::sync::Mutex;

pub struct Door {
    key: SecretKey,
    /// Leaves out relays and lookups, for tests.
    pub local: bool,
    places: AtomicU64,
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    endpoint: Option<Endpoint>,
    /// Counts endpoints, so that one is given up once however many find it dead.
    made: u64,
    /// Devices that want a connection.
    users: HashSet<u64>,
    /// Those that have one.
    connected: HashSet<u64>,
}

impl Door {
    pub fn new(key: SecretKey, local: bool) -> Self {
        Self {
            key,
            local,
            places: AtomicU64::new(0),
            held: Mutex::default(),
        }
    }

    /// What one device goes by here.
    pub fn place(&self) -> u64 {
        self.places.fetch_add(1, Ordering::Relaxed)
    }

    /// The endpoint, and which one it is.
    pub async fn open(&self, place: u64) -> Option<(Endpoint, u64)> {
        let mut held = self.held.lock().await;
        held.users.insert(place);
        if held.endpoint.is_none() {
            let builder = if self.local {
                Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled)
            } else {
                Endpoint::builder(presets::N0)
            };
            held.endpoint = builder.secret_key(self.key.clone()).bind().await.ok();
            held.made += 1;
        }
        held.endpoint.clone().map(|endpoint| (endpoint, held.made))
    }

    /// Which endpoint there is.
    pub async fn made(&self) -> u64 {
        self.held.lock().await.made
    }

    #[cfg(test)]
    pub async fn is_open(&self) -> bool {
        self.held.lock().await.endpoint.is_some()
    }

    pub async fn connected(&self, place: u64, is: bool) {
        let mut held = self.held.lock().await;
        if is {
            held.connected.insert(place);
        } else {
            held.connected.remove(&place);
        }
    }

    /// This device needs no connection now; the last one closes the endpoint.
    pub async fn leave(&self, place: u64) {
        let mut held = self.held.lock().await;
        held.users.remove(&place);
        held.connected.remove(&place);
        if held.users.is_empty() {
            give_up(&mut held);
        }
    }

    /// The sockets of that endpoint are gone.
    pub async fn dead(&self, made: u64) {
        let mut held = self.held.lock().await;
        if held.made == made {
            give_up(&mut held);
        }
    }

    /// The sockets may be what is wrong, unless another device is connected through them.
    pub async fn suspect(&self) {
        let mut held = self.held.lock().await;
        if held.connected.is_empty() {
            give_up(&mut held);
        }
    }
}

/// Closing politely can take seconds, and nothing waits for it.
fn give_up(held: &mut Held) {
    if let Some(endpoint) = held.endpoint.take() {
        tokio::spawn(async move { endpoint.close().await });
    }
}
