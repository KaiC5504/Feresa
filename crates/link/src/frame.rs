//! One JSON value on a stream: a little-endian `u32` length, then that many bytes.

use std::io::{self, ErrorKind};

use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// The most JSON bytes one frame carries.
pub const MAX_FRAME: usize = 32 << 20;

fn over_the_limit(kind: ErrorKind, len: usize) -> io::Error {
    io::Error::new(kind, format!("a frame of {len} bytes is over the limit"))
}

pub async fn write<T: Serialize + ?Sized>(
    to: &mut (impl AsyncWrite + Unpin + ?Sized),
    value: &T,
) -> io::Result<()> {
    let mut frame = vec![0; 4];
    serde_json::to_writer(&mut frame, value)?;
    let len = frame.len() - 4;
    if len > MAX_FRAME {
        return Err(over_the_limit(ErrorKind::InvalidInput, len));
    }
    frame[..4].copy_from_slice(&(len as u32).to_le_bytes());
    to.write_all(&frame).await?;
    to.flush().await
}

/// Not cancel-safe: a frame half read when the future is dropped is lost.
pub async fn read<T: DeserializeOwned>(
    from: &mut (impl AsyncRead + Unpin + ?Sized),
) -> io::Result<T> {
    read_up_to(from, MAX_FRAME).await
}

/// As `read`, for a frame of at most `max` JSON bytes.
pub(crate) async fn read_up_to<T: DeserializeOwned>(
    from: &mut (impl AsyncRead + Unpin + ?Sized),
    max: usize,
) -> io::Result<T> {
    let len = from.read_u32_le().await? as usize;
    if len > max {
        return Err(over_the_limit(ErrorKind::InvalidData, len));
    }
    // Grows with what arrives, not with what was claimed.
    let mut json = Vec::new();
    from.take(len as u64).read_to_end(&mut json).await?;
    if json.len() < len {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    serde_json::from_slice(&json).map_err(|err| io::Error::new(ErrorKind::InvalidData, err))
}
