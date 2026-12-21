//! One task per child between the host and the core: each record goes on the tape, then into the
//! child's channel, and what the core has taken from the channel is reported as Consumed.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use feresa_helper_protocol::{TapeWriter, ToHelper};
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;

use super::{ChildShared, Record, RecordBody};

/// Records waiting in a child's channel for the core.
const CHANNEL: usize = 64;
const CONSUMED_BYTES: usize = 1 << 20;
const CONSUMED_EVERY: Duration = Duration::from_millis(50);
pub(crate) const HELPER_STOPPED: &str = "Feresa's helper stopped.";

pub(crate) enum Event {
    Record(Record),
    /// The host went without a word: the children died with it.
    Lost,
    /// The core left the host on purpose; the children run on.
    Left,
}

pub(crate) struct Delivery {
    events: mpsc::UnboundedSender<Event>,
}

impl Delivery {
    pub(crate) fn push(&self, event: Event) {
        // The task ends after the child's Exit; nothing after that matters.
        let _ = self.events.send(event);
    }
}

/// `after_seq` is the last seq the core already has; anything up to it is dropped.
pub(crate) fn start(
    shared: Arc<ChildShared>,
    tape: Option<TapeWriter>,
    after_seq: u64,
) -> (Delivery, mpsc::Receiver<Record>) {
    let (events, incoming) = mpsc::unbounded_channel();
    let (records, taken) = mpsc::channel(CHANNEL);
    let task = Task {
        shared,
        tape,
        last_seq: after_seq,
        waiting: VecDeque::new(),
        in_channel: VecDeque::new(),
        untold: None,
        untold_bytes: 0,
        told_at: Instant::now()
            .checked_sub(CONSUMED_EVERY)
            .unwrap_or_else(Instant::now),
    };
    tokio::spawn(task.run(incoming, records));
    (Delivery { events }, taken)
}

struct Task {
    shared: Arc<ChildShared>,
    tape: Option<TapeWriter>,
    last_seq: u64,
    /// Received, not yet in the channel.
    waiting: VecDeque<Record>,
    /// Seq and size of each record in the channel, oldest first.
    in_channel: VecDeque<(u64, usize)>,
    /// The last seq taken and not yet reported.
    untold: Option<u64>,
    untold_bytes: usize,
    told_at: Instant,
}

impl Task {
    async fn run(
        mut self,
        mut incoming: mpsc::UnboundedReceiver<Event>,
        records: mpsc::Sender<Record>,
    ) {
        let mut tick = tokio::time::interval(CONSUMED_EVERY);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut open = true;
        let mut taker = true;
        loop {
            if taker {
                self.count_taken(&records);
            }
            if !open && self.waiting.is_empty() {
                break;
            }
            tokio::select! {
                event = incoming.recv(), if open => match event {
                    Some(Event::Record(record)) => open = self.receive(record, taker),
                    Some(Event::Lost) => {
                        self.lost();
                        open = false;
                    }
                    Some(Event::Left) | None => open = false,
                },
                permit = records.reserve(), if !self.waiting.is_empty() => match permit {
                    Ok(permit) => {
                        let record = self.waiting.pop_front().expect("checked not empty");
                        self.in_channel.push_back((record.seq, size(&record)));
                        permit.send(record);
                    }
                    // The core dropped the child; its records still go on the tape.
                    Err(_) => {
                        taker = false;
                        self.waiting.clear();
                        self.in_channel.clear();
                        self.untold = None;
                    }
                },
                _ = tick.tick(), if taker && (!self.in_channel.is_empty() || self.untold.is_some()) => {}
            }
        }
    }

    /// False once the record was the child's last.
    fn receive(&mut self, record: Record, taker: bool) -> bool {
        if record.seq <= self.last_seq {
            tracing::debug!(
                child = self.shared.child,
                seq = record.seq,
                "a record the core already has"
            );
            return true;
        }
        self.last_seq = record.seq;
        if let Some(tape) = &mut self.tape {
            match tape.append(&record) {
                Ok(()) => self.shared.state().taped_through = record.seq,
                // Saved never passes the last record on the tape, so the helper keeps the
                // rest and a replay can still get them.
                Err(err) => {
                    tracing::warn!(child = self.shared.child, %err, "could not add to the tape");
                    self.tape = None;
                }
            }
        }
        let last = matches!(record.body, RecordBody::Exit { .. });
        if last {
            self.tape = None;
            let mut state = self.shared.state();
            state.exit_seq = Some(record.seq);
            state.gone = true;
        }
        if taker {
            self.waiting.push_back(record);
        }
        !last
    }

    fn lost(&mut self) {
        let seq = self.last_seq + 1;
        self.tape = None;
        {
            let mut state = self.shared.state();
            state.exit_seq = Some(seq);
            state.gone = true;
        }
        self.waiting.push_back(Record {
            seq,
            at_ms: now_ms(),
            body: RecordBody::Exit {
                code: None,
                stderr_tail: HELPER_STOPPED.into(),
            },
        });
    }

    /// Moves what the core took off the channel into the next Consumed, and sends it once it
    /// covers `CONSUMED_BYTES` or `CONSUMED_EVERY` has passed since the last.
    fn count_taken(&mut self, records: &mpsc::Sender<Record>) {
        let still_in = records.max_capacity() - records.capacity();
        while self.in_channel.len() > still_in {
            let (seq, bytes) = self.in_channel.pop_front().expect("longer than still_in");
            self.untold = Some(seq);
            self.untold_bytes += bytes;
        }
        let Some(seq) = self.untold else {
            return;
        };
        if self.untold_bytes >= CONSUMED_BYTES || self.told_at.elapsed() >= CONSUMED_EVERY {
            self.shared.send(ToHelper::Consumed {
                child: self.shared.child,
                seq,
            });
            self.untold = None;
            self.untold_bytes = 0;
            self.told_at = Instant::now();
        }
    }
}

fn size(record: &Record) -> usize {
    match &record.body {
        RecordBody::Out { bytes, .. } | RecordBody::In { bytes, .. } => bytes.len(),
        RecordBody::Exit { stderr_tail, .. } => stderr_tail.len(),
        RecordBody::StdinClosed => 0,
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}
