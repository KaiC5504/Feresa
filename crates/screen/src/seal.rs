//! The stream between the two devices: each side makes a key for this one stream, the asking device signs both with
//! its own, and everything after that is encrypted and numbered.

use std::io::{self, ErrorKind};

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::agreement::{EphemeralPrivateKey, UnparsedPublicKey, X25519, agree_ephemeral};
use ring::hkdf::{HKDF_SHA256, KeyType, Salt};
use ring::rand::SystemRandom;
use ring::signature::{ED25519, Ed25519KeyPair, UnparsedPublicKey as Signer};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::PART_VERSION;

/// A device's public key.
pub type Id = [u8; 32];

const SAID: &[u8] = b"feresa screen 1";
/// In place of a version.
const FORGET: u32 = u32::MAX;
const MAX_HELLO: usize = 256;
const MAX_FRAME: usize = 16 << 20;

/// One frame of either side, as it goes on to the window or comes from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    Text(String),
    Bytes(Vec<u8>),
}

#[derive(Debug)]
pub enum Knocked {
    In(Box<(Sealer, Opener)>),
    /// The part there is of another version.
    OtherVersion,
    /// This device is not on its list.
    Unknown,
}

fn broken(what: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, what.to_owned())
}

async fn write(to: &mut (impl AsyncWrite + Unpin), bytes: &[u8]) -> io::Result<()> {
    let mut frame = (bytes.len() as u32).to_le_bytes().to_vec();
    frame.extend_from_slice(bytes);
    to.write_all(&frame).await?;
    to.flush().await
}

async fn read(from: &mut (impl AsyncRead + Unpin), most: usize) -> io::Result<Vec<u8>> {
    let len = from.read_u32_le().await? as usize;
    if len > most {
        return Err(broken("a frame is too long"));
    }
    let mut bytes = vec![0; len];
    from.read_exact(&mut bytes).await?;
    Ok(bytes)
}

struct Len32;
impl KeyType for Len32 {
    fn len(&self) -> usize {
        32
    }
}

/// What the asking device signs, and what the keys come from: both shares, in this order.
fn shares(asking: &[u8], answering: &[u8]) -> Vec<u8> {
    [SAID, &PART_VERSION.to_le_bytes(), asking, answering].concat()
}

/// The keys of the two directions, the asking device's first.
fn keys(secret: &[u8], both: &[u8]) -> io::Result<[LessSafeKey; 2]> {
    let from = Salt::new(HKDF_SHA256, both).extract(secret);
    let key = |way: &[u8]| {
        let mut bytes = [0; 32];
        from.expand(&[way], Len32)
            .and_then(|it| it.fill(&mut bytes))
            .and_then(|()| UnboundKey::new(&AES_256_GCM, &bytes))
            .map(LessSafeKey::new)
            .map_err(|_| broken("no key"))
    };
    Ok([key(b"asks")?, key(b"tells")?])
}

fn share() -> io::Result<(EphemeralPrivateKey, Vec<u8>)> {
    let made = EphemeralPrivateKey::generate(&X25519, &SystemRandom::new());
    let own = made.map_err(|_| broken("no random numbers"))?;
    let public = own.compute_public_key().map_err(|_| broken("no key"))?;
    Ok((own, public.as_ref().to_vec()))
}

fn agree(own: EphemeralPrivateKey, theirs: &[u8], both: &[u8]) -> io::Result<[LessSafeKey; 2]> {
    agree_ephemeral(own, &UnparsedPublicKey::new(&X25519, theirs), |secret| {
        keys(secret, both)
    })
    .map_err(|_| broken("the shares do not fit"))?
}

/// What came of a device that knocked.
#[derive(Debug)]
pub enum Met {
    In(Box<(Sealer, Opener)>),
    /// Take this one off the list. Anybody on the device may ask for it, as nobody gets in by it.
    Forget(Id),
    /// Not on the list, or it cannot prove that it is the one it says.
    Stranger,
}

/// Takes `id` off the list of the service at `to`.
pub async fn forget(to: &mut (impl AsyncWrite + Unpin), id: &Id) -> io::Result<()> {
    write(to, &[&FORGET.to_le_bytes()[..], id].concat()).await
}

