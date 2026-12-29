//! Rebuilding a chat's feed from its child's records after a core swap, and telling apart what
//! the saved chat already shows from what happened after its save.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::error::Error;
use std::fmt;
use std::mem::discriminant;

use feresa_helper_protocol::{Record, RecordBody};
use feresa_protocol::ItemId;

use super::control;
use super::feed::{Feed, InTag, Outgoing, Position, SpawnTag, TaggedInput};
use super::map::Effect;
use crate::driver::Input;
use crate::process::Exit;

#[derive(Debug)]
pub struct Replayed {
    /// Ready to carry on live from the record after the last one given.
    pub feed: Feed,
    /// Effects of the records the saved chat already reflects.
    pub silent: Vec<Effect>,
    /// The messages the child was given and had not started on as the chat was saved, oldest first.
    /// What it started on later, `live` says.
    pub given: Vec<ItemId>,
    /// Effects of the records after the save, in order.
    pub live: Vec<Effect>,
    /// Replies the child has not had, oldest first: to be written before anything else.
    pub unsent: Vec<Outgoing>,
    pub stdin_closed: bool,
    /// The exit and its record's time, when the child has exited.
    pub exit: Option<(Exit, i64)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplayFailure {
    /// The records do not run from seq 1 without a hole.
    Gap { expected: u64, found: u64 },
    /// The save point does not fall where the records say it can, or the records do not fit
    /// together: an input the save counts never reached the child, or a Write was cut short.
    Misaligned,
    /// This feed does not make the Write the record holds, however it is worded.
    Diverged { seq: u64 },
    /// Not a chat tag this build can read.
    BadTag,
}

impl fmt::Display for ReplayFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReplayFailure::Gap { expected, found } => {
                write!(f, "record {expected} is missing; {found} came instead")
            }
            ReplayFailure::Misaligned => {
                f.write_str("the records and the save point do not fit together")
            }
            ReplayFailure::Diverged { seq } => {
                write!(f, "record {seq} is not what this build would have written")
            }
            ReplayFailure::BadTag => f.write_str("the child's tag cannot be read"),
        }
    }
}

impl Error for ReplayFailure {}

/// Runs `records`, every one the child has made from seq 1, through a fresh feed. `saved` is
/// the position the chat's last save reflects.
///
/// Stdout goes in in order, and each of the user's inputs goes in where the core stood when it
/// made it, so the feed numbers its Writes as the old core's did. Replies are never taken from
/// the record: the feed makes them again from the lines that caused them, and only those the
/// record lacks are left to send.
pub fn replay(
    tag: &SpawnTag,
    records: &[Record],
    saved: Position,
) -> Result<Replayed, ReplayFailure> {
    if !tag.readable() {
        return Err(ReplayFailure::BadTag);
    }
    let book = Book::read(records, saved)?;
    let by_user = |echo: &&Echo| matches!(echo.tag, InTag::Input { .. });
    let mut walk = Walk {
        so_far: Replayed {
            feed: Feed::new(&tag.start, &tag.prefix),
            silent: Vec::new(),
            given: Vec::new(),
            live: Vec::new(),
            unsent: Vec::new(),
            stdin_closed: book.stdin_closed,
            exit: None,
        },
        saved,
        echoes: &book.echoes,
        inputs: book.echoes.iter().filter(by_user).collect(),
        live: false,
    };

    walk.at(saved.writes >= 1)?;
    let init = walk.so_far.feed.initialize();
    walk.made(init)?;
    for &(seq, at_ms, offset, bytes) in &book.outs {
        walk.inputs_at(offset)?;
        walk.at(seq <= saved.seq)?;
        let fed = walk.so_far.feed.out(seq, at_ms, bytes);
        walk.effects(fed.effects);
        for reply in fed.replies {
            walk.made(reply)?;
        }
    }
    walk.inputs_at(book.out_end)?;
    if !walk.inputs.is_empty() {
        return Err(ReplayFailure::Misaligned);
    }
    if let Some((seq, at_ms, exit)) = book.exit {
        walk.at(seq <= saved.seq)?;
        if !walk.live {
            // The exit empties the child's queue.
            walk.so_far.given = walk.so_far.feed.unread();
        }
        let effects = walk.so_far.feed.exited(seq, at_ms);
        walk.effects(effects);
        walk.so_far.exit = Some((exit, at_ms));
    }
    if !walk.live {
        walk.cross()?;
    }
    let mut replayed = walk.so_far;
    if let Some(echo) = book.echoes.get(replayed.feed.position().writes as usize) {
        return Err(ReplayFailure::Diverged { seq: echo.seq() });
    }
    replayed.feed.seen(records.len() as u64);
    Ok(replayed)
}

