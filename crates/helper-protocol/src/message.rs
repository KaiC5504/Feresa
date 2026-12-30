use std::error::Error;
use std::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::frame::Frame;
use crate::record::{self, Record};
use crate::{MAX_SPAWN, MAX_SPAWN_TAG, MAX_WRITE_CHUNK, MAX_WRITE_TAG};

/// Frame kinds. Below `FIRST_BINARY` the body is JSON; from it up the body is a `u32` LE length,
/// a JSON header of that length, then the payload bytes.
pub mod kind {
    pub const HELLO: u16 = 1;
    pub const WELCOME: u16 = 2;
    pub const SPAWN: u16 = 3;
    pub const SPAWNED: u16 = 4;
    pub const SPAWN_FAILED: u16 = 5;
    pub const CLOSE_STDIN: u16 = 6;
    pub const RESIZE: u16 = 7;
    pub const KILL: u16 = 8;
    pub const REPLAY: u16 = 9;
    pub const CONSUMED: u16 = 10;
    pub const SAVED: u16 = 11;
    pub const DETACH: u16 = 12;
    pub const SHUTDOWN: u16 = 13;
    pub const ERROR: u16 = 14;
    pub const REPLACED: u16 = 15;
    pub const STDIN_CLOSED: u16 = 16;
    pub const EXIT: u16 = 17;
    pub const HAND_OVER: u16 = 18;
    pub const TAKE_MAIN_NAME: u16 = 19;
    pub const PREPARE: u16 = 20;
    pub const PREPARED: u16 = 21;

    pub const FIRST_BINARY: u16 = 256;
    pub const WRITE: u16 = 256;
    pub const OUT: u16 = 257;
    pub const IN: u16 = 258;
}

/// The `code` of a `FromHelper::Error`.
pub mod codes {
    /// No protocol version in common; the helper closes the pipe after it.
    pub const VERSION: &str = "version";
    /// Wrong magic, token or calling program; the helper closes the pipe after it.
    pub const REFUSED: &str = "refused";
    pub const NO_SUCH_CHILD: &str = "no_such_child";
    /// More than `STDIN_QUEUE` waiting for the child's stdin; the core ends the agent.
    pub const STDIN_QUEUE_FULL: &str = "stdin_queue_full";
    pub const STDIN_CLOSED: &str = "stdin_closed";
    /// A Spawn or a tag past its limit.
    pub const TOO_LARGE: &str = "too_large";
    /// A frame that does not parse for its kind, or a kind the helper does not know.
    pub const BAD_MESSAGE: &str = "bad_message";
    pub const NOT_HANDED_OVER: &str = "not_handed_over";
}

/// The core's first frame. Byte-stable forever.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub magic: String,
    /// `[min, max]` the core speaks.
    pub versions: [u32; 2],
    pub token: String,
    pub data_dir: String,
}