/// The asking device's side; `key` is its secret key. It proves who it is, but is not told who answers: the core
/// there could answer in the service's place.
pub async fn knock(
    from: &mut (impl AsyncRead + Unpin),
    to: &mut (impl AsyncWrite + Unpin),
    key: &[u8; 32],
) -> io::Result<Knocked> {
    use ring::signature::KeyPair;
    let device = Ed25519KeyPair::from_seed_unchecked(key).map_err(|_| broken("not a key"))?;
    let (own, public) = share()?;
    let version = PART_VERSION.to_le_bytes();
    write(
        to,
        &[&version, device.public_key().as_ref(), &public].concat(),
    )
    .await?;
    let answer = read(from, MAX_HELLO).await?;
    let theirs = match answer.split_first() {
        Some((0, theirs)) => theirs,
        Some((1, _)) => return Ok(Knocked::OtherVersion),
        _ => return Ok(Knocked::Unknown),
    };
    let both = shares(&public, theirs);
    write(to, device.sign(&both).as_ref()).await?;
    let [asks, tells] = agree(own, theirs, &both)?;
    Ok(Knocked::In(Box::new((
        Sealer::new(asks),
        Opener::new(tells),
    ))))
}

/// The other side, which lets in only a device that is `trusted`.
pub async fn answer(
    from: &mut (impl AsyncRead + Unpin),
    to: &mut (impl AsyncWrite + Unpin),
    trusted: &[Id],
) -> io::Result<Met> {
    let hello = read(from, MAX_HELLO).await?;
    let Some((version, rest)) = hello.split_first_chunk::<4>() else {
        return Err(broken("no hello"));
    };
    let version = u32::from_le_bytes(*version);
    if ![PART_VERSION, FORGET].contains(&version) {
        write(to, &[1]).await?;
        return Ok(Met::Stranger);
    }
    let Some((id, theirs)) = rest.split_first_chunk::<32>() else {
        return Err(broken("no hello"));
    };
    if version == FORGET {
        return Ok(Met::Forget(*id));
    }
    if !trusted.contains(id) {
        write(to, &[2]).await?;
        return Ok(Met::Stranger);
    }
    let (own, public) = share()?;
    write(to, &[&[0], &public[..]].concat()).await?;
    let both = shares(theirs, &public);
    let signed = read(from, MAX_HELLO).await?;
    if Signer::new(&ED25519, id).verify(&both, &signed).is_err() {
        return Ok(Met::Stranger);
    }
    let [asks, tells] = agree(own, theirs, &both)?;
    Ok(Met::In(Box::new((Sealer::new(tells), Opener::new(asks)))))
}

fn nonce(count: &mut u64) -> Nonce {
    let mut bytes = [0; 12];
    bytes[..8].copy_from_slice(&count.to_le_bytes());
    *count += 1;
    Nonce::assume_unique_for_key(bytes)
}

#[derive(Debug)]
pub struct Sealer {
    key: LessSafeKey,
    count: u64,
}

impl Sealer {
    fn new(key: LessSafeKey) -> Self {
        Sealer { key, count: 0 }
    }

    pub async fn write(
        &mut self,
        to: &mut (impl AsyncWrite + Unpin),
        said: &Said,
    ) -> io::Result<()> {
        let mut bytes = said.to_bytes();
        let sealed =
            self.key
                .seal_in_place_append_tag(nonce(&mut self.count), Aad::empty(), &mut bytes);
        sealed.map_err(|_| broken("not sealed"))?;
        write(to, &bytes).await
    }
}

#[derive(Debug)]
pub struct Opener {
    key: LessSafeKey,
    count: u64,
}

impl Opener {
    fn new(key: LessSafeKey) -> Self {
        Opener { key, count: 0 }
    }

    /// Not cancel-safe.
    pub async fn read(&mut self, from: &mut (impl AsyncRead + Unpin)) -> io::Result<Said> {
        let mut bytes = read(from, MAX_FRAME).await?;
        let nonce = nonce(&mut self.count);
        let opened = self.key.open_in_place(nonce, Aad::empty(), &mut bytes);
        let opened = opened.map_err(|_| broken("a frame was changed on its way"))?;
        Said::from_bytes(opened)
    }
}

impl Said {
    pub fn to_bytes(&self) -> Vec<u8> {
        let (kind, body) = match self {
            Said::Text(text) => (0, text.as_bytes()),
            Said::Bytes(bytes) => (1, &bytes[..]),
        };
        // With room for the tag.
        let mut bytes = Vec::with_capacity(body.len() + 17);
        bytes.push(kind);
        bytes.extend_from_slice(body);
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> io::Result<Said> {
        match bytes.split_first() {
            Some((0, text)) => String::from_utf8(text.to_vec())
                .map(Said::Text)
                .map_err(|_| broken("not text")),
            Some((1, bytes)) => Ok(Said::Bytes(bytes.to_vec())),
            _ => Err(broken("a frame of no kind")),
        }
    }
}

#[cfg(test)]
mod tests {
    use ring::signature::KeyPair;
    use tokio::io::{duplex, split};

    use super::*;

    const KEY: [u8; 32] = [7; 32];

