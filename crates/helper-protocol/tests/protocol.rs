//! The helper's wire format and tape files. The header, Hello and Welcome are compared byte for
//! byte with samples stored in `tests/samples`, as is a format 1 tape: those must stay readable
//! by every later build, so the samples are never regenerated.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use feresa_helper_protocol::*;

fn samples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/samples")
}

/// A missing sample is written from today's bytes and the test fails, so it gets committed once.
fn matches_sample(name: &str, bytes: &[u8]) {
    let path = samples().join(name);
    match fs::read(&path) {
        Ok(stored) => assert!(stored == bytes, "{name} no longer matches its stored bytes"),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(samples()).unwrap();
            fs::write(&path, bytes).unwrap();
            panic!("wrote the missing sample {name}; commit it and run again");
        }
        Err(err) => panic!("reading {name}: {err}"),
    }
}

fn wire(frame: &Frame) -> Vec<u8> {
    let mut out = Vec::new();
    write_frame(&mut out, frame).unwrap();
    out
}

const KEY: &str = "0190f5c2-7d3a-7b4e-9c1d-2f6a8b0e4d17";

fn fixed_hello() -> Hello {
    Hello {
        magic: MAGIC.to_string(),
        versions: [1, 1],
        token: "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff".to_string(),
        data_dir: r"C:\Users\Owner\AppData\Local\Feresa".to_string(),
    }
}

fn fixed_welcome() -> Welcome {
    Welcome {
        version: 1,
        helper_build: "0123456789abcdef".to_string(),
        pid: 4242,
        children: vec![
            ChildInfo {
                key: KEY.to_string(),
                child: 1,
                pid: 5151,
                tag: r#"{"kind":"chat","thread_id":"th-1"}"#.to_string(),
                alive: true,
                first_kept: 3,
                last_seq: 9,
                console: None,
            },
            ChildInfo {
                key: "0190f5c2-7d3a-7b4e-9c1d-2f6a8b0e4d18".to_string(),
                child: 2,
                pid: 6161,
                tag: r#"{"kind":"terminal","terminal_id":"t-1"}"#.to_string(),
                alive: false,
                first_kept: 1,
                last_seq: 1,
                console: Some([120, 30]),
            },
        ],
    }
}

fn record(seq: u64, body: RecordBody) -> Record {
    Record {
        seq,
        at_ms: 1_766_000_000_000 + seq as i64,
        body,
    }
}

fn some_records() -> Vec<Record> {
    vec![
        record(
            1,
            RecordBody::In {
                after: 0,
                tag: r#"{"k":"init","n":1}"#.to_string(),
                last: true,
                bytes: b"{\"type\":\"control_request\"}\n".to_vec(),
            },
        ),
        record(
            2,
            RecordBody::Out {
                offset: 0,
                bytes: b"{\"type\":\"system\",\"subtype\":\"init\"}\n{\"type\":\"assis".to_vec(),
            },
        ),
        record(
            3,
            RecordBody::Out {
                offset: 48,
                bytes: "tant\",\"text\":\"Ünï cødé\"}\n".as_bytes().to_vec(),
            },
        ),
        record(
            4,
            RecordBody::In {
                after: 74,
                tag: String::new(),
                last: false,
                bytes: (0..=255).collect(),
            },
        ),
        record(5, RecordBody::StdinClosed),
        record(
            6,
            RecordBody::Exit {
                code: Some(-1_073_741_510),
                stderr_tail: "error: stopped\r\n".to_string(),
            },
        ),
    ]
}