/// One Write as the record holds it, rejoined from the In records it was split over.
struct Echo<'a> {
    after: u64,
    tag: InTag,
    /// Each piece with its record's seq; never empty.
    pieces: Vec<(u64, &'a [u8])>,
}

impl Echo<'_> {
    fn seq(&self) -> u64 {
        self.pieces[0].0
    }

    fn bytes(&self) -> Cow<'_, [u8]> {
        match self.pieces.as_slice() {
            [(_, piece)] => Cow::Borrowed(piece),
            pieces => Cow::Owned(
                pieces
                    .iter()
                    .flat_map(|(_, piece)| *piece)
                    .copied()
                    .collect(),
            ),
        }
    }

    /// The seq of the first record that does not hold its share of `bytes`.
    fn differs(&self, bytes: &[u8]) -> Option<u64> {
        let mut from = 0;
        for &(seq, piece) in &self.pieces {
            let to = from + piece.len();
            if bytes.get(from..to) != Some(piece) {
                return Some(seq);
            }
            from = to;
        }
        let (last, _) = self.pieces[self.pieces.len() - 1];
        (from != bytes.len()).then_some(last)
    }

    /// Whether the child was given `bytes`, or the same thing as another build words it. What it
    /// was given stands: ending a working agent over the wording would only lose its work.
    fn stands_for(&self, bytes: &[u8]) -> Result<(), ReplayFailure> {
        match self.differs(bytes) {
            Some(seq) if !control::says_the_same(&self.bytes(), bytes) => {
                Err(ReplayFailure::Diverged { seq })
            }
            _ => Ok(()),
        }
    }
}

/// The records sorted out: stdout in order, every Write the child was given, and its end.
#[derive(Default)]
struct Book<'a> {
    /// Each Out as seq, time, offset and bytes.
    outs: Vec<(u64, i64, u64, &'a [u8])>,
    out_end: u64,
    /// Write `n` at `n - 1`.
    echoes: Vec<Echo<'a>>,
    stdin_closed: bool,
    /// Seq, time and the exit.
    exit: Option<(u64, i64, Exit)>,
}

impl<'a> Book<'a> {
    fn read(records: &'a [Record], saved: Position) -> Result<Book<'a>, ReplayFailure> {
        let mut book = Book::default();
        // A Write whose last piece has not come yet, with its tag as written.
        let mut open: Option<(Echo<'a>, &'a str)> = None;
        let mut saved_out = 0;
        for (i, record) in records.iter().enumerate() {
            let expected = i as u64 + 1;
            if record.seq != expected {
                return Err(ReplayFailure::Gap {
                    expected,
                    found: record.seq,
                });
            }
            let before_save = record.seq <= saved.seq;
            match &record.body {
                RecordBody::Out { offset, bytes } => {
                    if *offset != book.out_end {
                        return Err(ReplayFailure::Misaligned);
                    }
                    book.out_end += bytes.len() as u64;
                    if before_save {
                        saved_out = book.out_end;
                    }
                    book.outs.push((record.seq, record.at_ms, *offset, bytes));
                }
                RecordBody::In {
                    after,
                    tag,
                    last,
                    bytes,
                } => {
                    let mut echo = match open.take() {
                        Some((echo, open_tag)) if open_tag == tag && echo.after == *after => echo,
                        Some(_) => return Err(ReplayFailure::Misaligned),
                        None => {
                            let decoded = InTag::decode(tag)
                                .ok_or(ReplayFailure::Diverged { seq: record.seq })?;
                            // Writes are echoed in the order they were made, and the core had
                            // made every Write it had the echo of.
                            let n = decoded.n();
                            if n != book.echoes.len() as u64 + 1 || before_save && n > saved.writes
                            {
                                return Err(ReplayFailure::Misaligned);
                            }
                            Echo {
                                after: *after,
                                tag: decoded,
                                pieces: Vec::new(),
                            }
                        }
                    };
                    echo.pieces.push((record.seq, bytes));
                    if *last {
                        book.echoes.push(echo);
                    } else {
                        open = Some((echo, tag));
                    }
                }
                RecordBody::StdinClosed => book.stdin_closed = true,
                RecordBody::Exit { code, stderr_tail } => {
                    if book.exit.is_some() {
                        return Err(ReplayFailure::Misaligned);
                    }
                    let exit = Exit {
                        code: *code,
                        stderr_tail: stderr_tail.clone(),
                    };
                    book.exit = Some((record.seq, record.at_ms, exit));
                }
            }
        }
        // Every Out the core had received went to its line splitter.
        if open.is_some() || saved.seq > records.len() as u64 || saved_out != saved.out_bytes {
            return Err(ReplayFailure::Misaligned);
        }
        Ok(book)
    }
}

struct Walk<'a> {
    so_far: Replayed,
    saved: Position,
    echoes: &'a [Echo<'a>],
    /// The echoes of the user's inputs the feed has not had, in order.
    inputs: VecDeque<&'a Echo<'a>>,
    /// Past the save point.
    live: bool,
}

