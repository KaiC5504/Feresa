//! The one path from a child's records to a chat's effects, used by the live driver and by the
//! replayer that rebuilds a chat after a core swap, so the two cannot drift apart.
//!
//! The tags here are written into the helper's records and the core's tapes, and a later core
//! reads them back: fields may be added, never renamed or removed.

use std::fmt;

use feresa_protocol::{Decision, ItemId};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::control;
use super::map::{Effect, Mapper};
use crate::driver::{HookAnswer, HookAsk, Input, ThreadStart};
use crate::lines::LineSplitter;

/// How far a chat's saved state reaches into its child's records (decision 1 of the helper
/// plan): an input's echo can come after records the core had not received when it wrote the
/// input, so one seq cannot say which records are in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    /// The last record received and applied.
    pub seq: u64,
    /// Stdout bytes given to the line splitter.
    pub out_bytes: u64,
    /// Writes made, each numbered by its place in this count.
    pub writes: u64,
}

/// The tag of a chat's child: which chat, and what its feed is made from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpawnTag {
    /// `"chat"`; lets the core sort the helper's children by their tags.
    pub kind: String,
    pub format: u32,
    pub thread_id: String,
    pub prefix: String,
    pub start: ThreadStart,
}

impl SpawnTag {
    pub const KIND: &str = "chat";
    pub const FORMAT: u32 = 1;

    pub fn new(thread_id: &str, prefix: &str, start: ThreadStart) -> SpawnTag {
        SpawnTag {
            kind: SpawnTag::KIND.into(),
            format: SpawnTag::FORMAT,
            thread_id: thread_id.into(),
            prefix: prefix.into(),
            start,
        }
    }

    /// Fails only for a folder whose name is not valid Unicode.
    pub fn encode(&self) -> serde_json::Result<String> {
        serde_json::to_string(self)
    }

    /// `None` for another kind of child, or a chat tag this build cannot read.
    pub fn decode(tag: &str) -> Option<SpawnTag> {
        serde_json::from_str(tag).ok().filter(SpawnTag::readable)
    }

    pub fn readable(&self) -> bool {
        self.kind == SpawnTag::KIND && self.format == SpawnTag::FORMAT
    }
}

/// The tag of each Write to a chat's child, `n` being the Write's number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum InTag {
    Init {
        n: u64,
    },
    Input {
        n: u64,
        input: TaggedInput,
    },
    /// Written by the feed itself in answer to a line from the CLI.
    Reply {
        n: u64,
    },
}

impl InTag {
    pub fn n(&self) -> u64 {
        match self {
            InTag::Init { n } | InTag::Input { n, .. } | InTag::Reply { n } => *n,
        }
    }

    pub fn encode(&self) -> String {
        serde_json::to_string(self).expect("a tag of strings and numbers always encodes")
    }

    pub fn decode(tag: &str) -> Option<InTag> {
        serde_json::from_str(tag).ok()
    }
}

/// An `Input` as its Write's tag carries it. Text the Write's bytes hold already is left out and
/// read back from them, which keeps images and long answers out of a tag of at most 4 KiB.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum TaggedInput {
    Send {
        item_id: ItemId,
        uuid: String,
    },
    Stop,
    StopTask {
        task_id: String,
    },
    SendNow {
        item_id: ItemId,
    },
    Approval {
        item_id: ItemId,
        decision: Decision,
    },
    Question {
        item_id: ItemId,
        /// Left out when long; then read back from the answer written.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answers: Option<Vec<Vec<String>>>,
    },
    Plan {
        item_id: ItemId,
        approve: bool,
    },
    SetModel {
        model: String,
        effort: Option<String>,
    },
    SetMode {
        mode: String,
    },
    RemoteControl {
        enabled: bool,
    },
    ContextUsage,
    /// The answer is read back from what was written.
    Hook {
        id: String,
    },
}