#[test]
fn the_header_hello_and_welcome_match_the_stored_bytes() {
    let header = Header {
        len: 10 + 5,
        kind: 258,
        child: 0x0102_0304_0506_0708,
    };
    let bytes = header.to_bytes();
    assert_eq!(
        bytes,
        [15, 0, 0, 0, 2, 1, 8, 7, 6, 5, 4, 3, 2, 1],
        "u32 LE length, u16 LE kind, u64 LE child"
    );
    assert_eq!(Header::from_bytes(bytes), header);
    matches_sample("header.bin", &bytes);

    let hello = wire(&ToHelper::Hello(fixed_hello()).to_frame());
    matches_sample("hello-v1.bin", &hello);
    let back = read_frame(&mut hello.as_slice()).unwrap();
    assert_eq!(back.kind, kind::HELLO);
    assert_eq!(back.child, 0);
    assert_eq!(
        ToHelper::from_frame(back).unwrap(),
        ToHelper::Hello(fixed_hello())
    );

    let welcome = wire(&FromHelper::Welcome(fixed_welcome()).to_frame());
    matches_sample("welcome-v1.bin", &welcome);
    let back = read_frame(&mut welcome.as_slice()).unwrap();
    assert_eq!(back.kind, kind::WELCOME);
    assert_eq!(
        FromHelper::from_frame(back).unwrap(),
        FromHelper::Welcome(fixed_welcome())
    );
}

fn to_helper_messages() -> Vec<(ToHelper, u16)> {
    vec![
        (ToHelper::Hello(fixed_hello()), 1),
        (
            ToHelper::Spawn(Spawn {
                key: KEY.to_string(),
                mode: Mode::Piped,
                exe: r"C:\Users\Owner\.local\bin\claude.exe".to_string(),
                args: vec!["--output-format".to_string(), "stream-json".to_string()],
                cwd: r"C:\X\Ünï cødé dir".to_string(),
                env: vec![
                    ("PATH".to_string(), r"C:\Windows;C:\Tools".to_string()),
                    ("EMPTY".to_string(), String::new()),
                ],
                input: Vec::new(),
                tag: r#"{"kind":"chat"}"#.to_string(),
            }),
            3,
        ),
        (
            ToHelper::Spawn(Spawn {
                key: KEY.to_string(),
                mode: Mode::Console {
                    cols: 120,
                    rows: 30,
                },
                exe: "pwsh.exe".to_string(),
                args: vec!["-NoLogo".to_string()],
                cwd: r"C:\X".to_string(),
                env: Vec::new(),
                input: b"\x1b[1;1R\x00\xff".to_vec(),
                tag: r#"{"kind":"terminal","terminal_id":"t-1"}"#.to_string(),
            }),
            3,
        ),
        (
            ToHelper::Write {
                child: 7,
                after: 1234,
                tag: r#"{"k":"input","n":3}"#.to_string(),
                last: true,
                bytes: b"{\"type\":\"user\"}\n".to_vec(),
            },
            256,
        ),
        (
            ToHelper::Write {
                child: 7,
                after: 0,
                tag: String::new(),
                last: false,
                bytes: Vec::new(),
            },
            256,
        ),
        (ToHelper::CloseStdin { child: 7 }, 6),
        (
            ToHelper::Resize {
                child: 8,
                cols: 80,
                rows: 24,
            },
            7,
        ),
        (ToHelper::Kill { child: 7 }, 8),
        (
            ToHelper::Replay {
                child: 7,
                from_seq: 12,
            },
            9,
        ),
        (ToHelper::Consumed { child: 7, seq: 40 }, 10),
        (ToHelper::Saved { child: 7, seq: 38 }, 11),
        (ToHelper::Detach, 12),
        (ToHelper::Shutdown, 13),
        (ToHelper::HandOver, 18),
        (ToHelper::TakeMainName, 19),
        (ToHelper::Prepare(fixed_hello()), 20),
    ]
}

