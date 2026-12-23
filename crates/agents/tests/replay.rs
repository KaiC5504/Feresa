//! A chat's child as the helper keeps it: the recordings in `tests/fixtures` go through `Feed`
//! as records, cut and echoed the way the helper would, and `replay` must rebuild each run from
//! those records, split exactly at any save point into what the saved chat shows already and
//! what came after it.

mod common;

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Instant;

use feresa_agents::claude::control::{self, DENIED};
use feresa_agents::claude::map::{Effect, Mapper};
use feresa_agents::claude::{
    Feed, InTag, Outgoing, Position, ReplayFailure, Replayed, SpawnTag, TaggedInput, replay,
};
use feresa_agents::{Input, ThreadStart};
use feresa_helper_protocol::{MAX_OUT, MAX_WRITE_TAG, Record, RecordBody};
use feresa_protocol::{Decision, ImageInput, ItemId, ThreadEvent, ThreadState};
use serde_json::{Value, json};

use common::{all_fixtures, host_input, learn_ids, records, spec_from_args, with_our_ids};

/// One process of a recording, from its spawn.
#[derive(Clone)]
struct Segment {
    start: ThreadStart,
    prefix: String,
    lines: Vec<common::Record>,
}

fn meta(line: &common::Record) -> Value {
    serde_json::from_str(&line.line).unwrap()
}

fn segments(name: &str) -> Vec<Segment> {
    let mut segments: Vec<(u64, Segment)> = Vec::new();
    for line in records(name) {
        if line.dir == "meta" && meta(&line)["event"] == "spawn" {
            let args: Vec<String> = serde_json::from_value(meta(&line)["args"].clone()).unwrap();
            let segment = Segment {
                start: spec_from_args(&args),
                prefix: format!("{name}-{}", line.proc_id),
                lines: Vec::new(),
            };
            segments.push((line.proc_id, segment));
        } else if let Some((_, segment)) = segments
            .iter_mut()
            .rev()
            .find(|(proc_id, _)| *proc_id == line.proc_id)
        {
            segment.lines.push(line);
        }
    }
    segments.into_iter().map(|(_, segment)| segment).collect()
}

fn text_turn() -> Segment {
    segments("text-turn.jsonl").remove(0)
}

/// How a run's records are cut.
#[derive(Debug, Clone, Copy)]
struct Cuts {
    /// The most stdout bytes in one Out record.
    out: usize,
    /// The most bytes in one In record; every piece of a Write but its last has `last: false`.
    echo: usize,
    /// Out records made between a Write and its echo.
    echo_delay: usize,
    /// Writes from this number on never reach the helper, as when the core died.
    lost_from: u64,
}

/// Lines cut in many places, every split Write echoed in pieces and late.
const FINE: Cuts = Cuts {
    out: 7,
    echo: 5,
    echo_delay: 2,
    lost_from: u64::MAX,
};

/// Coarser, for running a replay at every point a save can happen.
const SPLITS: Cuts = Cuts {
    out: 4096,
    echo: 1024,
    echo_delay: 2,
    lost_from: u64::MAX,
};

const SMALL: Cuts = Cuts {
    out: 64,
    echo: 16,
    echo_delay: 3,
    lost_from: u64::MAX,
};

/// A point where the driver marks its position: after every record and every input.
#[derive(Debug, Clone, Copy)]
struct Mark {
    position: Position,
    /// Effects before it.
    effects: usize,
}

/// A straight live run of one process through `Feed`, and the records a helper kept of it.
struct Run {
    tag: SpawnTag,
    records: Vec<Record>,
    effects: Vec<Effect>,
    writes: Vec<Outgoing>,
    marks: Vec<Mark>,
    state: ThreadState,
    end: Position,
    exited: bool,
}

impl Run {
    fn record(&mut self, at_ms: i64, body: RecordBody) -> u64 {
        let seq = self.records.len() as u64 + 1;
        self.records.push(Record { seq, at_ms, body });
        seq
    }

    fn take(&mut self, effects: Vec<Effect>) {
        apply(&mut self.state, &effects);
        self.effects.extend(effects);
    }

    fn echo_of(&self, n: u64) -> &Record {
        self.records
            .iter()
            .find(|r| matches!(&r.body, RecordBody::In { tag, last: true, .. } if InTag::decode(tag).unwrap().n() == n))
            .unwrap()
    }
}

fn apply(state: &mut ThreadState, effects: &[Effect]) {
    for effect in effects {
        if let Effect::Event(event) = effect {
            let seq = state.seq + 1;
            state.apply(seq, event).unwrap();
        }
    }
}

/// The core's side of a run, with the helper's record keeping folded in.
struct Live {
    feed: Feed,
    run: Run,
    cuts: Cuts,
    offset: u64,
    at_ms: i64,
    /// Writes not echoed yet, with the Out records still to come before each.
    echoes: VecDeque<(usize, Outgoing)>,
}

