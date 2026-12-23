//! Rebuilding a chat's feed from its child's records after a core swap, and telling apart what
//! the saved chat already shows from what happened after its save.

use std::borrow::Cow;
use std::error::Error;
use std::fmt;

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
    let mut walk = Walk {
        feed: Feed::new(&tag.start, &tag.prefix),
        saved,
        echoes: &book.echoes,
        inputs: book
            .echoes
            .iter()
            .filter(|echo| matches!(echo.tag, InTag::Input { .. }))
            .collect(),
        next_input: 0,
        live: false,
        silent: Vec::new(),
        given: Vec::new(),
        live_effects: Vec::new(),
        unsent: Vec::new(),
    };

    walk.at(saved.writes >= 1)?;
    let init = walk.feed.initialize();
    walk.made(init)?;
    for &(seq, at_ms, offset, bytes) in &book.outs {
        walk.inputs_at(offset)?;
        walk.at(seq <= saved.seq)?;
        let fed = walk.feed.out(seq, at_ms, bytes);
        walk.effects(fed.effects);
        for reply in fed.replies {
            walk.made(reply)?;
        }
    }
    walk.inputs_at(book.out_end)?;
    if walk.next_input < walk.inputs.len() {
        return Err(ReplayFailure::Misaligned);
    }
    if let Some((seq, at_ms, _)) = book.exit {
        walk.at(seq <= saved.seq)?;
        if !walk.live {
            // The exit empties the child's queue.
            walk.given = walk.feed.unread();
        }
        let effects = walk.feed.exited(seq, at_ms);
        walk.effects(effects);
    }
    if !walk.live {
        walk.cross()?;
    }
    if let Some(echo) = book.echoes.get(walk.feed.position().writes as usize) {
        return Err(ReplayFailure::Diverged { seq: echo.seq() });
    }
    walk.feed.seen(records.len() as u64);

    let Walk {
        feed,
        silent,
        given,
        live_effects,
        unsent,
        ..
    } = walk;
    Ok(Replayed {
        feed,
        silent,
        given,
        live: live_effects,
        unsent,
        stdin_closed: book.stdin_closed,
        exit: book.exit.map(|(_, at_ms, exit)| (exit, at_ms)),
    })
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
        let mut book = Book {
            outs: Vec::new(),
            out_end: 0,
            echoes: Vec::new(),
            stdin_closed: false,
            exit: None,
        };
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
    feed: Feed,
    saved: Position,
    echoes: &'a [Echo<'a>],
    /// The echoes of the user's inputs, in order.
    inputs: Vec<&'a Echo<'a>>,
    next_input: usize,
    /// Past the save point.
    live: bool,
    silent: Vec<Effect>,
    given: Vec<ItemId>,
    live_effects: Vec<Effect>,
    unsent: Vec<Outgoing>,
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
        let at = self.feed.position();
        if at.out_bytes != self.saved.out_bytes || at.writes != self.saved.writes {
            return Err(ReplayFailure::Misaligned);
        }
        self.live = true;
        self.given.extend(self.feed.unread());
        Ok(())
    }

    fn effects(&mut self, effects: Vec<Effect>) {
        if self.live {
            self.live_effects.extend(effects);
        } else {
            self.silent.extend(effects);
        }
    }

    /// A Write the feed makes by itself: the child had it when the record holds it, and it is
    /// still to send when not.
    fn made(&mut self, outgoing: Outgoing) -> Result<(), ReplayFailure> {
        let Some(echo) = self.echoes.get(outgoing.tag.n() as usize - 1) else {
            self.unsent.push(outgoing);
            return Ok(());
        };
        let same_kind = matches!(
            (&echo.tag, &outgoing.tag),
            (InTag::Init { .. }, InTag::Init { .. }) | (InTag::Reply { .. }, InTag::Reply { .. })
        );
        if !same_kind || echo.after != outgoing.after {
            return Err(ReplayFailure::Diverged { seq: echo.seq() });
        }
        echo.stands_for(&outgoing.bytes)
    }

    /// Gives the feed the user's inputs made when the core had used `offset` stdout bytes.
    fn inputs_at(&mut self, offset: u64) -> Result<(), ReplayFailure> {
        while let Some(&echo) = self.inputs.get(self.next_input) {
            if echo.after > offset {
                break;
            }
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
                self.feed.send_now_by_interrupt(input.clone())
            } else {
                let input = input
                    .clone()
                    .into_input(&echo.bytes())
                    .ok_or(diverged.clone())?;
                if self.live
                    && let Input::Send { item_id, .. } = &input
                {
                    self.given.push(item_id.clone());
                }
                self.feed.input(input)
            };
            if outgoing.tag.n() != *n {
                return Err(diverged);
            }
            echo.stands_for(&outgoing.bytes)?;
            self.effects(effects);
            self.next_input += 1;
        }
        Ok(())
    }
}