fn from_helper_messages() -> Vec<(FromHelper, u16)> {
    let mut messages = vec![
        (FromHelper::Welcome(fixed_welcome()), 2),
        (
            FromHelper::Welcome(Welcome {
                children: Vec::new(),
                ..fixed_welcome()
            }),
            2,
        ),
        (
            FromHelper::Spawned {
                key: KEY.to_string(),
                child: 7,
                pid: 9001,
            },
            4,
        ),
        (
            FromHelper::SpawnFailed {
                key: KEY.to_string(),
                message: "The program was not found.".to_string(),
                not_found: true,
            },
            5,
        ),
        (
            FromHelper::Error {
                child: Some(7),
                code: codes::STDIN_QUEUE_FULL.to_string(),
                message: "Too much is waiting to be written.".to_string(),
            },
            14,
        ),
        (
            FromHelper::Error {
                child: Some(0),
                code: codes::NO_SUCH_CHILD.to_string(),
                message: String::new(),
            },
            14,
        ),
        (
            FromHelper::Error {
                child: None,
                code: codes::VERSION.to_string(),
                message: "No common protocol version.".to_string(),
            },
            14,
        ),
        (FromHelper::Replaced, 15),
        (FromHelper::Prepared, 21),
    ];
    for (record, kind) in some_records().into_iter().zip([258, 257, 257, 258, 16, 17]) {
        messages.push((FromHelper::Record { child: 7, record }, kind));
    }
    messages.push((
        FromHelper::Record {
            child: 7,
            record: record(
                9,
                RecordBody::Exit {
                    code: None,
                    stderr_tail: String::new(),
                },
            ),
        },
        17,
    ));
    messages
}

#[tokio::test]
async fn every_message_round_trips() {
    let mut stream = Vec::new();
    for (message, kind) in to_helper_messages() {
        let frame = message.to_frame();
        assert_eq!(frame.kind, kind, "{message:?}");
        let bytes = wire(&frame);
        let back = read_frame(&mut bytes.as_slice()).unwrap();
        assert_eq!(back, frame);
        assert_eq!(ToHelper::from_frame(back).unwrap(), message);

        let mut async_bytes = Vec::new();
        write_frame_async(&mut async_bytes, &frame).await.unwrap();
        assert_eq!(async_bytes, bytes);
        let back = read_frame_async(&mut async_bytes.as_slice()).await.unwrap();
        assert_eq!(ToHelper::from_frame(back).unwrap(), message);
        stream.extend(bytes);
    }
    for (message, kind) in from_helper_messages() {
        let frame = message.to_frame();
        assert_eq!(frame.kind, kind, "{message:?}");
        let bytes = wire(&frame);
        let back = read_frame(&mut bytes.as_slice()).unwrap();
        assert_eq!(FromHelper::from_frame(back).unwrap(), message);
        stream.extend(bytes);
    }

    // Back to back on one stream, every frame ends exactly where the next begins.
    let mut rest = stream.as_slice();
    for (message, _) in to_helper_messages() {
        assert_eq!(
            ToHelper::from_frame(read_frame(&mut rest).unwrap()).unwrap(),
            message
        );
    }
    for (message, _) in from_helper_messages() {
        assert_eq!(
            FromHelper::from_frame(read_frame(&mut rest).unwrap()).unwrap(),
            message
        );
    }
    assert!(rest.is_empty());

    // Each side reads only its own kinds.
    assert!(matches!(
        ToHelper::from_frame(FromHelper::Replaced.to_frame()),
        Err(MessageError::UnknownKind(15))
    ));
    assert!(matches!(
        FromHelper::from_frame(ToHelper::Detach.to_frame()),
        Err(MessageError::UnknownKind(12))
    ));
    assert!(matches!(
        FromHelper::from_frame(Frame {
            kind: 999,
            child: 0,
            body: Vec::new()
        }),
        Err(MessageError::UnknownKind(999))
    ));
}

