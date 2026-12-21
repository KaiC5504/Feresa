use std::error::Error;
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::MAX_FRAME;
use crate::frame::{FrameError, read_frame};
use crate::record::{self, Record};

const MAGIC: &[u8; 12] = b"feresa-tape\n";
pub const TAPE_FORMAT: u32 = 1;

#[derive(Serialize, Deserialize)]
struct TapeHeader<S> {
    key: S,
    tag: S,
}

/// An agent's records as the core received them, read back after a core swap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tape {
    pub format: u32,
    pub key: String,
    pub tag: String,
    pub records: Vec<Record>,
}

#[derive(Debug)]
pub enum TapeError {
    Io(io::Error),
    /// No tape magic, or a header cut short.
    NotATape,
    /// A format this build does not know.
    Format(u32),
    Corrupt(String),
}

impl fmt::Display for TapeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TapeError::Io(err) => err.fmt(f),
            TapeError::NotATape => f.write_str("not a tape"),
            TapeError::Format(format) => write!(f, "tape format {format} is not known"),
            TapeError::Corrupt(why) => write!(f, "the tape is damaged: {why}"),
        }
    }
}

impl Error for TapeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            TapeError::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for TapeError {
    fn from(err: io::Error) -> Self {
        TapeError::Io(err)
    }
}

/// Appends records to a tape. Each append is one write call and nothing is buffered, so a record
/// is in the file once `append` returns.
pub struct TapeWriter {
    file: File,
}

impl TapeWriter {
    /// Starts a tape at `path`, replacing any file there.
    pub fn create(path: &Path, key: &str, tag: &str) -> io::Result<TapeWriter> {
        let header = serde_json::to_vec(&TapeHeader { key, tag })?;
        let mut start = Vec::with_capacity(MAGIC.len() + 8 + header.len());
        start.extend_from_slice(MAGIC);
        start.extend_from_slice(&TAPE_FORMAT.to_le_bytes());
        start.extend_from_slice(&(header.len() as u32).to_le_bytes());
        start.extend_from_slice(&header);
        let mut file = File::create(path)?;
        file.write_all(&start)?;
        Ok(TapeWriter { file })
    }

    /// Opens an existing tape to carry on after its last whole frame, cutting off a frame a
    /// crash left half written, so the next append does not land behind garbage.
    pub fn reopen(path: &Path) -> Result<TapeWriter, TapeError> {
        let mut file = OpenOptions::new().read(true).write(true).open(path)?;
        let file_len = file.metadata()?.len();
        let mut reader = BufReader::new(&file);
        read_start(&mut reader)?;
        let mut end = reader.stream_position()?;
        while end + 4 <= file_len {
            let mut len = [0; 4];
            reader.read_exact(&mut len)?;
            let len = u32::from_le_bytes(len) as u64;
            if !(10..=MAX_FRAME as u64).contains(&len) {
                return Err(TapeError::Corrupt(format!("a frame length of {len}")));
            }
            if end + 4 + len > file_len {
                break;
            }
            reader.seek_relative(len as i64)?;
            end += 4 + len;
        }
        drop(reader);
        file.set_len(end)?;
        file.seek(SeekFrom::Start(end))?;
        Ok(TapeWriter { file })
    }

    pub fn append(&mut self, record: &Record) -> io::Result<()> {
        self.file.write_all(&record::encode(0, record).encode()?)
    }
}

/// Reads a whole tape. A torn last frame, left by a crash mid-append, ends the records quietly.
pub fn read_tape(path: &Path) -> Result<Tape, TapeError> {
    let mut reader = BufReader::with_capacity(1 << 16, File::open(path)?);
    let (format, header) = read_start(&mut reader)?;
    let mut records = Vec::new();
    loop {
        let frame = match read_frame(&mut reader) {
            Ok(frame) => frame,
            Err(FrameError::Io(err)) if err.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(FrameError::Io(err)) if err.kind() != io::ErrorKind::InvalidData => {
                return Err(TapeError::Io(err));
            }
            Err(err) => return Err(TapeError::Corrupt(err.to_string())),
        };
        if !record::is_record(frame.kind) {
            return Err(TapeError::Corrupt(format!(
                "a frame of kind {} is not a record",
                frame.kind
            )));
        }
        records.push(record::decode(frame).map_err(|err| TapeError::Corrupt(err.to_string()))?);
    }
    Ok(Tape {
        format,
        key: header.key,
        tag: header.tag,
        records,
    })
}

fn read_start(reader: &mut impl Read) -> Result<(u32, TapeHeader<String>), TapeError> {
    let cut_short = |err: io::Error| match err.kind() {
        io::ErrorKind::UnexpectedEof => TapeError::NotATape,
        _ => TapeError::Io(err),
    };
    let mut magic = [0; MAGIC.len()];
    reader.read_exact(&mut magic).map_err(cut_short)?;
    if &magic != MAGIC {
        return Err(TapeError::NotATape);
    }
    let mut word = [0; 4];
    reader.read_exact(&mut word).map_err(cut_short)?;
    let format = u32::from_le_bytes(word);
    if format != TAPE_FORMAT {
        return Err(TapeError::Format(format));
    }
    reader.read_exact(&mut word).map_err(cut_short)?;
    let len = u32::from_le_bytes(word) as usize;
    if len > MAX_FRAME {
        return Err(TapeError::Corrupt(format!("a header of {len} bytes")));
    }
    let mut header = vec![0; len];
    reader.read_exact(&mut header).map_err(cut_short)?;
    let header =
        serde_json::from_slice(&header).map_err(|err| TapeError::Corrupt(err.to_string()))?;
    Ok((format, header))
}