impl Live {
    fn new(segment: &Segment, cuts: Cuts) -> Live {
        let mut live = Live {
            feed: Feed::new(&segment.start, &segment.prefix),
            run: Run {
                tag: SpawnTag::new("thread-1", &segment.prefix, segment.start.clone()),
                records: Vec::new(),
                effects: Vec::new(),
                writes: Vec::new(),
                marks: Vec::new(),
                state: ThreadState::default(),
                end: Position::default(),
                exited: false,
            },
            cuts,
            offset: 0,
            at_ms: 0,
            echoes: VecDeque::new(),
        };
        live.mark();
        live
    }

    fn mark(&mut self) {
        self.run.marks.push(Mark {
            position: self.feed.position(),
            effects: self.run.effects.len(),
        });
    }

    fn write(&mut self, outgoing: Outgoing) {
        assert_eq!(outgoing.tag.n(), self.run.writes.len() as u64 + 1);
        self.run.writes.push(outgoing.clone());
        if outgoing.tag.n() < self.cuts.lost_from {
            self.echoes.push_back((self.cuts.echo_delay, outgoing));
        }
    }

    fn input(&mut self, effects: Vec<Effect>, outgoing: Outgoing) {
        assert_eq!(outgoing.after, self.offset);
        self.run.take(effects);
        self.write(outgoing);
        self.mark();
        self.release(false);
    }

    fn out(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(self.cuts.out) {
            let body = RecordBody::Out {
                offset: self.offset,
                bytes: chunk.to_vec(),
            };
            let seq = self.run.record(self.at_ms, body);
            self.offset += chunk.len() as u64;
            let fed = self.feed.out(seq, self.at_ms, chunk);
            assert!(!fed.effects.iter().any(|e| matches!(e, Effect::Write(_))));
            self.run.take(fed.effects);
            for reply in fed.replies {
                assert_eq!(reply.after, self.offset);
                self.write(reply);
            }
            self.mark();
            for (left, _) in self.echoes.iter_mut() {
                *left = left.saturating_sub(1);
            }
            self.release(false);
        }
    }

    fn release(&mut self, all: bool) {
        while self
            .echoes
            .front()
            .is_some_and(|(left, _)| all || *left == 0)
        {
            let (_, write) = self.echoes.pop_front().unwrap();
            let tag = write.tag.encode();
            let pieces: Vec<&[u8]> = if write.bytes.is_empty() {
                vec![&[]]
            } else {
                write.bytes.chunks(self.cuts.echo).collect()
            };
            let count = pieces.len();
            for (i, piece) in pieces.into_iter().enumerate() {
                let body = RecordBody::In {
                    after: write.after,
                    tag: tag.clone(),
                    last: i + 1 == count,
                    bytes: piece.to_vec(),
                };
                let seq = self.run.record(self.at_ms, body);
                self.feed.seen(seq);
                self.mark();
            }
        }
    }

    fn stdin_closed(&mut self) {
        self.release(true);
        let seq = self.run.record(self.at_ms, RecordBody::StdinClosed);
        self.feed.seen(seq);
        self.mark();
    }

    fn exit(&mut self, code: Option<i64>) {
        self.release(true);
        let body = RecordBody::Exit {
            code: code.map(|c| c as i32),
            stderr_tail: String::new(),
        };
        let seq = self.run.record(self.at_ms, body);
        let effects = self.feed.exited(seq, self.at_ms);
        assert!(!effects.iter().any(|e| matches!(e, Effect::Write(_))));
        self.run.take(effects);
        self.run.exited = true;
        self.mark();
    }

    fn finish(mut self) -> Run {
        self.release(true);
        self.run.end = self.feed.position();
        self.run
    }
}

