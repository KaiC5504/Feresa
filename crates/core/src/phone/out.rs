//! Frames on their way to one phone. A phone that takes them too slowly is let go rather than
//! queued for; it catches up by connecting again.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use feresa_phone_protocol::{Event, PcFrame, encode};
use iroh::endpoint::SendStream;
use tokio::sync::mpsc;

const BEHIND_BYTES: usize = 16 << 20;
const BEHIND_FRAMES: usize = 1024;
const WRITE_WAIT: Duration = Duration::from_secs(30);

/// The phone cannot be told everything any more.
pub(super) struct Behind;

pub(super) struct Out {
    frames: mpsc::Sender<Vec<u8>>,
    unsent: Arc<AtomicUsize>,
}

impl Out {
    /// The sending side, and the writing itself, which ends when that is dropped or the phone
    /// takes no more.
    pub(super) fn open(mut tx: SendStream) -> (Out, impl Future<Output = ()>) {
        let (frames, mut queue) = mpsc::channel::<Vec<u8>>(BEHIND_FRAMES);
        let unsent = Arc::new(AtomicUsize::new(0));
        let left = unsent.clone();
        let writing = async move {
            while let Some(bytes) = queue.recv().await {
                match tokio::time::timeout(WRITE_WAIT, tx.write_all(&bytes)).await {
                    Ok(Ok(())) => left.fetch_sub(bytes.len(), Ordering::Relaxed),
                    Ok(Err(_)) | Err(_) => return,
                };
            }
            let _ = tx.finish();
        };
        (Out { frames, unsent }, writing)
    }

    pub(super) fn unsent(&self) -> usize {
        self.unsent.load(Ordering::Relaxed)
    }

    pub(super) fn event(&self, body: Event) -> Result<(), Behind> {
        self.send(&PcFrame::Event { body })
    }

    pub(super) fn send(&self, frame: &PcFrame) -> Result<(), Behind> {
        let bytes = match encode(frame) {
            Ok(bytes) => bytes,
            Err(err) => {
                tracing::warn!("a phone cannot be told something: {err}");
                return Err(Behind);
            }
        };
        let length = bytes.len();
        if self.unsent.fetch_add(length, Ordering::Relaxed) + length > BEHIND_BYTES {
            return Err(Behind);
        }
        self.frames.try_send(bytes).map_err(|_| Behind)
    }
}