#[tokio::test]
async fn a_frame_over_1_mib_is_refused_before_its_body_is_read() {
    let len = MAX_FRAME as u32 + 1;
    let mut bytes = Header {
        len,
        kind: kind::OUT,
        child: 1,
    }
    .to_bytes()
    .to_vec();
    bytes.resize(4 + len as usize, 7);

    let mut rest = bytes.as_slice();
    assert!(matches!(read_frame(&mut rest), Err(FrameError::TooLarge(n)) if n == len));
    assert_eq!(rest.len(), bytes.len() - 4, "only the length was read");

    let mut rest = bytes.as_slice();
    assert!(matches!(
        read_frame_async(&mut rest).await,
        Err(FrameError::TooLarge(n)) if n == len
    ));
    assert_eq!(rest.len(), bytes.len() - 4, "only the length was read");

    // The largest frame allowed goes through; one byte more is refused on the way out too.
    let biggest = Frame {
        kind: kind::OUT,
        child: 1,
        body: vec![1; MAX_FRAME - 10],
    };
    let bytes = wire(&biggest);
    assert_eq!(read_frame(&mut bytes.as_slice()).unwrap(), biggest);
    let over = Frame {
        body: vec![1; MAX_FRAME - 9],
        ..biggest
    };
    let err = write_frame(&mut Vec::new(), &over).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    let err = write_frame_async(&mut Vec::new(), &over).await.unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);

    // A length too short to hold the kind and child is not a frame.
    let short = [3u8, 0, 0, 0, 1, 0, 0];
    assert!(matches!(
        read_frame(&mut short.as_slice()),
        Err(FrameError::Io(err)) if err.kind() == io::ErrorKind::InvalidData
    ));
}

fn json_frame(kind: u16, child: u64, body: &str) -> Frame {
    Frame {
        kind,
        child,
        body: body.as_bytes().to_vec(),
    }
}

fn binary_frame(kind: u16, child: u64, header: &str, payload: &[u8]) -> Frame {
    let mut body = (header.len() as u32).to_le_bytes().to_vec();
    body.extend(header.as_bytes());
    body.extend(payload);
    Frame { kind, child, body }
}

#[test]
fn unknown_json_fields_are_ignored() {
    let hello = json_frame(
        kind::HELLO,
        0,
        r#"{"magic":"feresa-helper","versions":[1,2],"later":{"x":[1]},"token":"t","data_dir":"d"}"#,
    );
    assert_eq!(
        ToHelper::from_frame(hello).unwrap(),
        ToHelper::Hello(Hello {
            magic: MAGIC.to_string(),
            versions: [1, 2],
            token: "t".to_string(),
            data_dir: "d".to_string(),
        })
    );

    let welcome = json_frame(
        kind::WELCOME,
        0,
        r#"{"version":1,"helper_build":"b","pid":3,"uptime":5,"children":[
            {"key":"k","child":1,"pid":4,"tag":"","alive":true,"first_kept":1,"last_seq":0,"cpu":9}
        ]}"#,
    );
    assert_eq!(
        FromHelper::from_frame(welcome).unwrap(),
        FromHelper::Welcome(Welcome {
            version: 1,
            helper_build: "b".to_string(),
            pid: 3,
            children: vec![ChildInfo {
                key: "k".to_string(),
                child: 1,
                pid: 4,
                tag: String::new(),
                alive: true,
                first_kept: 1,
                last_seq: 0,
                console: None,
            }],
        })
    );

    let spawn = json_frame(
        kind::SPAWN,
        0,
        r#"{"key":"k","mode":{"kind":"console","cols":10,"rows":5,"later":1},"exe":"e",
            "args":[],"cwd":"c","env":[["A","B"]],"input":"AAE=","tag":"t","priority":"low"}"#,
    );
    assert_eq!(
        ToHelper::from_frame(spawn).unwrap(),
        ToHelper::Spawn(Spawn {
            key: "k".to_string(),
            mode: Mode::Console { cols: 10, rows: 5 },
            exe: "e".to_string(),
            args: Vec::new(),
            cwd: "c".to_string(),
            env: vec![("A".to_string(), "B".to_string())],
            input: vec![0, 1],
            tag: "t".to_string(),
        })
    );

    let detach = json_frame(kind::DETACH, 0, r#"{"reason":"update"}"#);
    assert_eq!(ToHelper::from_frame(detach).unwrap(), ToHelper::Detach);

    let out = binary_frame(
        kind::OUT,
        4,
        r#"{"seq":2,"at_ms":-5,"offset":10,"stream":"stdout"}"#,
        b"hi",
    );
    assert_eq!(
        FromHelper::from_frame(out).unwrap(),
        FromHelper::Record {
            child: 4,
            record: Record {
                seq: 2,
                at_ms: -5,
                body: RecordBody::Out {
                    offset: 10,
                    bytes: b"hi".to_vec(),
                },
            },
        }
    );

    let write = binary_frame(
        kind::WRITE,
        4,
        r#"{"after":1,"tag":"x","last":true,"urgent":false}"#,
        b"",
    );
    assert_eq!(
        ToHelper::from_frame(write).unwrap(),
        ToHelper::Write {
            child: 4,
            after: 1,
            tag: "x".to_string(),
            last: true,
            bytes: Vec::new(),
        }
    );

    let exit = json_frame(
        kind::EXIT,
        4,
        r#"{"seq":3,"at_ms":7,"code":2,"stderr_tail":"e","signal":null}"#,
    );
    assert_eq!(
        FromHelper::from_frame(exit).unwrap(),
        FromHelper::Record {
            child: 4,
            record: Record {
                seq: 3,
                at_ms: 7,
                body: RecordBody::Exit {
                    code: Some(2),
                    stderr_tail: "e".to_string(),
                },
            },
        }
    );
}

