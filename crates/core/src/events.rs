use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use feresa_protocol::{EventKind, RpcError, ServerFrame};
use serde_json::Value;
use tokio::sync::{Notify, mpsc, watch};
use tokio_tungstenite::tungstenite::{Message, Utf8Bytes};

/// Frames that may wait for one connection. A client this far behind is not reading, and it is
/// closed rather than letting its queue grow without bound or holding back everyone else.
pub(crate) const OUTBOUND_QUEUE: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConnId(pub u64);

/// One client connection; sending to it never waits.
#[derive(Clone)]
pub struct Conn {
    inner: Arc<ConnInner>,
}

struct ConnInner {
    id: ConnId,
    frames: mpsc::Sender<Message>,
    stalled: AtomicBool,
    stall: Notify,
    ending: watch::Sender<bool>,
    hears: fn(&str) -> bool,
}

impl Conn {
    pub fn id(&self) -> ConnId {
        self.inner.id
    }

    pub fn send<E: EventKind>(&self, data: &E::Data) {
        if (self.inner.hears)(E::NAME)
            && let Some(text) = event_text::<E>(data)
        {
            self.push(Message::Text(text));
        }
    }

    pub(crate) fn reply(&self, id: u64, reply: Result<Value, RpcError>) {
        let frame = match reply {
            Ok(result) => ServerFrame::Result { id, result },
            Err(error) => ServerFrame::Error { id, error },
        };
        if let Some(text) = encode(&frame) {
            self.push(Message::Text(text));
        }
    }

    /// Queues `message`; `false` once the connection has fallen behind or gone, and will get
    /// nothing more.
    pub(crate) fn offer(&self, message: Message) -> bool {
        self.push(message);
        !self.inner.stalled.load(Ordering::Relaxed) && !self.inner.frames.is_closed()
    }

    pub(crate) fn push(&self, message: Message) {
        match self.inner.frames.try_send(message) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(_)) => {
                if !self.inner.stalled.swap(true, Ordering::Relaxed) {
                    tracing::warn!(
                        conn = self.inner.id.0,
                        "connection is not reading its frames; closing it"
                    );
                    self.inner.stall.notify_one();
                }
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {}
        }
    }

    /// Completes once the connection is gone.
    pub(crate) async fn gone(&self) {
        self.inner.frames.closed().await;
    }

    /// From now on nothing more is asked on the connection; requests still running go on.
    pub(crate) fn end(&self) {
        self.inner.ending.send_replace(true);
    }

    /// Completes with `end`, for a request that is of no use to anyone else.
    pub(crate) async fn ended(&self) {
        let mut ending = self.inner.ending.subscribe();
        let _ = ending.wait_for(|ending| *ending).await;
    }

    /// Completes once the connection's queue has overflowed.
    pub(crate) async fn stalled(&self) {
        self.inner.stall.notified().await;
    }
}

/// Broadcasts collected inside a database commit; `Core::commit` sends them before the
/// database is free again, so every client sees changes in commit order.
#[derive(Default)]
pub struct Outbox {
    frames: Vec<(&'static str, Utf8Bytes)>,
}

impl Outbox {
    pub fn broadcast<E: EventKind>(&mut self, data: &E::Data) {
        if let Some(text) = event_text::<E>(data) {
            self.frames.push((E::NAME, text));
        }
    }
}

#[derive(Clone, Default)]
pub struct EventBus {
    inner: Arc<BusInner>,
}

type DisconnectHook = Arc<dyn Fn(ConnId) + Send + Sync>;

#[derive(Default)]
struct BusInner {
    next_id: AtomicU64,
    ready: Mutex<HashMap<ConnId, Conn>>,
    disconnect_hooks: Mutex<Vec<DisconnectHook>>,
}

impl EventBus {
    /// Sends to every connection that said hello. `Core::commit` calls it for what it has
    /// saved, so record events cannot overtake each other.
    pub(crate) fn publish(&self, outbox: Outbox) {
        if outbox.frames.is_empty() {
            return;
        }
        let ready = lock(&self.inner.ready);
        for (event, text) in outbox.frames {
            for conn in ready.values().filter(|conn| (conn.inner.hears)(event)) {
                conn.push(Message::Text(text.clone()));
            }
        }
    }

    pub fn on_disconnect(&self, f: impl Fn(ConnId) + Send + Sync + 'static) {
        lock(&self.inner.disconnect_hooks).push(Arc::new(f));
    }

    /// The connection is sent only the events that it `hears`.
    pub(crate) fn open(&self, frames: mpsc::Sender<Message>, hears: fn(&str) -> bool) -> Conn {
        let id = ConnId(self.inner.next_id.fetch_add(1, Ordering::Relaxed));
        Conn {
            inner: Arc::new(ConnInner {
                id,
                frames,
                stalled: AtomicBool::new(false),
                stall: Notify::new(),
                ending: watch::Sender::default(),
                hears,
            }),
        }
    }

    pub(crate) fn said_hello(&self, conn: &Conn) {
        lock(&self.inner.ready).insert(conn.id(), conn.clone());
    }

    pub(crate) fn close(&self, id: ConnId) {
        lock(&self.inner.ready).remove(&id);
        let hooks = lock(&self.inner.disconnect_hooks).clone();
        for hook in hooks {
            hook(id);
        }
    }
}

/// An event encoded once, to offer to several connections.
pub(crate) fn event_frame<E: EventKind>(data: &E::Data) -> Option<Message> {
    event_text::<E>(data).map(Message::Text)
}

fn event_text<E: EventKind>(data: &E::Data) -> Option<Utf8Bytes> {
    match serde_json::to_value(data) {
        Ok(data) => encode(&ServerFrame::Event {
            event: E::NAME.to_owned(),
            data,
        }),
        Err(err) => {
            tracing::error!("cannot encode a {} event: {err}", E::NAME);
            None
        }
    }
}

fn encode(frame: &ServerFrame) -> Option<Utf8Bytes> {
    match serde_json::to_string(frame) {
        Ok(text) => Some(text.into()),
        Err(err) => {
            tracing::error!("cannot encode a frame: {err}");
            None
        }
    }
}

/// The guarded maps stay consistent even if a holder panicked, so a poisoned lock is still usable.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