fn lines_of(bytes: &[u8]) -> Vec<Value> {
    bytes
        .split(|&b| b == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect()
}

fn run(segment: &Segment, cuts: Cuts) -> Run {
    let mut live = Live::new(segment, cuts);
    // The driver starts every process with it, whether or not the recording has it.
    let init = live.feed.initialize();
    live.input(Vec::new(), init.clone());
    let mut our_ids = HashMap::new();
    for (n, line) in segment.lines.iter().enumerate() {
        live.at_ms = line.ts;
        match line.dir.as_str() {
            "in" => {
                let recorded: Value = serde_json::from_str(&line.line).unwrap();
                let outgoing = if recorded["request"]["subtype"] == "initialize" {
                    init.clone()
                } else if let Some(input) = host_input(&recorded, &live.run.state, n) {
                    let (effects, outgoing) = live.feed.input(input);
                    live.input(effects, outgoing.clone());
                    outgoing
                } else {
                    continue;
                };
                learn_ids(&recorded, &lines_of(&outgoing.bytes), &mut our_ids);
            }
            "out" => {
                let bytes = format!("{}\n", with_our_ids(&line.line, &our_ids));
                live.out(bytes.as_bytes());
            }
            "meta" => match meta(line)["event"].as_str() {
                Some("stdin_closed") => live.stdin_closed(),
                Some("exit" | "killed") => live.exit(meta(line)["code"].as_i64()),
                _ => {}
            },
            _ => {}
        }
    }
    live.finish()
}

/// The mapper alone over whole lines, as the driver ran it before records: its effects without
/// writes, and the lines it wrote.
fn reference(segment: &Segment) -> (Vec<Effect>, Vec<Value>) {
    let mut mapper = Mapper::new(&segment.start, &segment.prefix);
    let mut state = ThreadState::default();
    let mut effects = Vec::new();
    let mut written = Vec::new();
    let mut our_ids = HashMap::new();
    let mut take = |out: Vec<Effect>, state: &mut ThreadState| {
        apply(state, &out);
        let mut lines = Vec::new();
        for effect in out {
            match effect {
                Effect::Write(line) => lines.push(serde_json::from_str::<Value>(&line).unwrap()),
                other => effects.push(other),
            }
        }
        written.extend(lines.iter().cloned());
        lines
    };
    let init = take(vec![Effect::Write(mapper.initialize())], &mut state);
    for (n, line) in segment.lines.iter().enumerate() {
        match line.dir.as_str() {
            "in" => {
                let recorded: Value = serde_json::from_str(&line.line).unwrap();
                let lines = if recorded["request"]["subtype"] == "initialize" {
                    init.clone()
                } else if let Some(input) = host_input(&recorded, &state, n) {
                    let out = mapper.input(input);
                    take(out, &mut state)
                } else {
                    continue;
                };
                learn_ids(&recorded, &lines, &mut our_ids);
            }
            "out" => {
                let out = mapper.line(&with_our_ids(&line.line, &our_ids), line.ts);
                take(out, &mut state);
            }
            "meta" if matches!(meta(line)["event"].as_str(), Some("exit" | "killed")) => {
                let out = mapper.exited(line.ts);
                take(out, &mut state);
            }
            _ => {}
        }
    }
    (effects, written)
}

/// Equal effects, or a panic that names the first difference rather than printing them all.
fn same(got: &[Effect], want: &[Effect], what: &str) {
    if got != want {
        let at = got
            .iter()
            .zip(want)
            .position(|(a, b)| a != b)
            .unwrap_or(got.len().min(want.len()));
        panic!(
            "{what}: {} effects against {}, first difference at {at}:\n got {:?}\nwant {:?}",
            got.len(),
            want.len(),
            got.get(at),
            want.get(at)
        );
    }
}

fn replayed(run: &Run, saved: Position, what: &str) -> Replayed {
    replay(&run.tag, &run.records, saved).unwrap_or_else(|e| panic!("{what} at {saved:?}: {e}"))
}

#[test]
fn every_recording_replays_through_feed_with_identical_effects_and_writes() {
    let mut runs = 0;
    for name in all_fixtures() {
        for segment in segments(&name) {
            let (effects, written) = reference(&segment);
            let run = run(&segment, FINE);
            same(&run.effects, &effects, &format!("{name}: the feed"));
            let fed: Vec<Value> = run.writes.iter().flat_map(|w| lines_of(&w.bytes)).collect();
            assert_eq!(fed, written, "{name}: the feed's writes");

            let rebuilt = replayed(&run, Position::default(), &name);
            assert!(rebuilt.silent.is_empty(), "{name}");
            same(&rebuilt.live, &run.effects, &format!("{name}: the replay"));
            assert!(rebuilt.unsent.is_empty(), "{name}: {:?}", rebuilt.unsent);
            assert_eq!(rebuilt.feed.position(), run.end, "{name}");
            assert_eq!(rebuilt.exit.is_some(), run.exited, "{name}");
            runs += 1;
        }
    }
    assert!(runs >= 40, "only {runs} processes were run");
}

#[test]
fn every_split_point_gives_the_straight_run() {
    // Each save point replays its whole process, so the points are shared out over threads.
    const SHARE: usize = 16;
    let runs: Vec<(String, Run)> = all_fixtures()
        .into_iter()
        .flat_map(|name| {
            segments(&name)
                .into_iter()
                .map(move |segment| (name.clone(), run(&segment, SPLITS)))
        })
        .collect();
    let shares: Vec<(&str, &Run, &[Mark])> = runs
        .iter()
        .flat_map(|(name, run)| {
            run.marks
                .chunks(SHARE)
                .map(move |marks| (name.as_str(), run, marks))
        })
        .collect();
    let next = AtomicUsize::new(0);
    let threads = thread::available_parallelism().map_or(4, |n| n.get());
    thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(&(name, run, marks)) =
                    shares.get(next.fetch_add(1, Ordering::Relaxed))
                {
                    // The saved chat: every event before the save point.
                    let mut stored = ThreadState::default();
                    let mut stored_effects = 0;
                    for mark in marks {
                        apply(&mut stored, &run.effects[stored_effects..mark.effects]);
                        stored_effects = mark.effects;
                        let what = format!("{name} saved at {:?}", mark.position);
                        let rebuilt = replayed(run, mark.position, &what);
                        same(&rebuilt.silent, &run.effects[..mark.effects], &what);
                        same(&rebuilt.live, &run.effects[mark.effects..], &what);
                        assert!(rebuilt.unsent.is_empty(), "{what}: {:?}", rebuilt.unsent);
                        assert_eq!(rebuilt.feed.position(), run.end, "{what}");
                        let mut state = stored.clone();
                        apply(&mut state, &rebuilt.live);
                        assert_eq!(state.items, run.state.items, "{what}");
                        assert_eq!(state.meta, run.state.meta, "{what}");
                        assert_eq!(state.status, run.state.status, "{what}");
                    }
                }
            });
        }
    });
    let splits: usize = runs.iter().map(|(_, run)| run.marks.len()).sum();
    assert!(splits > 2000, "only {splits} save points were tried");
}