#[test]
fn a_binary_header_longer_than_its_body_is_malformed() {
    let mut frame = binary_frame(kind::OUT, 1, r#"{"seq":1,"at_ms":0,"offset":0}"#, b"");
    frame.body[0] = 200;
    assert!(matches!(
        FromHelper::from_frame(frame),
        Err(MessageError::Malformed(_))
    ));
    let truncated = Frame {
        kind: kind::WRITE,
        child: 1,
        body: vec![1, 0],
    };
    assert!(matches!(
        ToHelper::from_frame(truncated),
        Err(MessageError::Malformed(_))
    ));
}

#[test]
fn bodies_past_their_limits_are_refused() {
    let spawn = |tag_len: usize, env_len: usize| Spawn {
        key: KEY.to_string(),
        mode: Mode::Piped,
        exe: "e".to_string(),
        args: Vec::new(),
        cwd: "c".to_string(),
        env: vec![("BIG".to_string(), "x".repeat(env_len))],
        input: Vec::new(),
        tag: "t".repeat(tag_len),
    };
    assert!(ToHelper::from_frame(ToHelper::Spawn(spawn(MAX_SPAWN_TAG, 1000)).to_frame()).is_ok());
    assert!(matches!(
        ToHelper::from_frame(ToHelper::Spawn(spawn(MAX_SPAWN_TAG + 1, 1000)).to_frame()),
        Err(MessageError::TooLarge(_))
    ));
    assert!(matches!(
        ToHelper::from_frame(ToHelper::Spawn(spawn(10, MAX_SPAWN)).to_frame()),
        Err(MessageError::TooLarge(_))
    ));

    let write = |tag_len: usize| ToHelper::Write {
        child: 1,
        after: 0,
        tag: "t".repeat(tag_len),
        last: true,
        bytes: Vec::new(),
    };
    assert!(ToHelper::from_frame(write(MAX_WRITE_TAG).to_frame()).is_ok());
    assert!(matches!(
        ToHelper::from_frame(write(MAX_WRITE_TAG + 1).to_frame()),
        Err(MessageError::TooLarge(_))
    ));
}

#[test]
fn negotiation_picks_the_highest_common_version_or_none() {
    assert_eq!(negotiate([1, 2], [2, 3]), Some(2));
    assert_eq!(negotiate([2, 3], [1, 2]), Some(2));
    assert_eq!(negotiate([1, 1], [2, 2]), None);
    assert_eq!(negotiate([1, 5], [2, 3]), Some(3));
    assert_eq!(negotiate(PROTOCOL, PROTOCOL), Some(PROTOCOL[1]));
    assert_eq!(
        negotiate([3, 1], [1, 3]),
        None,
        "a range upside down is no range"
    );
}

#[tokio::test]
async fn a_write_over_960_kib_splits_and_rejoins() {
    let tag = r#"{"k":"input","n":12}"#;
    let message: Vec<u8> = (0..3 * MAX_WRITE_CHUNK + 12_345)
        .map(|i| (i % 251) as u8)
        .collect();
    let writes = write_chunks(5, 777, tag, &message);
    assert_eq!(writes.len(), 4);

    let mut joiner = ChunkJoiner::default();
    let mut joined = Vec::new();
    for (i, write) in writes.into_iter().enumerate() {
        let ToHelper::Write {
            child,
            after,
            tag: chunk_tag,
            last,
            bytes,
        } = write.clone()
        else {
            panic!("not a Write: {write:?}");
        };
        assert_eq!((child, after, chunk_tag.as_str()), (5, 777, tag));
        assert!(bytes.len() <= MAX_WRITE_CHUNK);
        assert_eq!(last, i == 3, "only the final chunk is last");

        // Over the pipe to the helper, which echoes the chunk as it was split.
        let frame = write.to_frame();
        assert!(frame.body.len() + 10 <= MAX_FRAME);
        let mut sent = Vec::new();
        write_frame_async(&mut sent, &frame).await.unwrap();
        let ToHelper::Write { bytes, .. } =
            ToHelper::from_frame(read_frame_async(&mut sent.as_slice()).await.unwrap()).unwrap()
        else {
            unreachable!()
        };
        let echo = FromHelper::Record {
            child,
            record: record(
                i as u64 + 1,
                RecordBody::In {
                    after,
                    tag: chunk_tag,
                    last,
                    bytes,
                },
            ),
        };
        let FromHelper::Record {
            record:
                Record {
                    body: RecordBody::In { last, bytes, .. },
                    ..
                },
            ..
        } = FromHelper::from_frame(read_frame(&mut wire(&echo.to_frame()).as_slice()).unwrap())
            .unwrap()
        else {
            unreachable!()
        };
        match joiner.push(bytes, last) {
            Some(whole) => joined.push(whole),
            None => assert!(!last),
        }
    }
    assert_eq!(joined, vec![message]);

    // The largest tag, every byte escaped in JSON, still fits a full chunk in one frame.
    let worst_tag = "\u{1}".repeat(MAX_WRITE_TAG);
    let biggest = write_chunks(1, u64::MAX, &worst_tag, &vec![0; MAX_WRITE_CHUNK]);
    assert_eq!(biggest.len(), 1);
    write_frame(&mut Vec::new(), &biggest[0].to_frame()).unwrap();

    let empty = write_chunks(1, 3, tag, b"");
    assert_eq!(
        empty,
        vec![ToHelper::Write {
            child: 1,
            after: 3,
            tag: tag.to_string(),
            last: true,
            bytes: Vec::new(),
        }]
    );
    let mut joiner = ChunkJoiner::default();
    assert_eq!(joiner.push(Vec::new(), true), Some(Vec::new()));
    assert_eq!(joiner.push(b"ab".to_vec(), false), None);
    assert_eq!(joiner.push(b"cd".to_vec(), true), Some(b"abcd".to_vec()));
    assert_eq!(joiner.push(b"e".to_vec(), true), Some(b"e".to_vec()));
}

#[test]
fn a_tape_reads_back_its_records() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tapes").join(format!("{KEY}.tape"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let tag = r#"{"kind":"chat","thread_id":"th-1"}"#;
    let records = some_records();

    let mut tape = TapeWriter::create(&path, KEY, tag).unwrap();
    for record in &records[..4] {
        tape.append(record).unwrap();
    }
    drop(tape);
    let read = read_tape(&path).unwrap();
    assert_eq!(read.format, 1);
    assert_eq!(read.key, KEY);
    assert_eq!(read.tag, tag);
    assert_eq!(read.records, records[..4]);

    // A later core carries on the same tape.
    let mut tape = TapeWriter::reopen(&path).unwrap();
    for record in &records[4..] {
        tape.append(record).unwrap();
    }
    drop(tape);
    assert_eq!(read_tape(&path).unwrap().records, records);

    // The layout: magic, format, header, then record frames exactly as on the pipe, child 0.
    let bytes = fs::read(&path).unwrap();
    let (magic, rest) = bytes.split_at(12);
    assert_eq!(magic, b"feresa-tape\n");
    assert_eq!(rest[..4], 1u32.to_le_bytes());
    let len = u32::from_le_bytes(rest[4..8].try_into().unwrap()) as usize;
    let header: serde_json::Value = serde_json::from_slice(&rest[8..8 + len]).unwrap();
    assert_eq!(header, serde_json::json!({ "key": KEY, "tag": tag }));
    let mut frames = &rest[8 + len..];
    for record in &records {
        let frame = read_frame(&mut frames).unwrap();
        assert_eq!(frame.child, 0);
        assert_eq!(
            frame,
            FromHelper::Record {
                child: 0,
                record: record.clone()
            }
            .to_frame()
        );
    }
    assert!(frames.is_empty());
}