impl TaggedInput {
    /// `None` for `Kill` and `Detach`, which the driver carries out itself.
    pub fn of(input: &Input) -> Option<TaggedInput> {
        Some(match input.clone() {
            Input::Send { item_id, uuid, .. } => TaggedInput::Send { item_id, uuid },
            Input::Stop => TaggedInput::Stop,
            Input::StopTask { task_id } => TaggedInput::StopTask { task_id },
            Input::SendNow { item_id } => TaggedInput::SendNow { item_id },
            Input::Approval { item_id, decision } => TaggedInput::Approval { item_id, decision },
            Input::Question { item_id, answers } => {
                let size: usize = answers.iter().flatten().map(String::len).sum();
                TaggedInput::Question {
                    item_id,
                    answers: (size <= ANSWERS_IN_TAG).then_some(answers),
                }
            }
            Input::Plan {
                item_id, approve, ..
            } => TaggedInput::Plan { item_id, approve },
            Input::SetModel { model, effort } => TaggedInput::SetModel { model, effort },
            Input::SetMode { mode } => TaggedInput::SetMode { mode },
            Input::RemoteControl { enabled } => TaggedInput::RemoteControl { enabled },
            Input::ContextUsage => TaggedInput::ContextUsage,
            Input::Hook { id, .. } => TaggedInput::Hook { id },
            Input::Kill | Input::Detach => return None,
        })
    }

    /// The input again, from its tag and the bytes its Write carried; `None` when those bytes
    /// do not hold what the tag left out.
    pub fn into_input(self, written: &[u8]) -> Option<Input> {
        Some(match self {
            TaggedInput::Send { item_id, uuid } => {
                let (written_uuid, text, images) = control::parse_user_message(written)?;
                if written_uuid != uuid {
                    return None;
                }
                Input::Send {
                    item_id,
                    text,
                    images,
                    uuid,
                }
            }
            TaggedInput::Stop => Input::Stop,
            TaggedInput::StopTask { task_id } => Input::StopTask { task_id },
            TaggedInput::SendNow { item_id } => Input::SendNow { item_id },
            TaggedInput::Approval { item_id, decision } => Input::Approval { item_id, decision },
            TaggedInput::Question { item_id, answers } => Input::Question {
                item_id,
                answers: match answers {
                    Some(answers) => answers,
                    None => written_answers(written)?,
                },
            },
            // Only a refusal writes the feedback, as its message; anything that gives the same
            // message gives the same Write and the same item.
            TaggedInput::Plan { item_id, approve } => Input::Plan {
                item_id,
                approve,
                feedback: if approve || written.is_empty() {
                    None
                } else {
                    Some(answer(written)?.get("message")?.as_str()?.to_string())
                },
            },
            TaggedInput::SetModel { model, effort } => Input::SetModel { model, effort },
            TaggedInput::SetMode { mode } => Input::SetMode { mode },
            TaggedInput::RemoteControl { enabled } => Input::RemoteControl { enabled },
            TaggedInput::ContextUsage => Input::ContextUsage,
            // An answer that came too late wrote nothing, whatever it said.
            TaggedInput::Hook { id } => Input::Hook {
                id,
                answer: if written.is_empty() {
                    HookAnswer::Nothing
                } else {
                    control::hook_answer(&answer(written)?)
                },
            },
        })
    }
}

/// Room left in a Write's tag for a question's answers, which are short labels unless the user
/// typed one.
const ANSWERS_IN_TAG: usize = 2 << 10;

/// The answer a control response carries.
fn answer(written: &[u8]) -> Option<Value> {
    let line: Value = serde_json::from_slice(written).ok()?;
    line.pointer("/response/response").cloned()
}

/// A question's answers as `control::with_answers` wrote them, labels split at the `", "` that
/// joined them; any split joins back to the same Write.
fn written_answers(written: &[u8]) -> Option<Vec<Vec<String>>> {
    if written.is_empty() {
        return Some(Vec::new());
    }
    let answer = answer(written)?;
    if answer.get("behavior")?.as_str()? != "allow" {
        return Some(Vec::new());
    }
    let input = answer.get("updatedInput")?;
    let given = input.get("answers")?;
    let questions = input.get("questions")?.as_array()?;
    Some(
        questions
            .iter()
            .map(|q| {
                q.get("question")
                    .and_then(Value::as_str)
                    .and_then(|text| given.get(text)?.as_str())
                    .map(|joined| joined.split(", ").map(String::from).collect())
                    .unwrap_or_default()
            })
            .collect(),
    )
}

/// One Write for the child's stdin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outgoing {
    /// Stdout bytes used when it was made.
    pub after: u64,
    pub tag: InTag,
    /// Lines each ending in `\n`; empty for a note that only goes on the record.
    pub bytes: Vec<u8>,
}

/// What one Out record gave.
#[derive(Debug, Default, PartialEq)]
pub struct Fed {
    /// Never an `Effect::Write`: those are `replies`.
    pub effects: Vec<Effect>,
    pub replies: Vec<Outgoing>,
}