#[test]
fn a_line_split_across_records_joins_like_a_live_read() {
    let mut segment = text_turn();
    let at = segment
        .lines
        .iter()
        .position(|l| l.dir == "out" && l.line.contains("\"text_delta\""))
        .unwrap();
    // One text piece of 5 MiB, with two- and three-byte characters for the cuts to land in.
    let mut line: Value = serde_json::from_str(&segment.lines[at].line).unwrap();
    line["event"]["delta"]["text"] = "é ✓ word ".repeat((5 << 20) / 12).into();
    segment.lines[at].line = line.to_string();
    let cuts = Cuts {
        out: MAX_OUT,
        echo: usize::MAX,
        echo_delay: 0,
        lost_from: u64::MAX,
    };
    let (effects, written) = reference(&segment);
    let run = run(&segment, cuts);
    same(&run.effects, &effects, "the feed");
    let fed: Vec<Value> = run.writes.iter().flat_map(|w| lines_of(&w.bytes)).collect();
    assert_eq!(fed, written);
    let full = run
        .records
        .iter()
        .filter(|r| matches!(&r.body, RecordBody::Out { bytes, .. } if bytes.len() == MAX_OUT))
        .count();
    assert!(full >= 80, "the line took only {full} full records");

    // Saved part way through the line: none of it is in the chat yet.
    let inside = run
        .marks
        .iter()
        .find(|m| m.position.out_bytes > 2 << 20)
        .unwrap();
    let rebuilt = replayed(&run, inside.position, "inside the line");
    same(&rebuilt.silent, &run.effects[..inside.effects], "silent");
    same(&rebuilt.live, &run.effects[inside.effects..], "live");
}

#[test]
fn a_reply_already_sent_is_not_sent_again() {
    let run = run(&text_turn(), SMALL);
    let reply = run
        .writes
        .iter()
        .find(|w| matches!(w.tag, InTag::Reply { .. }))
        .unwrap();
    let n = reply.tag.n();
    let made = run
        .marks
        .iter()
        .position(|m| m.position.writes == n)
        .unwrap();
    assert!(run.echo_of(n).seq > run.marks[made].position.seq);
    // Saved before the line that made it, after it was made but not echoed yet, and after.
    for mark in &run.marks[made - 1..] {
        let rebuilt = replayed(&run, mark.position, "text-turn");
        assert!(rebuilt.unsent.is_empty(), "{:?}", rebuilt.unsent);
        assert_eq!(rebuilt.feed.position().writes, run.end.writes);
    }
}

#[test]
fn a_missing_reply_is_sent() {
    let straight = run(&text_turn(), SMALL);
    let n = straight
        .writes
        .iter()
        .find(|w| matches!(w.tag, InTag::Reply { .. }))
        .unwrap()
        .tag
        .n();
    assert!(
        straight.writes[n as usize..]
            .iter()
            .all(|w| matches!(w.tag, InTag::Reply { .. })),
        "only replies may follow, for every save point below to stand"
    );
    // The core made the reply and died before the helper had it.
    let lost = run(
        &text_turn(),
        Cuts {
            lost_from: n,
            ..SMALL
        },
    );
    assert!(lost.records.iter().all(|r| match &r.body {
        RecordBody::In { tag, .. } => InTag::decode(tag).unwrap().n() < n,
        _ => true,
    }));
    let missing: Vec<Outgoing> = lost.writes[n as usize - 1..].to_vec();
    let from = lost
        .marks
        .iter()
        .rposition(|m| m.position.writes < n)
        .unwrap();
    for mark in &lost.marks[from..] {
        let rebuilt = replayed(&lost, mark.position, "text-turn");
        assert_eq!(rebuilt.unsent, missing, "saved at {:?}", mark.position);
        same(&rebuilt.live, &lost.effects[mark.effects..], "live");
    }
}