#[test]
fn a_torn_last_frame_ends_the_tape_quietly() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("whole.tape");
    let records = some_records();
    let mut tape = TapeWriter::create(&path, KEY, "tag").unwrap();
    for record in &records[..3] {
        tape.append(record).unwrap();
    }
    let two = fs::metadata(&path).unwrap().len() as usize;
    tape.append(&records[3]).unwrap();
    drop(tape);
    let whole = fs::read(&path).unwrap();
    let last_len = whole.len() - two;

    let torn = dir.path().join("torn.tape");
    // Cuts inside the length, inside the kind and child, inside the JSON header, in the payload.
    for cut in [1, 3, 4, 9, 14, 16, 30, last_len - 1] {
        fs::write(&torn, &whole[..two + cut]).unwrap();
        let read = read_tape(&torn).unwrap();
        assert_eq!(
            read.records,
            records[..3],
            "cut {cut} bytes into the last frame"
        );

        // Carrying on drops the torn tail before appending.
        let mut tape = TapeWriter::reopen(&torn).unwrap();
        tape.append(&records[3]).unwrap();
        tape.append(&records[4]).unwrap();
        drop(tape);
        assert_eq!(read_tape(&torn).unwrap().records, records[..5]);
    }

    fs::write(&torn, &whole[..two]).unwrap();
    assert_eq!(read_tape(&torn).unwrap().records, records[..3]);

    fs::write(&torn, b"feresa-tape\n").unwrap();
    assert!(read_tape(&torn).is_err(), "a torn header is no tape");
    fs::write(&torn, b"not a tape at all").unwrap();
    assert!(matches!(read_tape(&torn), Err(TapeError::NotATape)));
    let mut newer = whole.clone();
    newer[12..16].copy_from_slice(&2u32.to_le_bytes());
    fs::write(&torn, &newer).unwrap();
    assert!(matches!(read_tape(&torn), Err(TapeError::Format(2))));
    assert!(matches!(
        read_tape(&dir.path().join("missing.tape")),
        Err(TapeError::Io(err)) if err.kind() == io::ErrorKind::NotFound
    ));
}