    fn id_of(key: &[u8; 32]) -> Id {
        let pair = Ed25519KeyPair::from_seed_unchecked(key).unwrap();
        pair.public_key().as_ref().try_into().unwrap()
    }

    async fn meet(key: [u8; 32], trusted: Vec<Id>) -> (io::Result<Knocked>, Met) {
        let (here, there) = duplex(1 << 16);
        let (mut from, mut to) = split(here);
        let (mut their_from, mut their_to) = split(there);
        let (knocked, answered) = tokio::join!(
            knock(&mut from, &mut to, &key),
            answer(&mut their_from, &mut their_to, &trusted),
        );
        (knocked, answered.unwrap())
    }

    #[tokio::test]
    async fn a_trusted_device_and_the_service_understand_each_other() {
        let (knocked, answered) = meet(KEY, vec![id_of(&KEY)]).await;
        let (Knocked::In(both), Met::In(theirs)) = (knocked.unwrap(), answered) else {
            panic!("not let in");
        };
        let (mut asks, mut hears) = *both;
        let (mut tells, mut listens) = *theirs;
        for said in [Said::Text("{}".into()), Said::Bytes(vec![1, 2, 3])] {
            let mut wire = Vec::new();
            asks.write(&mut wire, &said).await.unwrap();
            assert_eq!(listens.read(&mut &wire[..]).await.unwrap(), said);
            let mut wire = Vec::new();
            tells.write(&mut wire, &said).await.unwrap();
            assert_eq!(hears.read(&mut &wire[..]).await.unwrap(), said);
        }
    }

    #[tokio::test]
    async fn a_device_that_is_not_on_the_list_is_turned_away() {
        let (knocked, answered) = meet(KEY, vec![id_of(&[8; 32])]).await;
        assert!(matches!(knocked, Ok(Knocked::Unknown)));
        assert!(matches!(answered, Met::Stranger));
    }

    #[tokio::test]
    async fn nobody_gets_in_with_the_id_of_a_trusted_device_alone() {
        let (here, there) = duplex(1 << 16);
        let (mut from, mut to) = split(here);
        let (mut their_from, mut their_to) = split(there);
        let trusted = [id_of(&KEY)];
        let pretend = async {
            let (_, public) = share().unwrap();
            let hello = [&PART_VERSION.to_le_bytes()[..], &trusted[0], &public].concat();
            write(&mut to, &hello).await.unwrap();
            let theirs = read(&mut from, MAX_HELLO).await.unwrap();
            let other = Ed25519KeyPair::from_seed_unchecked(&[8; 32]).unwrap();
            let signed = other.sign(&shares(&public, &theirs[1..]));
            write(&mut to, signed.as_ref()).await.unwrap();
        };
        let (answered, ()) =
            tokio::join!(answer(&mut their_from, &mut their_to, &trusted), pretend);
        assert!(matches!(answered.unwrap(), Met::Stranger));
    }

    #[tokio::test]
    async fn a_frame_that_was_changed_or_sent_twice_is_refused() {
        let (knocked, answered) = meet(KEY, vec![id_of(&KEY)]).await;
        let (Knocked::In(mut both), Met::In(mut theirs)) = (knocked.unwrap(), answered) else {
            panic!("not let in");
        };
        let (asks, listens) = (&mut both.0, &mut theirs.1);
        let mut wire = Vec::new();
        asks.write(&mut wire, &Said::Text("yes".into()))
            .await
            .unwrap();
        listens.read(&mut &wire[..]).await.unwrap();
        assert!(listens.read(&mut &wire[..]).await.is_err(), "sent twice");

        let mut wire = Vec::new();
        asks.write(&mut wire, &Said::Text("yes".into()))
            .await
            .unwrap();
        *wire.last_mut().unwrap() ^= 1;
        assert!(listens.read(&mut &wire[..]).await.is_err(), "changed");
    }

    #[tokio::test]
    async fn a_part_of_another_version_says_so() {
        let mut hello = (PART_VERSION + 1).to_le_bytes().to_vec();
        hello.extend([0; 64]);
        let mut asked = Vec::new();
        write(&mut asked, &hello).await.unwrap();
        let mut answered = Vec::new();
        let got = answer(&mut &asked[..], &mut answered, &[]).await.unwrap();
        assert!(matches!(got, Met::Stranger));
        assert_eq!(answered, [1, 0, 0, 0, 1]);
    }

    #[tokio::test]
    async fn a_device_can_be_taken_off_the_list() {
        let mut asked = Vec::new();
        forget(&mut asked, &[9; 32]).await.unwrap();
        let got = answer(&mut &asked[..], &mut Vec::new(), &[[9; 32]]).await;
        assert!(matches!(got.unwrap(), Met::Forget(id) if id == [9; 32]));
    }
}