#[test]
fn an_init_the_helper_never_had_is_sent() {
    let segment = text_turn();
    let tag = SpawnTag::new("thread-1", &segment.prefix, segment.start.clone());
    let init = Feed::new(&segment.start, &segment.prefix).initialize();
    // Saved after it was made, and before.
    for writes in [1, 0] {
        let saved = Position {
            writes,
            ..Position::default()
        };
        let rebuilt = replay(&tag, &[], saved).unwrap();
        assert_eq!(rebuilt.unsent, std::slice::from_ref(&init));
        assert_eq!(rebuilt.feed.position().writes, 1);
    }
}

#[test]
fn a_tampered_write_diverges() {
    let cuts = Cuts {
        echo: usize::MAX,
        ..SMALL
    };
    let run = run(&text_turn(), cuts);
    let kinds: [fn(&InTag) -> bool; 3] = [
        |tag| matches!(tag, InTag::Init { .. }),
        |tag| matches!(tag, InTag::Input { .. }),
        |tag| matches!(tag, InTag::Reply { .. }),
    ];
    for kind in kinds {
        let mut records = run.records.clone();
        let at = records
            .iter()
            .position(|r| matches!(&r.body, RecordBody::In { tag, .. } if kind(&InTag::decode(tag).unwrap())))
            .unwrap();
        let RecordBody::In { bytes, .. } = &mut records[at].body else {
            unreachable!()
        };
        let mut line: Value = serde_json::from_slice(bytes).unwrap();
        for id in ["/uuid", "/request_id", "/response/request_id"] {
            if let Some(id) = line.pointer_mut(id) {
                *id = "another".into();
            }
        }
        *bytes = format!("{line}\n").into_bytes();
        assert_eq!(
            replay(&run.tag, &records, Position::default()).err(),
            Some(ReplayFailure::Diverged {
                seq: records[at].seq
            })
        );
    }
}

/// An update must not end a working agent because the new build words a line differently.
#[test]
fn a_write_another_build_worded_differently_still_replays() {
    let cuts = Cuts {
        echo: usize::MAX,
        ..SMALL
    };
    let run = run(&text_turn(), cuts);
    let mut records = run.records.clone();
    let mut reworded = 0;
    for record in &mut records {
        let RecordBody::In { bytes, .. } = &mut record.body else {
            continue;
        };
        let Ok(mut line) = serde_json::from_slice::<Value>(bytes) else {
            continue;
        };
        if let Some(request) = line.get_mut("request") {
            request["another_builds"] = "field".into();
            request.as_object_mut().unwrap().remove("hooks");
        } else if let Some(answer) = line.pointer_mut("/response/response") {
            answer["another_builds"] = "field".into();
        } else {
            continue;
        }
        *bytes = format!("{line}\n").into_bytes();
        reworded += 1;
    }
    assert!(reworded >= 2, "only {reworded} writes were reworded");
    let rebuilt = replay(&run.tag, &records, Position::default()).unwrap();
    assert!(rebuilt.unsent.is_empty());
    same(&rebuilt.live, &run.effects, "reworded");
}

#[test]
fn a_gap_in_the_seqs_fails() {
    let run = run(&text_turn(), SMALL);
    let mut records = run.records.clone();
    records.remove(10);
    assert_eq!(
        replay(&run.tag, &records, Position::default()).err(),
        Some(ReplayFailure::Gap {
            expected: 11,
            found: 12
        })
    );
    assert_eq!(
        replay(&run.tag, &run.records[1..], Position::default()).err(),
        Some(ReplayFailure::Gap {
            expected: 1,
            found: 2
        })
    );
}

#[test]
fn an_input_echoed_after_the_save_seq_is_still_silent() {
    let run = run(&text_turn(), SMALL);
    let n = run
        .writes
        .iter()
        .find(|w| {
            matches!(
                w.tag,
                InTag::Input {
                    input: TaggedInput::Send { .. },
                    ..
                }
            )
        })
        .unwrap()
        .tag
        .n();
    // Saved right after the message was written, before the helper echoed it.
    let mark = run.marks.iter().find(|m| m.position.writes == n).unwrap();
    assert!(run.echo_of(n).seq > mark.position.seq + 1);
    let rebuilt = replayed(&run, mark.position, "text-turn");
    let started = |effects: &[Effect]| {
        effects
            .iter()
            .any(|e| matches!(e, Effect::Event(ThreadEvent::TurnStarted { .. })))
    };
    assert!(started(&rebuilt.silent));
    assert!(!started(&rebuilt.live));
    same(&rebuilt.silent, &run.effects[..mark.effects], "silent");
    same(&rebuilt.live, &run.effects[mark.effects..], "live");
}