#[test]
fn a_stored_format_1_tape_still_reads() {
    let path = samples().join("tape-v1.tape");
    let tag = r#"{"kind":"chat","format":1,"thread_id":"th-1"}"#;
    if !path.exists() {
        fs::create_dir_all(samples()).unwrap();
        let mut tape = TapeWriter::create(&path, KEY, tag).unwrap();
        for record in some_records() {
            tape.append(&record).unwrap();
        }
        drop(tape);
        panic!("wrote the missing sample tape-v1.tape; commit it and run again");
    }
    let tape = read_tape(&path).unwrap();
    assert_eq!(tape.format, 1);
    assert_eq!(tape.key, KEY);
    assert_eq!(tape.tag, tag);
    assert_eq!(tape.records, some_records());
}

#[test]
fn a_program_is_known_by_every_name_an_update_gives_it() {
    let exe = "feresa-helper.exe";
    for running in [
        "feresa-helper.exe",
        "FERESA-HELPER.EXE",
        "feresa-helper.old.exe",
        "feresa-helper.old.exe.31337-1.failed",
        "feresa-helper.exe.31337-0.failed",
    ] {
        assert!(is_program(running, exe), "{running}");
    }
    for running in [
        "feresa-core.exe",
        "feresa-core.old.exe.31337-1.failed",
        "feresa-helper.exe.new",
        "feresa-helper.old.exe.failed",
        "feresa-helper.old.exe.31337.failed",
        "feresa-helper.old.exe.x-1.failed",
        "feresa-helper-other.exe",
        "feresa-helper",
    ] {
        assert!(!is_program(running, exe), "{running}");
    }
}