pub struct Feed {
    mapper: Mapper,
    lines: LineSplitter,
    position: Position,
}

impl fmt::Debug for Feed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Feed")
            .field("position", &self.position)
            .finish_non_exhaustive()
    }
}

impl Feed {
    pub fn new(start: &ThreadStart, prefix: &str) -> Feed {
        Feed {
            mapper: Mapper::new(start, prefix),
            lines: LineSplitter::default(),
            position: Position::default(),
        }
    }

    /// The first Write, before anything else.
    pub fn initialize(&mut self) -> Outgoing {
        let line = self.mapper.initialize();
        self.outgoing(|n| InTag::Init { n }, &[line])
    }

    /// An Out record. A line it finishes takes its `at_ms`.
    pub fn out(&mut self, seq: u64, at_ms: i64, bytes: &[u8]) -> Fed {
        self.position.seq = seq;
        self.position.out_bytes += bytes.len() as u64;
        let mut fed = Fed::default();
        for line in self.lines.push(bytes) {
            for effect in self.mapper.line(&line, at_ms) {
                match effect {
                    Effect::Write(reply) => {
                        let reply = self.outgoing(|n| InTag::Reply { n }, &[reply]);
                        fed.replies.push(reply);
                    }
                    effect => fed.effects.push(effect),
                }
            }
        }
        fed
    }

    /// What the user did, as exactly one Write: empty bytes when nothing goes to the CLI, so it
    /// is on the record still. `Input::Kill` and `Input::Detach` are the driver's own and never
    /// come here.
    pub fn input(&mut self, input: Input) -> (Vec<Effect>, Outgoing) {
        let tagged =
            TaggedInput::of(&input).expect("the driver carries out Kill and Detach itself");
        let effects = self.mapper.input(input);
        self.written(tagged, effects)
    }

    /// A Send now on the tape of a build that interrupted the turn for it.
    pub(super) fn send_now_by_interrupt(&mut self, tagged: TaggedInput) -> (Vec<Effect>, Outgoing) {
        let mut effects = Vec::new();
        self.mapper.interrupt(&mut effects);
        self.written(tagged, effects)
    }

    fn written(&mut self, tagged: TaggedInput, made: Vec<Effect>) -> (Vec<Effect>, Outgoing) {
        let mut lines = Vec::new();
        let mut effects = Vec::new();
        for effect in made {
            match effect {
                Effect::Write(line) => lines.push(line),
                effect => effects.push(effect),
            }
        }
        let outgoing = self.outgoing(|n| InTag::Input { n, input: tagged }, &lines);
        (effects, outgoing)
    }

    /// An `In` echo or `StdinClosed`, which change nothing but the position.
    pub fn seen(&mut self, seq: u64) {
        self.position.seq = seq;
    }

    /// The child's `Exit` record.
    pub fn exited(&mut self, seq: u64, at_ms: i64) -> Vec<Effect> {
        self.position.seq = seq;
        let mut effects = Vec::new();
        if let Some(line) = self.lines.finish() {
            effects = self.mapper.line(&line, at_ms);
            // Nobody reads stdin any more.
            effects.retain(|effect| !matches!(effect, Effect::Write(_)));
        }
        effects.extend(self.mapper.exited(at_ms));
        effects
    }

    fn outgoing(&mut self, tag: impl FnOnce(u64) -> InTag, lines: &[String]) -> Outgoing {
        self.position.writes += 1;
        let mut bytes = Vec::with_capacity(lines.iter().map(|line| line.len() + 1).sum());
        for line in lines {
            bytes.extend_from_slice(line.as_bytes());
            bytes.push(b'\n');
        }
        Outgoing {
            after: self.position.out_bytes,
            tag: tag(self.position.writes),
            bytes,
        }
    }

    pub fn position(&self) -> Position {
        self.position
    }

    /// The items waiting for the user's answer, oldest first.
    pub fn awaiting_answer(&self) -> Vec<ItemId> {
        self.mapper.awaiting_answer()
    }

    /// The messages given to the child that it has not started on, oldest first.
    pub fn unread(&self) -> Vec<ItemId> {
        self.mapper.unread()
    }

    /// The hook requests waiting for an answer, oldest first.
    pub fn open_hooks(&self) -> &[HookAsk] {
        self.mapper.open_hooks()
    }
}
