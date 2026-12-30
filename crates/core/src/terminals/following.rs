//! One terminal read for as long as somebody follows it. Nothing is read of the others.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use feresa_phone_protocol::TerminalPage;
use feresa_protocol::{RpcError, TerminalId};
use tokio::sync::{oneshot, watch};

use super::reading::Reading;
use super::{Term, Terminals, hook};
use crate::router::blocking;
use crate::{Core, lock};

pub(crate) struct Following {
    term: Arc<Term>,
    moved: watch::Receiver<()>,
    /// Away only while it reads.
    reading: Option<Reading>,
    size: (u16, u16),
    /// How much of the output it has read.
    at: u64,
    /// How long the last reading took.
    pub took: Duration,
}

impl Terminals {
    /// Follows a terminal, which gets a fresh shell when it has had none since the core started, as
    /// it does when it is shown on the PC.
    pub(crate) async fn follow(
        &self,
        core: &Arc<Core>,
        id: &TerminalId,
    ) -> Result<Following, RpcError> {
        let term = self.get(id)?;
        term.load_scrollback().await?;
        if term.restored()
            && let Err(err) = term.start(core, None).await
        {
            tracing::info!(terminal = %id.0, "shown to a phone without a shell: {}", err.message);
        }
        Ok(Following {
            moved: term.moved.subscribe(),
            term,
            reading: None,
            size: (0, 0),
            at: 0,
            took: Duration::ZERO,
        })
    }

    /// Tells when a terminal comes, goes, or gets or loses its shell.
    pub(crate) fn changes(&self) -> watch::Receiver<()> {
        self.changes.subscribe()
    }

    /// The one of these that was typed in last, or else the newest.
    pub(crate) fn used_last(&self, of: &[TerminalId]) -> Option<TerminalId> {
        let registry = lock(&self.registry);
        let used = |id: &&TerminalId| {
            let term = registry.get(*id)?;
            let typed = term.typed_ms.load(Ordering::Relaxed);
            Some((typed.max(term.stored.created_ms), &term.stored.id.0))
        };
        of.iter().max_by_key(used).cloned()
    }

    /// Puts what a phone types in line: what to wait for before it, and what to drop once it is
    /// typed.
    pub(crate) fn typing_turn(&self) -> (Option<oneshot::Receiver<()>>, oneshot::Sender<()>) {
        let (typed, over) = oneshot::channel();
        (lock(&self.typed).replace(over), typed)
    }

    /// Whether its shell is gone and typing in it is what starts another.
    pub(crate) fn has_ended(&self, id: &TerminalId) -> bool {
        self.get(id)
            .is_ok_and(|term| term.exited() && !term.restored())
    }
}

impl Following {
    pub fn id(&self) -> &TerminalId {
        &self.term.stored.id
    }

    /// Waits until there is more to read.
    pub async fn changed(&mut self) {
        // Fails only when the sender is gone, and `self` holds it.
        let _ = self.moved.changed().await;
    }

    /// What there is to show now.
    pub async fn page(&mut self) -> Result<TerminalPage, RpcError> {
        self.moved.borrow_and_update();
        let size = lock(&self.term.run).size;
        let kept = self.reading.take().filter(|_| size == self.size);
        let (term, at) = (self.term.clone(), self.at);
        let started = Instant::now();
        let (reading, at, page) = blocking(move || {
            let (more, end) = {
                let out = lock(&term.out);
                let more = kept.is_some().then(|| out.scrollback.after(at)).flatten();
                (more.map(str::to_owned), out.scrollback.end)
            };
            let (mut reading, more, end) = match (kept, more) {
                (Some(reading), Some(more)) => (reading, more, end),
                // Too much came since, or the lines are laid out anew: from the start.
                _ => {
                    let out = lock(&term.out);
                    let nonce = hook::nonce(&term.stored.id);
                    let reading = Reading::new(nonce, size);
                    (reading, out.scrollback.text(), out.scrollback.end)
                }
            };
            reading.take(&more);
            let page = reading.page(&term.stored.id.0, term.stored.host.is_none());
            (reading, end, page)
        })
        .await?;
        self.took = started.elapsed();
        (self.reading, self.size, self.at) = (Some(reading), size, at);
        Ok(page)
    }
}

/// A terminal's last use, as far as this core knows.
pub(super) fn used_now(typed: &AtomicI64) {
    typed.store(crate::store::now_ms(), Ordering::Relaxed);
}