impl Walk<'_> {
    /// Called before each step: the saved steps come first, and the feed crosses into the live
    /// ones exactly at the save point.
    fn at(&mut self, saved: bool) -> Result<(), ReplayFailure> {
        match (saved, self.live) {
            (true, true) => Err(ReplayFailure::Misaligned),
            (false, false) => self.cross(),
            _ => Ok(()),
        }
    }

    fn cross(&mut self) -> Result<(), ReplayFailure> {
        let at = self.so_far.feed.position();
        if at.out_bytes != self.saved.out_bytes || at.writes != self.saved.writes {
            return Err(ReplayFailure::Misaligned);
        }
        self.live = true;
        self.so_far.given.extend(self.so_far.feed.unread());
        Ok(())
    }

    fn effects(&mut self, effects: Vec<Effect>) {
        if self.live {
            self.so_far.live.extend(effects);
        } else {
            self.so_far.silent.extend(effects);
        }
    }

    /// A Write the feed makes by itself: the child had it when the record holds it, and it is
    /// still to send when not.
    fn made(&mut self, outgoing: Outgoing) -> Result<(), ReplayFailure> {
        let Some(echo) = self.echoes.get(outgoing.tag.n() as usize - 1) else {
            self.so_far.unsent.push(outgoing);
            return Ok(());
        };
        let same_kind = discriminant(&echo.tag) == discriminant(&outgoing.tag);
        if !same_kind || echo.after != outgoing.after {
            return Err(ReplayFailure::Diverged { seq: echo.seq() });
        }
        echo.stands_for(&outgoing.bytes)
    }

    /// Gives the feed the user's inputs made when the core had used `offset` stdout bytes.
    fn inputs_at(&mut self, offset: u64) -> Result<(), ReplayFailure> {
        while let Some(echo) = self.inputs.pop_front_if(|echo| echo.after <= offset) {
            // Made in the middle of an Out record, where no core ever stood.
            if echo.after < offset {
                return Err(ReplayFailure::Misaligned);
            }
            let InTag::Input { n, input } = &echo.tag else {
                unreachable!("only inputs are listed")
            };
            self.at(*n <= self.saved.writes)?;
            let diverged = ReplayFailure::Diverged { seq: echo.seq() };
            let by_interrupt = matches!(input, TaggedInput::SendNow { .. })
                && control::is_interrupt(&echo.bytes());
            let (effects, outgoing) = if by_interrupt {
                self.so_far.feed.send_now_by_interrupt(input.clone())
            } else {
                let input = input
                    .clone()
                    .into_input(&echo.bytes())
                    .ok_or(diverged.clone())?;
                if self.live
                    && let Input::Send { item_id, .. } = &input
                {
                    self.so_far.given.push(item_id.clone());
                }
                self.so_far.feed.input(input)
            };
            if outgoing.tag.n() != *n {
                return Err(diverged);
            }
            echo.stands_for(&outgoing.bytes)?;
            self.effects(effects);
        }
        Ok(())
    }
}