#[test]
fn an_input_lost_before_the_save_fails() {
    let straight = run(&text_turn(), SMALL);
    let n = straight
        .writes
        .iter()
        .find(|w| matches!(w.tag, InTag::Input { .. }))
        .unwrap()
        .tag
        .n();
    let lost = run(
        &text_turn(),
        Cuts {
            lost_from: n,
            ..SMALL
        },
    );
    let after = lost.marks.iter().find(|m| m.position.writes == n).unwrap();
    assert_eq!(
        replay(&lost.tag, &lost.records, after.position).err(),
        Some(ReplayFailure::Misaligned)
    );
    // Saved before it, the chat never had it: nothing to fall back for.
    let before = lost.marks.iter().rfind(|m| m.position.writes < n).unwrap();
    assert!(replay(&lost.tag, &lost.records, before.position).is_ok());
}

#[test]
fn a_save_point_the_records_cannot_hold_is_misaligned() {
    let run = run(&text_turn(), SMALL);
    let mark = run.marks[run.marks.len() / 2];
    let inside_a_record = Position {
        out_bytes: mark.position.out_bytes + 3,
        ..mark.position
    };
    let past_the_records = Position {
        seq: run.end.seq + 1,
        ..run.end
    };
    let more_writes = Position {
        writes: mark.position.writes + 1,
        ..mark.position
    };
    for saved in [inside_a_record, past_the_records, more_writes] {
        assert_eq!(
            replay(&run.tag, &run.records, saved).err(),
            Some(ReplayFailure::Misaligned),
            "{saved:?}"
        );
    }
    let mut terminal = run.tag.clone();
    terminal.kind = "terminal".into();
    let mut newer = run.tag.clone();
    newer.format += 1;
    for tag in [terminal, newer] {
        assert_eq!(
            replay(&tag, &run.records, Position::default()).err(),
            Some(ReplayFailure::BadTag)
        );
    }
}