#[test]
fn pipe_name_is_stable_across_spellings_of_one_folder() {
    let name = pipe_name(Path::new(r"C:\X\Ünï cødé dir"));
    let hex = name
        .strip_prefix(r"\\.\pipe\feresa-helper-")
        .expect("the pipe's prefix");
    assert_eq!(hex.len(), 16);
    assert!(hex.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));

    for spelling in [
        r"C:\X\Ünï cødé dir\",
        r"C:\X\Ünï cødé dir\\",
        r"\\?\C:\X\Ünï cødé dir",
        r"\\?\C:\X\Ünï cødé dir\",
        r"c:\x\üNÏ CØDÉ DIR",
        r"C:/X/Ünï cødé dir/",
        r"C:\X\.\Ünï cødé dir",
        r"C:\X\other\..\Ünï cødé dir",
    ] {
        assert_eq!(pipe_name(Path::new(spelling)), name, "{spelling}");
    }
    assert_ne!(pipe_name(Path::new(r"C:\X\Ünï cødé dir 2")), name);
    assert_ne!(
        pipe_name(Path::new(r"C:\Users\Owner\AppData\Local\Feresa")),
        pipe_name(Path::new(r"C:\Users\Owner\AppData\Local\Feresa Dev"))
    );
}

#[test]
fn helper_json_reads_back_what_was_written() {
    let dir = tempfile::tempdir().unwrap();
    let file = HelperFile {
        pid: 4242,
        pipe: pipe_name(dir.path()),
        token: "00112233445566778899aabbccddeeff".to_string(),
        build: "0123456789abcdef".to_string(),
        protocol: PROTOCOL,
    };
    assert_eq!(
        HelperFile::read(dir.path()).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    file.write(dir.path()).unwrap();
    assert_eq!(HelperFile::read(dir.path()).unwrap(), file);
    let names: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, vec![HELPER_FILE], "no temp file left behind");
    assert_eq!(HELPER_FILE, "helper.json");
    assert_eq!(HELPER_LOCK, "helper.lock");

    fs::write(
        dir.path().join(HELPER_FILE),
        r#"{"pid":1,"pipe":"p","token":"t","build":"b","protocol":[1,2],"started":5}"#,
    )
    .unwrap();
    assert_eq!(HelperFile::read(dir.path()).unwrap().protocol, [1, 2]);

    fs::write(dir.path().join(HELPER_FILE), b"{").unwrap();
    assert_eq!(
        HelperFile::read(dir.path()).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );

    HelperFile::remove(dir.path()).unwrap();
    HelperFile::remove(dir.path()).unwrap();
    assert!(!dir.path().join(HELPER_FILE).exists());
}

#[test]
fn the_limits_are_the_spec_values() {
    assert_eq!(MAGIC, "feresa-helper");
    assert_eq!(PROTOCOL, [1, 3]);
    assert_eq!(MAX_FRAME, 1 << 20);
    assert_eq!(MAX_OUT, 64 << 10);
    assert_eq!(MAX_WRITE_CHUNK, 960 << 10);
    assert_eq!(MAX_SPAWN, 256 << 10);
    assert_eq!(MAX_SPAWN_TAG, 64 << 10);
    assert_eq!(MAX_WRITE_TAG, 4 << 10);
    assert_eq!(WINDOW, 8 << 20);
    assert_eq!(CHILD_UNSAVED, 64 << 20);
    assert_eq!(ALL_UNSAVED, 256 << 20);
    assert_eq!(STDIN_QUEUE, 16 << 20);
    assert_eq!(STDERR_TAIL, 64 << 10);
}
