use serde::{Deserialize, Serialize};

use crate::frame::Frame;
use crate::message::{MessageError, binary_frame, json_frame, kind, parse_json, split_binary};

/// One entry of a child's record stream, numbered per child from 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub seq: u64,
    pub at_ms: i64,
    pub body: RecordBody,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordBody {
    /// Stdout from byte `offset` of the child's whole output, at most `MAX_OUT` bytes.
    Out {
        offset: u64,
        bytes: Vec<u8>,
    },
    /// The echo of one accepted Write, as split by its sender.
    In {
        after: u64,
        tag: String,
        last: bool,
        bytes: Vec<u8>,
    },
    StdinClosed,
    Exit {
        code: Option<i32>,
        stderr_tail: String,
    },
}

#[derive(Serialize, Deserialize)]
struct OutHeader {
    seq: u64,
    at_ms: i64,
    offset: u64,
}

/// `S` is `&String` going out and `String` coming in, so encoding copies no tag.
#[derive(Serialize, Deserialize)]
struct InHeader<S> {
    seq: u64,
    at_ms: i64,
    after: u64,
    tag: S,
    last: bool,
}

#[derive(Serialize, Deserialize)]
struct StdinClosedBody {
    seq: u64,
    at_ms: i64,
}

#[derive(Serialize, Deserialize)]
struct ExitBody<S> {
    seq: u64,
    at_ms: i64,
    code: Option<i32>,
    stderr_tail: S,
}

pub(crate) fn is_record(kind: u16) -> bool {
    matches!(kind, kind::OUT | kind::IN | kind::STDIN_CLOSED | kind::EXIT)
}

pub(crate) fn encode(child: u64, record: &Record) -> Frame {
    let Record { seq, at_ms, .. } = *record;
    match record.body {
        RecordBody::Out { offset, ref bytes } => {
            let header = OutHeader { seq, at_ms, offset };
            binary_frame(kind::OUT, child, &header, bytes)
        }
        RecordBody::In {
            after,
            ref tag,
            last,
            ref bytes,
        } => {
            let header = InHeader {
                seq,
                at_ms,
                after,
                tag,
                last,
            };
            binary_frame(kind::IN, child, &header, bytes)
        }
        RecordBody::StdinClosed => {
            json_frame(kind::STDIN_CLOSED, child, &StdinClosedBody { seq, at_ms })
        }
        RecordBody::Exit {
            code,
            ref stderr_tail,
        } => {
            let body = ExitBody {
                seq,
                at_ms,
                code,
                stderr_tail,
            };
            json_frame(kind::EXIT, child, &body)
        }
    }
}

/// For a frame whose kind passed `is_record`.
pub(crate) fn decode(frame: Frame) -> Result<Record, MessageError> {
    let Frame { kind, body, .. } = frame;
    let (seq, at_ms, body) = match kind {
        kind::OUT => {
            let (OutHeader { seq, at_ms, offset }, bytes) = split_binary(kind, body)?;
            (seq, at_ms, RecordBody::Out { offset, bytes })
        }
        kind::IN => {
            let (header, bytes) = split_binary::<InHeader<String>>(kind, body)?;
            let body = RecordBody::In {
                after: header.after,
                tag: header.tag,
                last: header.last,
                bytes,
            };
            (header.seq, header.at_ms, body)
        }
        kind::STDIN_CLOSED => {
            let StdinClosedBody { seq, at_ms } = parse_json(kind, &body)?;
            (seq, at_ms, RecordBody::StdinClosed)
        }
        kind::EXIT => {
            let ExitBody {
                seq,
                at_ms,
                code,
                stderr_tail,
            } = parse_json(kind, &body)?;
            (seq, at_ms, RecordBody::Exit { code, stderr_tail })
        }
        other => return Err(MessageError::UnknownKind(other)),
    };
    Ok(Record { seq, at_ms, body })
}