#[test]
fn tags_read_back_and_stay_small() {
    let tag = SpawnTag::new("thread-1", "p1", ThreadStart::default());
    assert_eq!(SpawnTag::decode(&tag.encode().unwrap()), Some(tag.clone()));
    assert_eq!(
        SpawnTag::decode(r#"{"kind":"terminal","terminal_id":"t1"}"#),
        None
    );
    let mut newer: Value = serde_json::to_value(&tag).unwrap();
    newer["format"] = 2.into();
    newer["added"] = "later".into();
    assert_eq!(SpawnTag::decode(&newer.to_string()), None);
    // A field a later build adds to the start is ignored, and one it lacks has its default.
    let mut older: Value = serde_json::to_value(&tag).unwrap();
    older["start"]
        .as_object_mut()
        .unwrap()
        .remove("continue_interrupted");
    older["start"]["added"] = true.into();
    assert_eq!(SpawnTag::decode(&older.to_string()), Some(tag));

    let images = vec![ImageInput {
        media_type: "image/png".into(),
        data_base64: "iVBOR".repeat(2000),
    }];
    let send = Input::Send {
        item_id: ItemId("u1".into()),
        text: "what is this?".into(),
        images,
        uuid: "uuid-1".into(),
    };
    let tagged = TaggedInput::of(&send).unwrap();
    let written = format!(
        "{}\n",
        control::user_message("uuid-1", "what is this?", &[])
    );
    assert!(tagged.clone().into_input(written.as_bytes()).is_some());
    let line = match &send {
        Input::Send {
            uuid, text, images, ..
        } => control::user_message(uuid, text, images),
        _ => unreachable!(),
    };
    assert_eq!(
        tagged.clone().into_input(line.as_bytes()),
        Some(send.clone())
    );
    let other_uuid = control::user_message("uuid-2", "what is this?", &[]);
    assert_eq!(tagged.into_input(other_uuid.as_bytes()), None);

    let question = json!({"questions": [{"question": "Which?"}, {"question": "Why?"}]});
    let long = "because ".repeat(1000);
    let answers = vec![vec!["A".to_string(), "B".to_string()], vec![long.clone()]];
    let answer = control::reply(
        "req-1",
        control::allow(&control::with_answers(&question, &answers), None),
    );
    let input = Input::Question {
        item_id: ItemId("q1".into()),
        answers: answers.clone(),
    };
    let tagged = TaggedInput::of(&input).unwrap();
    let encoded = InTag::Input {
        n: 7,
        input: tagged.clone(),
    }
    .encode();
    assert!(encoded.len() < MAX_WRITE_TAG, "{} bytes", encoded.len());
    assert_eq!(tagged.into_input(answer.as_bytes()), Some(input));
    let short = Input::Question {
        item_id: ItemId("q1".into()),
        answers: vec![vec!["A, with a comma".into()]],
    };
    let tagged = TaggedInput::of(&short).unwrap();
    assert!(matches!(
        tagged,
        TaggedInput::Question {
            answers: Some(_),
            ..
        }
    ));
    assert_eq!(tagged.into_input(b""), Some(short));

    let feedback = "Not like this. ".repeat(500);
    let plan = Input::Plan {
        item_id: ItemId("p1".into()),
        approve: false,
        feedback: Some(feedback.clone()),
    };
    let tagged = TaggedInput::of(&plan).unwrap();
    assert!(
        InTag::Input {
            n: 1,
            input: tagged.clone()
        }
        .encode()
        .len()
            < MAX_WRITE_TAG
    );
    let denied = control::reply("req-2", control::deny(&feedback));
    assert_eq!(tagged.clone().into_input(denied.as_bytes()), Some(plan));
    let plain = control::reply("req-2", control::deny(DENIED));
    assert!(matches!(
        tagged.into_input(plain.as_bytes()),
        Some(Input::Plan { approve: false, .. })
    ));

    for input in [
        Input::Stop,
        Input::StopTask {
            task_id: "task-1".into(),
        },
        Input::SendNow {
            item_id: ItemId("u2".into()),
        },
        Input::Approval {
            item_id: ItemId("a1".into()),
            decision: Decision::AllowedForSession,
        },
        Input::SetModel {
            model: "opus".into(),
            effort: Some("high".into()),
        },
        Input::SetMode {
            mode: "plan".into(),
        },
        Input::RemoteControl { enabled: true },
        Input::ContextUsage,
    ] {
        let tag = InTag::Input {
            n: 3,
            input: TaggedInput::of(&input).unwrap(),
        };
        let InTag::Input { input: back, .. } = InTag::decode(&tag.encode()).unwrap() else {
            unreachable!()
        };
        assert_eq!(back.into_input(b""), Some(input));
    }
    assert_eq!(TaggedInput::of(&Input::Kill), None);
    for tag in [InTag::Init { n: 1 }, InTag::Reply { n: 9 }] {
        assert_eq!(InTag::decode(&tag.encode()), Some(tag));
    }
    assert_eq!(InTag::decode("not a tag"), None);
}

/// `cargo test -p feresa-agents --release --test replay -- --ignored replay_speed`
#[test]
#[ignore = "a measurement, run in release"]
fn replay_speed() {
    const SIZE: u64 = 100 << 20;
    let mut largest = segments("timing.jsonl");
    largest.sort_by_key(|s| s.lines.iter().map(|l| l.line.len()).sum::<usize>());
    let one = largest.pop().unwrap();
    let initialize = |l: &common::Record| l.dir == "in" && l.line.contains("\"initialize\"");
    let body: Vec<common::Record> = one
        .lines
        .iter()
        .filter(|l| l.dir != "meta" && !initialize(l))
        .cloned()
        .collect();
    let first: Vec<common::Record> = one
        .lines
        .iter()
        .filter(|l| initialize(l))
        .cloned()
        .collect();
    let per_copy: u64 = body
        .iter()
        .filter(|l| l.dir == "out")
        .map(|l| l.line.len() as u64 + 1)
        .sum();
    let mut segment = Segment {
        lines: first,
        ..one.clone()
    };
    for _ in 0..SIZE.div_ceil(per_copy) {
        segment.lines.extend(body.iter().cloned());
    }
    let cuts = Cuts {
        out: MAX_OUT,
        echo: usize::MAX,
        echo_delay: 0,
        lost_from: u64::MAX,
    };
    let run = run(&segment, cuts);
    let saved = run.marks[run.marks.len() * 9 / 10].position;
    let started = Instant::now();
    let rebuilt = replay(&run.tag, &run.records, saved).unwrap();
    let took = started.elapsed();
    let megabytes = run.end.out_bytes as f64 / (1 << 20) as f64;
    let per_100 = took.as_secs_f64() * 100.0 / megabytes;
    println!(
        "replayed {megabytes:.0} MB in {} records in {took:.2?}: {per_100:.2} s per 100 MB",
        run.records.len()
    );
    assert!(rebuilt.unsent.is_empty());
    assert!(per_100 < 1.0, "{per_100:.2} s per 100 MB");
}

/// A tape holds each message with the item it is for, and Claude Code's word on it.
#[test]
fn a_replay_names_the_messages_claude_had_not_started_on_by_the_save() {
    let whole = Cuts {
        out: usize::MAX,
        echo: usize::MAX,
        echo_delay: 0,
        lost_from: u64::MAX,
    };
    let mut seen = Vec::new();
    for name in [
        "followup-queued.jsonl",
        "followup-midturn.jsonl",
        "stop.jsonl",
    ] {
        let run = run(&segments(name).remove(0), whole);
        for mark in &run.marks {
            let mut unread: Vec<(String, ItemId)> = Vec::new();
            for record in &run.records {
                match &record.body {
                    RecordBody::In { tag, .. } => {
                        if let InTag::Input {
                            input: TaggedInput::Send { item_id, uuid },
                            ..
                        } = InTag::decode(tag).unwrap()
                        {
                            unread.push((uuid, item_id));
                        }
                    }
                    RecordBody::Out { bytes, .. } if record.seq <= mark.position.seq => {
                        for line in lines_of(bytes) {
                            if line["type"] == "command_lifecycle" && line["state"] == "started" {
                                unread.retain(|(uuid, _)| line["command_uuid"] != uuid.as_str());
                            }
                        }
                    }
                    _ => {}
                }
            }
            let unread: Vec<ItemId> = unread.into_iter().map(|(_, id)| id).collect();
            let rebuilt = replayed(&run, mark.position, name);
            assert_eq!(rebuilt.given, unread, "{name} saved at {:?}", mark.position);
            seen.push(unread.len());
        }
    }
    assert!(seen.contains(&1) && seen.contains(&0), "{seen:?}");
}

/// The exit ends the queue, and the core still has to know what was in it.
#[test]
fn a_replay_through_the_exit_names_what_the_exit_lost() {
    let mut live = Live::new(&text_turn(), SMALL);
    let init = live.feed.initialize();
    live.input(Vec::new(), init);
    let (effects, outgoing) = live.feed.input(Input::Send {
        item_id: ItemId("u1".into()),
        text: "Build it".into(),
        images: vec![],
        uuid: "uuid-u1".into(),
    });
    live.input(effects, outgoing);
    live.exit(Some(1));
    let run = live.finish();
    for saved in [Position::default(), run.end] {
        let rebuilt = replay(&run.tag, &run.records, saved).unwrap();
        assert_eq!(rebuilt.given, [ItemId("u1".into())], "{saved:?}");
    }
}

/// An update takes over chats whose tape holds a Send now of the build that interrupted for it.
#[test]
fn a_send_now_that_interrupted_the_turn_still_replays() {
    let mut live = Live::new(&text_turn(), SMALL);
    let init = live.feed.initialize();
    live.input(Vec::new(), init);
    for id in ["u1", "u2"] {
        let (effects, outgoing) = live.feed.input(Input::Send {
            item_id: ItemId(id.into()),
            text: "Build it".into(),
            images: vec![],
            uuid: format!("uuid-{id}"),
        });
        live.input(effects, outgoing);
    }
    // The bytes and the state of such an interrupt are those of a stop, under the tag of a Send now.
    let (_, mut outgoing) = live.feed.input(Input::Stop);
    let n = outgoing.tag.n();
    outgoing.tag = InTag::Input {
        n,
        input: TaggedInput::SendNow {
            item_id: ItemId("u2".into()),
        },
    };
    live.input(Vec::new(), outgoing);
    let sent = live.feed.position();
    let (effects, outgoing) = live.feed.input(Input::SetMode {
        mode: "plan".into(),
    });
    live.input(effects, outgoing);
    let run = live.finish();

    for saved in [Position::default(), sent, run.end] {
        let rebuilt = replay(&run.tag, &run.records, saved).unwrap();
        assert_eq!(
            rebuilt.given,
            [ItemId("u1".into()), ItemId("u2".into())],
            "{saved:?}"
        );
    }
}

/// Said again to the core that takes the child over, which goes by the chat as it was saved.
#[test]
fn a_replay_says_which_message_was_stopped_before_claude_started_on_it() {
    let mut live = Live::new(&text_turn(), SMALL);
    let init = live.feed.initialize();
    live.input(Vec::new(), init);
    let (effects, outgoing) = live.feed.input(Input::Send {
        item_id: ItemId("u1".into()),
        text: "Build it".into(),
        images: vec![],
        uuid: "uuid-u1".into(),
    });
    live.input(effects, outgoing);
    let sent = live.feed.position();
    let (effects, outgoing) = live.feed.input(Input::Stop);
    live.input(effects, outgoing);
    let run = live.finish();
    let stopped = Effect::Stopped(Some(ItemId("u1".into())));

    let rebuilt = replay(&run.tag, &run.records, sent).unwrap();
    assert_eq!(rebuilt.given, [ItemId("u1".into())]);
    assert!(rebuilt.live.contains(&stopped), "{:?}", rebuilt.live);

    let rebuilt = replay(&run.tag, &run.records, run.end).unwrap();
    assert_eq!(rebuilt.given, []);
    assert!(rebuilt.silent.contains(&stopped), "{:?}", rebuilt.silent);
}
