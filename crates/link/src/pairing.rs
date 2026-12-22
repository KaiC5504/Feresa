//! Pairing two devices: each shows six digits, and the owner says whether they are the same.
//!
//! The asker is bound to its nonce before it sees the other's, and the digits also come from
//! both keys, so a device in the middle cannot steer the two screens to the same digits.

use std::io::{self, ErrorKind};

use sha2::{Digest, Sha256};

use crate::{PeerId, Stream, frame};

type Nonce = [u8; 32];

/// The most JSON bytes of one message, since a stranger sends them.
const MAX_MESSAGE: usize = 4 << 10;
/// The most characters of a name.
const MAX_NAME: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Asks,
    Answers,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agreed {
    /// What both screens show.
    pub digits: String,
    /// The other device's name.
    pub name: String,
}

pub async fn exchange(
    stream: &mut Stream,
    side: Side,
    mine: PeerId,
    theirs: PeerId,
    name: &str,
) -> io::Result<Agreed> {
    let mut nonce = Nonce::default();
    getrandom::fill(&mut nonce).map_err(io::Error::other)?;
    let name = cut(name);
    let Stream { send, recv } = stream;
    match side {
        Side::Asks => {
            frame::write(send, &(commitment(&nonce), name)).await?;
            let (answered, their_name): (Nonce, String) =
                frame::read_up_to(recv, MAX_MESSAGE).await?;
            frame::write(send, &nonce).await?;
            Ok(Agreed {
                digits: digits(mine, theirs, &nonce, &answered),
                name: cut(&their_name),
            })
        }
        Side::Answers => {
            let (committed, their_name): ([u8; 32], String) =
                frame::read_up_to(recv, MAX_MESSAGE).await?;
            frame::write(send, &(nonce, name)).await?;
            let asked: Nonce = frame::read_up_to(recv, MAX_MESSAGE).await?;
            if commitment(&asked) != committed {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "the other device changed its number after seeing ours",
                ));
            }
            Ok(Agreed {
                digits: digits(theirs, mine, &asked, &nonce),
                name: cut(&their_name),
            })
        }
    }
}

/// Tells the other device whether the owner saw the same digits. True only when both said so.
pub async fn confirm(stream: &mut Stream, same: bool) -> io::Result<bool> {
    let told = frame::write(&mut stream.send, &same).await;
    if !same {
        return Ok(false);
    }
    // A device that said no may be gone already, which fails the write but not the read.
    let theirs: bool = frame::read_up_to(&mut stream.recv, MAX_MESSAGE).await?;
    if theirs {
        told?;
    }
    Ok(theirs)
}

fn cut(name: &str) -> String {
    name.chars().take(MAX_NAME).collect()
}

fn commitment(nonce: &Nonce) -> [u8; 32] {
    let hash = Sha256::new().chain_update(b"feresa pair v1");
    hash.chain_update(nonce).finalize().into()
}

fn digits(asker: PeerId, answerer: PeerId, asked: &Nonce, answered: &Nonce) -> String {
    let hash = Sha256::new()
        .chain_update(b"feresa digits v1")
        .chain_update(asker.0)
        .chain_update(answerer.0)
        .chain_update(asked)
        .chain_update(answered)
        .finalize();
    let number = u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]]);
    format!("{:06}", number % 1_000_000)
}
