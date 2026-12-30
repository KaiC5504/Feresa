//! One terminal read for as long as somebody follows it. Nothing is read of the others.

use std::panic::{self, AssertUnwindSafe};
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

    /// Whether it had a shell, which is gone.
    pub(crate) fn has_ended(&self, id: &TerminalId) -> bool {
        self.get(id).is_ok_and(|term| {
            let run = lock(&term.run);
            run.shell.is_none() && run.generation > 0
        })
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
        let kept = self.reading.take().map(|reading| (reading, self.at));
        let term = self.term.clone();
        let started = Instant::now();
        let (reading, at, page) = blocking(move || {
            let more = |at| lock(&term.out).scrollback.after(at).map(str::to_owned);
            let whole = || {
                let out = lock(&term.out);
                (out.scrollback.text(), out.scrollback.end)
            };
            let page =
                |reading: &mut Reading| reading.page(&term.stored.id.0, term.stored.host.is_none());
            let nonce = hook::nonce(&term.stored.id);
            read(kept, more, whole, &nonce, page, size)
        })
        .await?;
        self.took = started.elapsed();
        (self.reading, self.at) = (Some(reading), at);
        Ok(page)
    }
}

/// Goes on from what was `kept`, or reads the whole output when that is not possible. Output that
/// cannot be read at all is passed over, but for the marks in it that still count.
pub(super) fn read(
    kept: Option<(Reading, u64)>,
    more: impl Fn(u64) -> Option<String>,
    whole: impl Fn() -> (String, u64),
    nonce: &str,
    page: impl Fn(&mut Reading) -> TerminalPage,
    size: (u16, u16),
) -> (Reading, u64, TerminalPage) {
    let attempt = |mut reading: Reading, output: &str| {
        let read = panic::catch_unwind(AssertUnwindSafe(|| {
            reading.take(output);
            let page = page(&mut reading);
            (reading, page)
        }));
        if read.is_err() {
            tracing::error!("a terminal's output could not be read");
        }
        read.ok()
    };
    let new = || Reading::new(nonce.to_owned(), size);
    let further = kept.and_then(|(reading, at)| {
        let output = more(at)?;
        let (reading, page) = attempt(reading, &output)?;
        Some((reading, at + output.len() as u64, page))
    });
    further.unwrap_or_else(|| {
        let (output, end) = whole();
        let (reading, page) = attempt(new(), &output).unwrap_or_else(|| {
            let mut reading = new();
            reading.take(&hook::still_count(&output, nonce));
            let page = page(&mut reading);
            (reading, page)
        });
        (reading, end, page)
    })
}

/// A terminal's last use, as far as this core knows.
pub(super) fn used_now(typed: &AtomicI64) {
    typed.store(crate::store::now_ms(), Ordering::Relaxed);
}