/// The helper's answer to a good Hello. Byte-stable forever.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Welcome {
    pub version: u32,
    pub helper_build: String,
    pub pid: u32,
    pub children: Vec<ChildInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildInfo {
    pub key: String,
    pub child: u64,
    pub pid: u32,
    pub tag: String,
    pub alive: bool,
    pub first_kept: u64,
    pub last_seq: u64,
    /// `[cols, rows]` of a console child, as last resized.
    pub console: Option<[u16; 2]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spawn {
    pub key: String,
    pub mode: Mode,
    pub exe: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub env: Vec<(String, String)>,
    /// Written to the child right after it starts.
    #[serde(with = "base64_bytes")]
    pub input: Vec<u8>,
    /// The core's own bytes, given back in Welcome.
    pub tag: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Mode {
    Piped,
    Console { cols: u16, rows: u16 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToHelper {
    Hello(Hello),
    Spawn(Spawn),
    /// `after` is how many stdout bytes the core had used when it made the write; empty bytes
    /// are a note that only goes on the record.
    Write {
        child: u64,
        after: u64,
        tag: String,
        last: bool,
        bytes: Vec<u8>,
    },
    CloseStdin {
        child: u64,
    },
    Resize {
        child: u64,
        cols: u16,
        rows: u16,
    },
    Kill {
        child: u64,
    },
    /// Send what is kept from `from_seq`, then go live.
    Replay {
        child: u64,
        from_seq: u64,
    },
    Consumed {
        child: u64,
        seq: u64,
    },
    /// Records up to `seq` are in the core's files; the helper forgets them.
    Saved {
        child: u64,
        seq: u64,
    },
    Detach,
    Shutdown,
    /// Since version 2: start the helper file beside this one and pass every child to it. The
    /// pipe closes when it is done; an Error `not_handed_over` comes first when it failed.
    HandOver,
    /// Since version 2: the helper that had the data folder's main name is gone, so take it.
    TakeMainName,
    /// Since version 3, instead of Hello, from a core that waits for its turn: start the helper
    /// file now, for the HandOver to come. The core that is connected stays. The new helper ends
    /// with this connection, unless it has the children by then.
    Prepare(Hello),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FromHelper {
    Welcome(Welcome),
    Spawned {
        key: String,
        child: u64,
        pid: u32,
    },
    SpawnFailed {
        key: String,
        message: String,
        not_found: bool,
    },
    Error {
        child: Option<u64>,
        code: String,
        message: String,
    },
    /// Another core connected; this connection ends.
    Replaced,
    /// The answer to Prepare; an Error `not_handed_over` when it failed.
    Prepared,
    Record {
        child: u64,
        record: Record,
    },
}

#[derive(Debug)]
pub enum MessageError {
    UnknownKind(u16),
    Malformed(String),
    /// What was past its limit.
    TooLarge(&'static str),
}

impl fmt::Display for MessageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MessageError::UnknownKind(kind) => write!(f, "unknown frame kind {kind}"),
            MessageError::Malformed(why) => f.write_str(why),
            MessageError::TooLarge(what) => write!(f, "{what} is over its limit"),
        }
    }
}

impl Error for MessageError {}

#[derive(Serialize, Deserialize)]
struct WriteHeader<S> {
    after: u64,
    tag: S,
    last: bool,
}

#[derive(Serialize, Deserialize)]
struct ResizeBody {
    cols: u16,
    rows: u16,
}

#[derive(Serialize, Deserialize)]
struct ReplayBody {
    from_seq: u64,
}

#[derive(Serialize, Deserialize)]
struct SeqBody {
    seq: u64,
}

#[derive(Serialize, Deserialize)]
struct SpawnedBody<S> {
    key: S,
    pid: u32,
}

#[derive(Serialize, Deserialize)]
struct SpawnFailedBody<S> {
    key: S,
    message: S,
    not_found: bool,
}

/// The child goes in the body too, so `Some(0)` and `None` stay apart.
#[derive(Serialize, Deserialize)]
struct ErrorBody<S> {
    child: Option<u64>,
    code: S,
    message: S,
}

impl ToHelper {
    /// The child it is for, or 0.
    pub fn child(&self) -> u64 {
        match *self {
            ToHelper::Write { child, .. }
            | ToHelper::CloseStdin { child }
            | ToHelper::Resize { child, .. }
            | ToHelper::Kill { child }
            | ToHelper::Replay { child, .. }
            | ToHelper::Consumed { child, .. }
            | ToHelper::Saved { child, .. } => child,
            _ => 0,
        }
    }

    pub fn to_frame(&self) -> Frame {
        match *self {
            ToHelper::Hello(ref hello) => json_frame(kind::HELLO, 0, hello),
            ToHelper::Spawn(ref spawn) => json_frame(kind::SPAWN, 0, spawn),
            ToHelper::Write {
                child,
                after,
                ref tag,
                last,
                ref bytes,
            } => binary_frame(kind::WRITE, child, &WriteHeader { after, tag, last }, bytes),
            ToHelper::CloseStdin { child } => empty_frame(kind::CLOSE_STDIN, child),
            ToHelper::Resize { child, cols, rows } => {
                json_frame(kind::RESIZE, child, &ResizeBody { cols, rows })
            }
            ToHelper::Kill { child } => empty_frame(kind::KILL, child),
            ToHelper::Replay { child, from_seq } => {
                json_frame(kind::REPLAY, child, &ReplayBody { from_seq })
            }
            ToHelper::Consumed { child, seq } => {
                json_frame(kind::CONSUMED, child, &SeqBody { seq })
            }
            ToHelper::Saved { child, seq } => json_frame(kind::SAVED, child, &SeqBody { seq }),
            ToHelper::Detach => empty_frame(kind::DETACH, 0),
            ToHelper::Shutdown => empty_frame(kind::SHUTDOWN, 0),
            ToHelper::HandOver => empty_frame(kind::HAND_OVER, 0),
            ToHelper::TakeMainName => empty_frame(kind::TAKE_MAIN_NAME, 0),
            ToHelper::Prepare(ref hello) => json_frame(kind::PREPARE, 0, hello),
        }
    }

    /// Refuses a Spawn over `MAX_SPAWN` or with a tag over `MAX_SPAWN_TAG`, and a Write tag over
    /// `MAX_WRITE_TAG`.
    pub fn from_frame(frame: Frame) -> Result<ToHelper, MessageError> {
        let Frame { kind, child, body } = frame;
        Ok(match kind {
            kind::HELLO => ToHelper::Hello(parse_json(kind, &body)?),
            kind::SPAWN => {
                if body.len() > MAX_SPAWN {
                    return Err(MessageError::TooLarge("Spawn"));
                }
                let spawn: Spawn = parse_json(kind, &body)?;
                if spawn.tag.len() > MAX_SPAWN_TAG {
                    return Err(MessageError::TooLarge("Spawn tag"));
                }
                ToHelper::Spawn(spawn)
            }
            kind::WRITE => {
                let (header, bytes) = split_binary::<WriteHeader<String>>(kind, body)?;
                if header.tag.len() > MAX_WRITE_TAG {
                    return Err(MessageError::TooLarge("Write tag"));
                }
                ToHelper::Write {
                    child,
                    after: header.after,
                    tag: header.tag,
                    last: header.last,
                    bytes,
                }
            }
            kind::CLOSE_STDIN => ToHelper::CloseStdin { child },
            kind::RESIZE => {
                let ResizeBody { cols, rows } = parse_json(kind, &body)?;
                ToHelper::Resize { child, cols, rows }
            }
            kind::KILL => ToHelper::Kill { child },
            kind::REPLAY => {
                let ReplayBody { from_seq } = parse_json(kind, &body)?;
                ToHelper::Replay { child, from_seq }
            }
            kind::CONSUMED => {
                let SeqBody { seq } = parse_json(kind, &body)?;
                ToHelper::Consumed { child, seq }
            }
            kind::SAVED => {
                let SeqBody { seq } = parse_json(kind, &body)?;
                ToHelper::Saved { child, seq }
            }
            kind::DETACH => ToHelper::Detach,
            kind::SHUTDOWN => ToHelper::Shutdown,
            kind::HAND_OVER => ToHelper::HandOver,
            kind::TAKE_MAIN_NAME => ToHelper::TakeMainName,
            kind::PREPARE => ToHelper::Prepare(parse_json(kind, &body)?),
            other => return Err(MessageError::UnknownKind(other)),
        })
    }
}

impl FromHelper {
    pub fn to_frame(&self) -> Frame {
        match *self {
            FromHelper::Welcome(ref welcome) => json_frame(kind::WELCOME, 0, welcome),
            FromHelper::Spawned {
                ref key,
                child,
                pid,
            } => json_frame(kind::SPAWNED, child, &SpawnedBody { key, pid }),
            FromHelper::SpawnFailed {
                ref key,
                ref message,
                not_found,
            } => json_frame(
                kind::SPAWN_FAILED,
                0,
                &SpawnFailedBody {
                    key,
                    message,
                    not_found,
                },
            ),
            FromHelper::Error {
                child,
                ref code,
                ref message,
            } => json_frame(
                kind::ERROR,
                child.unwrap_or(0),
                &ErrorBody {
                    child,
                    code,
                    message,
                },
            ),
            FromHelper::Replaced => empty_frame(kind::REPLACED, 0),
            FromHelper::Prepared => empty_frame(kind::PREPARED, 0),
            FromHelper::Record { child, ref record } => record::encode(child, record),
        }
    }

    pub fn from_frame(frame: Frame) -> Result<FromHelper, MessageError> {
        if record::is_record(frame.kind) {
            let child = frame.child;
            return Ok(FromHelper::Record {
                child,
                record: record::decode(frame)?,
            });
        }
        let Frame { kind, child, body } = frame;
        Ok(match kind {
            kind::WELCOME => FromHelper::Welcome(parse_json(kind, &body)?),
            kind::SPAWNED => {
                let SpawnedBody { key, pid } = parse_json(kind, &body)?;
                FromHelper::Spawned { key, child, pid }
            }
            kind::SPAWN_FAILED => {
                let SpawnFailedBody {
                    key,
                    message,
                    not_found,
                } = parse_json(kind, &body)?;
                FromHelper::SpawnFailed {
                    key,
                    message,
                    not_found,
                }
            }
            kind::ERROR => {
                let ErrorBody {
                    child,
                    code,
                    message,
                } = parse_json(kind, &body)?;
                FromHelper::Error {
                    child,
                    code,
                    message,
                }
            }
            kind::REPLACED => FromHelper::Replaced,
            kind::PREPARED => FromHelper::Prepared,
            other => return Err(MessageError::UnknownKind(other)),
        })
    }
}

/// One write as Writes of at most `MAX_WRITE_CHUNK` bytes, `last` only on the final one; empty
/// bytes give one note.
pub fn write_chunks(child: u64, after: u64, tag: &str, bytes: &[u8]) -> Vec<ToHelper> {
    let write = |last: bool, bytes: &[u8]| ToHelper::Write {
        child,
        after,
        tag: tag.to_string(),
        last,
        bytes: bytes.to_vec(),
    };
    if bytes.is_empty() {
        return vec![write(true, bytes)];
    }
    let count = bytes.len().div_ceil(MAX_WRITE_CHUNK);
    bytes
        .chunks(MAX_WRITE_CHUNK)
        .enumerate()
        .map(|(i, chunk)| write(i + 1 == count, chunk))
        .collect()
}

/// Puts the chunks of a split write back together: `In` echoes keep their Write's split.
#[derive(Debug, Default)]
pub struct ChunkJoiner {
    pending: Vec<u8>,
}

impl ChunkJoiner {
    /// The whole write once its `last` chunk arrives.
    pub fn push(&mut self, bytes: Vec<u8>, last: bool) -> Option<Vec<u8>> {
        if self.pending.is_empty() {
            self.pending = bytes;
        } else {
            self.pending.extend_from_slice(&bytes);
        }
        last.then(|| std::mem::take(&mut self.pending))
    }
}

pub(crate) fn json_frame(kind: u16, child: u64, body: &impl Serialize) -> Frame {
    Frame {
        kind,
        child,
        body: serde_json::to_vec(body).expect("message bodies have no maps, so always serialize"),
    }
}

pub(crate) fn empty_frame(kind: u16, child: u64) -> Frame {
    Frame {
        kind,
        child,
        body: b"{}".to_vec(),
    }
}

pub(crate) fn binary_frame(
    kind: u16,
    child: u64,
    header: &impl Serialize,
    payload: &[u8],
) -> Frame {
    let header =
        serde_json::to_vec(header).expect("message headers have no maps, so always serialize");
    let mut body = Vec::with_capacity(4 + header.len() + payload.len());
    body.extend_from_slice(&(header.len() as u32).to_le_bytes());
    body.extend_from_slice(&header);
    body.extend_from_slice(payload);
    Frame { kind, child, body }
}

pub(crate) fn parse_json<T: DeserializeOwned>(kind: u16, body: &[u8]) -> Result<T, MessageError> {
    serde_json::from_slice(body)
        .map_err(|err| MessageError::Malformed(format!("kind {kind}: {err}")))
}

/// The JSON header and the payload of a binary body, the payload moved rather than copied.
pub(crate) fn split_binary<T: DeserializeOwned>(
    kind: u16,
    mut body: Vec<u8>,
) -> Result<(T, Vec<u8>), MessageError> {
    let end = body
        .get(..4)
        .map(|len| 4 + u32::from_le_bytes(len.try_into().unwrap()) as usize)
        .filter(|&end| end <= body.len())
        .ok_or_else(|| {
            MessageError::Malformed(format!("kind {kind}: the header runs past the body"))
        })?;
    let header = parse_json(kind, &body[4..end])?;
    body.drain(..end);
    Ok((header, body))
}

mod base64_bytes {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        STANDARD.decode(text).map_err(serde::de::Error::custom)
    }
}
