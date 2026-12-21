use std::error::Error;
use std::fmt;
use std::io::{self, Read, Write};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::MAX_FRAME;

/// The bytes `Header::len` counts besides the body.
const KIND_AND_CHILD: usize = 10;

/// The start of every frame: little-endian `u32` length (the bytes after it), `u16` kind,
/// `u64` child number. Byte-stable forever.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub len: u32,
    pub kind: u16,
    pub child: u64,
}

impl Header {
    pub const SIZE: usize = 14;

    pub fn to_bytes(&self) -> [u8; Self::SIZE] {
        let mut bytes = [0; Self::SIZE];
        bytes[..4].copy_from_slice(&self.len.to_le_bytes());
        bytes[4..6].copy_from_slice(&self.kind.to_le_bytes());
        bytes[6..].copy_from_slice(&self.child.to_le_bytes());
        bytes
    }

    pub fn from_bytes(bytes: [u8; Self::SIZE]) -> Header {
        let (len, rest) = bytes.split_at(4);
        let (kind, child) = rest.split_at(2);
        Header {
            len: u32::from_le_bytes(len.try_into().unwrap()),
            kind: u16::from_le_bytes(kind.try_into().unwrap()),
            child: u64::from_le_bytes(child.try_into().unwrap()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: u16,
    pub child: u64,
    pub body: Vec<u8>,
}

impl Frame {
    pub fn header(&self) -> Header {
        Header {
            len: (KIND_AND_CHILD + self.body.len()) as u32,
            kind: self.kind,
            child: self.child,
        }
    }

    /// The frame as it goes on the wire, refused when its length would pass `MAX_FRAME`.
    pub fn encode(&self) -> io::Result<Vec<u8>> {
        if KIND_AND_CHILD + self.body.len() > MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "a frame of kind {} with {} body bytes is over the limit",
                    self.kind,
                    self.body.len()
                ),
            ));
        }
        let mut bytes = Vec::with_capacity(Header::SIZE + self.body.len());
        bytes.extend_from_slice(&self.header().to_bytes());
        bytes.extend_from_slice(&self.body);
        Ok(bytes)
    }
}

#[derive(Debug)]
pub enum FrameError {
    /// The length field said more than `MAX_FRAME`; nothing after it was read.
    TooLarge(u32),
    Io(io::Error),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrameError::TooLarge(len) => write!(f, "a frame of {len} bytes is over the limit"),
            FrameError::Io(err) => err.fmt(f),
        }
    }
}

impl Error for FrameError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            FrameError::TooLarge(_) => None,
            FrameError::Io(err) => Some(err),
        }
    }
}

impl From<io::Error> for FrameError {
    fn from(err: io::Error) -> Self {
        FrameError::Io(err)
    }
}

fn body_len(len: [u8; 4]) -> Result<usize, FrameError> {
    let len = u32::from_le_bytes(len);
    if len as usize > MAX_FRAME {
        return Err(FrameError::TooLarge(len));
    }
    (len as usize).checked_sub(KIND_AND_CHILD).ok_or_else(|| {
        FrameError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("a frame length of {len} cannot hold its kind and child"),
        ))
    })
}

fn frame(kind_and_child: [u8; KIND_AND_CHILD], body: Vec<u8>) -> Frame {
    let (kind, child) = kind_and_child.split_at(2);
    Frame {
        kind: u16::from_le_bytes(kind.try_into().unwrap()),
        child: u64::from_le_bytes(child.try_into().unwrap()),
        body,
    }
}

/// End of input before a whole frame is `FrameError::Io` with `UnexpectedEof`.
pub fn read_frame(r: &mut impl Read) -> Result<Frame, FrameError> {
    let mut len = [0; 4];
    r.read_exact(&mut len)?;
    let body_len = body_len(len)?;
    let mut kind_and_child = [0; KIND_AND_CHILD];
    r.read_exact(&mut kind_and_child)?;
    let mut body = vec![0; body_len];
    r.read_exact(&mut body)?;
    Ok(frame(kind_and_child, body))
}

/// Does not flush.
pub fn write_frame(w: &mut impl Write, f: &Frame) -> io::Result<()> {
    w.write_all(&f.encode()?)
}

/// Not cancel-safe: a frame half read when the future is dropped is lost, so keep one reader
/// task per stream rather than racing this in `select!`.
pub async fn read_frame_async(r: &mut (impl AsyncRead + Unpin)) -> Result<Frame, FrameError> {
    let mut len = [0; 4];
    r.read_exact(&mut len).await?;
    let body_len = body_len(len)?;
    let mut kind_and_child = [0; KIND_AND_CHILD];
    r.read_exact(&mut kind_and_child).await?;
    let mut body = vec![0; body_len];
    r.read_exact(&mut body).await?;
    Ok(frame(kind_and_child, body))
}

/// Does not flush.
pub async fn write_frame_async(w: &mut (impl AsyncWrite + Unpin), f: &Frame) -> io::Result<()> {
    w.write_all(&f.encode()?).await
}
