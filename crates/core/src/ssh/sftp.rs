//! A client of SFTP version 3, the one OpenSSH's server speaks, over the pipes of an `ssh` that
//! asked the host for its `sftp` subsystem.
//! <https://datatracker.ietf.org/doc/html/draft-ietf-secsh-filexfer-02>

use std::collections::HashMap;
use std::io::ErrorKind;
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use feresa_agents::spawn_alone;
use futures_util::future::BoxFuture;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

/// What every server takes in one read or write.
pub(super) const CHUNK: u32 = 32 * 1024;
/// A folder's names come at most this much at a time, and a file's bytes in chunks.
const LONGEST_REPLY: u32 = 1024 * 1024;
/// `ssh` gives up on an address after `ConnectTimeout`; signing in comes on top.
const CONNECT: Duration = Duration::from_secs(25);
const LAST_WORDS: Duration = Duration::from_secs(2);
const STDERR_KEPT: usize = 4_000;

/// Why there is no connection where something else came in place of the server's greeting.
pub(super) const TALKS: &str = "not SFTP";

const INIT: u8 = 1;
const OPEN: u8 = 3;
const CLOSE: u8 = 4;
const READ: u8 = 5;
const WRITE: u8 = 6;
const SETSTAT: u8 = 9;
const OPENDIR: u8 = 11;
const READDIR: u8 = 12;
const REMOVE: u8 = 13;
const REALPATH: u8 = 16;
const STAT: u8 = 17;
const RENAME: u8 = 18;
const EXTENDED: u8 = 200;

const VERSION: u8 = 2;
const STATUS: u8 = 101;
const HANDLE: u8 = 102;
const DATA: u8 = 103;
const NAME: u8 = 104;
const ATTRS: u8 = 105;

const STATUS_OK: u32 = 0;
const STATUS_EOF: u32 = 1;
const STATUS_NO_SUCH_FILE: u32 = 2;
const STATUS_DENIED: u32 = 3;

const FOR_READING: u32 = 0x01;
/// To write, made new, and refused when the name is taken.
const FOR_WRITING_NEW: u32 = 0x02 | 0x08 | 0x20;

/// Renames over a file that is there, in one step.
const POSIX_RENAME: &str = "posix-rename@openssh.com";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Failure {
    /// The connection ended or never came about, and what `ssh` said last.
    Gone(String),
    NotThere,
    Denied,
    Refused(String),
}

type Answer<T> = Result<T, Failure>;

/// A reply's kind and what follows its id.
type Reply = (u8, Vec<u8>);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Attrs {
    pub size: Option<u64>,
    pub mode: Option<u32>,
    /// The ids of its owner and its group.
    pub owner: Option<(u32, u32)>,
}

impl Attrs {
    fn is(self, kind: u32) -> bool {
        self.mode.is_some_and(|mode| mode & 0o170_000 == kind)
    }

    pub fn is_folder(self) -> bool {
        self.is(0o040_000)
    }

    pub fn is_link(self) -> bool {
        self.is(0o120_000)
    }

    /// Not a device or a pipe, which a read would wait on forever.
    pub fn is_file(self) -> bool {
        self.mode.is_none() || self.is(0o100_000)
    }
}

pub(super) struct Sftp {
    requests: mpsc::UnboundedSender<Vec<u8>>,
    waiting: Arc<Mutex<Waiting>>,
    next_id: AtomicU32,
    pub can_replace: bool,
    /// Ended with this.
    _ssh: Child,
}

#[derive(Default)]
struct Waiting {
    replies: HashMap<u32, oneshot::Sender<Reply>>,
    /// Why the connection ended.
    ended: Option<String>,
}

impl Sftp {
    pub async fn connect(mut command: Command) -> Answer<Sftp> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut ssh = spawn_alone(&mut command).map_err(|err| Failure::Gone(err.to_string()))?;
        let (Some(mut stdin), Some(mut stdout), Some(stderr)) =
            (ssh.stdin.take(), ssh.stdout.take(), ssh.stderr.take())
        else {
            return Err(Failure::Gone(String::new()));
        };
        let said = tokio::spawn(last_of(stderr));

        let mut hello = Packet::new(INIT);
        hello.u32(3);
        let hello = hello.done();
        let greeting = async {
            stdin.write_all(&hello).await?;
            stdin.flush().await?;
            read_packet(&mut stdout).await
        };
        let version = match tokio::time::timeout(CONNECT, greeting).await {
            Ok(Ok(packet)) if packet.first() == Some(&VERSION) => packet,
            Err(_) => return Err(Failure::Gone("Connection timed out".to_owned())),
            Ok(Err(err)) if err.kind() != ErrorKind::InvalidData => {
                return Err(Failure::Gone(last_words(said).await));
            }
            Ok(_) => return Err(Failure::Gone(TALKS.to_owned())),
        };
        let can_replace = offers(&version[1..], POSIX_RENAME);

        let (requests, mut queued) = mpsc::unbounded_channel::<Vec<u8>>();
        tokio::spawn(async move {
            while let Some(packet) = queued.recv().await {
                if stdin.write_all(&packet).await.is_err() || stdin.flush().await.is_err() {
                    break;
                }
            }
        });
        let waiting = Arc::new(Mutex::new(Waiting::default()));
        let answered = waiting.clone();
        tokio::spawn(async move {
            while let Ok(packet) = read_packet(&mut stdout).await {
                let mut fields = Fields(&packet);
                let (Some(kind), Some(id)) = (fields.u8(), fields.u32()) else {
                    break;
                };
                if let Some(reply) = lock(&answered).replies.remove(&id) {
                    let _ = reply.send((kind, fields.0.to_vec()));
                }
            }
            // Lets `ssh` end when it was this side that stopped reading.
            drop(stdout);
            let said = last_words(said).await;
            let mut waiting = lock(&answered);
            waiting.ended = Some(said);
            waiting.replies.clear();
        });
        Ok(Sftp {
            requests,
            waiting,
            next_id: AtomicU32::new(1),
            can_replace,
            _ssh: ssh,
        })
    }

    pub fn ended(&self) -> bool {
        lock(&self.waiting).ended.is_some() || self.requests.is_closed()
    }

    /// Sends before it returns, so requests reach the host in the order they were made.
    fn ask(&self, kind: u8, fill: impl FnOnce(&mut Packet)) -> BoxFuture<'static, Answer<Reply>> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut packet = Packet::new(kind);
        packet.u32(id);
        fill(&mut packet);
        let (reply, answer) = oneshot::channel();
        let waiting = self.waiting.clone();
        {
            let mut waiting = lock(&waiting);
            if waiting.ended.is_none() {
                waiting.replies.insert(id, reply);
            }
        }
        let _ = self.requests.send(packet.done());
        Box::pin(async move {
            answer.await.map_err(|_| {
                let said = lock(&waiting).ended.clone();
                Failure::Gone(said.unwrap_or_default())
            })
        })
    }

    async fn done(reply: impl Future<Output = Answer<Reply>>) -> Answer<()> {
        let (kind, body) = reply.await?;
        if kind == STATUS && Fields(&body).u32() == Some(STATUS_OK) {
            return Ok(());
        }
        Err(refusal(kind, &body))
    }

    /// The path in full, with its links followed.
    pub async fn real_path(&self, path: &str) -> Answer<String> {
        let (kind, body) = self.ask(REALPATH, |packet| packet.text(path)).await?;
        let mut fields = Fields(&body);
        match (kind, fields.u32(), fields.text()) {
            (NAME, Some(1..), Some(path)) => Ok(path),
            _ => Err(refusal(kind, &body)),
        }
    }

    /// Of what a link leads to.
    pub async fn stat(&self, path: &str) -> Answer<Attrs> {
        let (kind, body) = self.ask(STAT, |packet| packet.text(path)).await?;
        match (kind, Fields(&body).attrs()) {
            (ATTRS, Some(attrs)) => Ok(attrs),
            _ => Err(refusal(kind, &body)),
        }
    }

    /// Reads no further once it has `most` names. Links are links.
    pub async fn list(self: &Arc<Self>, path: &str, most: usize) -> Answer<Vec<(String, Attrs)>> {
        let folder = self
            .handle(self.ask(OPENDIR, |packet| packet.text(path)))
            .await?;
        let mut found = Vec::new();
        while found.len() < most {
            let (kind, body) = self
                .ask(READDIR, |packet| packet.bytes(&folder.handle))
                .await?;
            let mut fields = Fields(&body);
            if kind != NAME {
                if fields.u32() == Some(STATUS_EOF) {
                    break;
                }
                return Err(refusal(kind, &body));
            }
            for _ in 0..fields.u32().unwrap_or(0) {
                let (Some(name), Some(_), Some(attrs)) =
                    (fields.text(), fields.bytes(), fields.attrs())
                else {
                    return Err(refusal(kind, &body));
                };
                if name != "." && name != ".." {
                    found.push((name, attrs));
                }
            }
        }
        Ok(found)
    }

    pub async fn open(self: &Arc<Self>, path: &str) -> Answer<OpenFile> {
        self.handle(self.ask(OPEN, |packet| {
            packet.text(path);
            packet.u32(FOR_READING);
            packet.u32(0);
        }))
        .await
    }

    /// A new file, which only its owner may read when `private`.
    pub async fn create(self: &Arc<Self>, path: &str, private: bool) -> Answer<OpenFile> {
        self.handle(self.ask(OPEN, |packet| {
            packet.text(path);
            packet.u32(FOR_WRITING_NEW);
            packet.mode(private.then_some(0o600));
        }))
        .await
    }

    async fn handle(
        self: &Arc<Self>,
        reply: impl Future<Output = Answer<Reply>>,
    ) -> Answer<OpenFile> {
        let (kind, body) = reply.await?;
        match (kind, Fields(&body).bytes()) {
            (HANDLE, Some(handle)) => Ok(OpenFile {
                sftp: self.clone(),
                handle: handle.to_vec(),
                closed: false,
            }),
            _ => Err(refusal(kind, &body)),
        }
    }

    pub async fn set_mode(&self, path: &str, mode: u32) -> Answer<()> {
        Self::done(self.ask(SETSTAT, |packet| {
            packet.text(path);
            packet.mode(Some(mode & 0o7777));
        }))
        .await
    }

    pub async fn set_owner(&self, path: &str, (user, group): (u32, u32)) -> Answer<()> {
        Self::done(self.ask(SETSTAT, |packet| {
            packet.text(path);
            packet.u32(2);
            packet.u32(user);
            packet.u32(group);
        }))
        .await
    }

    pub async fn remove(&self, path: &str) -> Answer<()> {
        Self::done(self.ask(REMOVE, |packet| packet.text(path))).await
    }

    /// Fails when `to` is there.
    pub async fn rename(&self, from: &str, to: &str) -> Answer<()> {
        Self::done(self.ask(RENAME, |packet| {
            packet.text(from);
            packet.text(to);
        }))
        .await
    }

    /// Puts `from` in the place of `to` in one step. Only where the host `can_replace`.
    pub async fn replace(&self, from: &str, to: &str) -> Answer<()> {
        Self::done(self.ask(EXTENDED, |packet| {
            packet.text(POSIX_RENAME);
            packet.text(from);
            packet.text(to);
        }))
        .await
    }
}

/// Closed on the host when dropped.
pub(super) struct OpenFile {
    sftp: Arc<Sftp>,
    handle: Vec<u8>,
    closed: bool,
}

impl OpenFile {
    /// `len` bytes from `at`, or fewer where the file ends.
    pub async fn read(&self, at: u64, len: u32) -> Answer<Vec<u8>> {
        let mut got = Vec::new();
        while (got.len() as u32) < len {
            let (kind, body) = self
                .sftp
                .ask(READ, |packet| {
                    packet.bytes(&self.handle);
                    packet.u64(at + got.len() as u64);
                    packet.u32(len - got.len() as u32);
                })
                .await?;
            let mut fields = Fields(&body);
            match kind {
                DATA => match fields.bytes() {
                    Some(bytes) if !bytes.is_empty() => got.extend_from_slice(bytes),
                    _ => return Err(refusal(kind, &body)),
                },
                STATUS if fields.u32() == Some(STATUS_EOF) => break,
                _ => return Err(refusal(kind, &body)),
            }
        }
        Ok(got)
    }

    pub async fn write(&self, at: u64, bytes: Vec<u8>) -> Answer<()> {
        Sftp::done(self.sftp.ask(WRITE, |packet| {
            packet.bytes(&self.handle);
            packet.u64(at);
            packet.bytes(&bytes);
        }))
        .await
    }

    /// Says whether everything written was kept, which some disks tell only now.
    pub async fn close(mut self) -> Answer<()> {
        self.closed = true;
        let handle = std::mem::take(&mut self.handle);
        Sftp::done(self.sftp.ask(CLOSE, |packet| packet.bytes(&handle))).await
    }
}

impl Drop for OpenFile {
    fn drop(&mut self) {
        if !self.closed {
            drop(self.sftp.ask(CLOSE, |packet| packet.bytes(&self.handle)));
        }
    }
}

fn refusal(kind: u8, body: &[u8]) -> Failure {
    let mut fields = Fields(body);
    if kind != STATUS {
        return Failure::Refused("it sent an answer Feresa cannot read".to_owned());
    }
    match fields.u32() {
        Some(STATUS_NO_SUCH_FILE) => Failure::NotThere,
        Some(STATUS_DENIED) => Failure::Denied,
        _ => Failure::Refused(fields.text().unwrap_or_default()),
    }
}

/// Whether the server's greeting names the extension.
fn offers(greeting: &[u8], extension: &str) -> bool {
    let mut fields = Fields(greeting);
    fields.u32();
    while let (Some(name), Some(_)) = (fields.text(), fields.bytes()) {
        if name == extension {
            return true;
        }
    }
    false
}

async fn read_packet(from: &mut (impl AsyncRead + Unpin)) -> std::io::Result<Vec<u8>> {
    let len = from.read_u32().await?;
    if len == 0 || len > LONGEST_REPLY {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut packet = vec![0; len as usize];
    from.read_exact(&mut packet).await?;
    Ok(packet)
}

/// What `ssh` said last. A program it started can hold its pipe open for longer than it runs.
async fn last_words(said: JoinHandle<String>) -> String {
    let said = tokio::time::timeout(LAST_WORDS, said).await;
    said.map_or_else(|_| String::new(), Result::unwrap_or_default)
}

/// The end of what `ssh` says, once it has said it all.
async fn last_of(mut stderr: impl AsyncRead + Unpin) -> String {
    let mut said = Vec::new();
    let mut part = [0; 1024];
    while let Ok(read @ 1..) = stderr.read(&mut part).await {
        said.extend_from_slice(&part[..read]);
        let over = said.len().saturating_sub(STDERR_KEPT);
        said.drain(..over);
    }
    String::from_utf8_lossy(&said).trim().to_owned()
}

/// A request being put together, its length first.
struct Packet(Vec<u8>);

impl Packet {
    fn new(kind: u8) -> Packet {
        Packet(vec![0, 0, 0, 0, kind])
    }

    fn u32(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_be_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_be_bytes());
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.u32(bytes.len() as u32);
        self.0.extend_from_slice(bytes);
    }

    fn text(&mut self, text: &str) {
        self.bytes(text.as_bytes());
    }

    fn mode(&mut self, mode: Option<u32>) {
        self.u32(if mode.is_some() { 4 } else { 0 });
        if let Some(mode) = mode {
            self.u32(mode);
        }
    }

    fn done(mut self) -> Vec<u8> {
        let len = (self.0.len() - 4) as u32;
        self.0[..4].copy_from_slice(&len.to_be_bytes());
        self.0
    }
}

/// What is left to read of a reply; `None` where it is shorter than it says.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(taken)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|bytes| bytes[0])
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_be_bytes(self.take(8)?.try_into().ok()?))
    }

    fn bytes(&mut self) -> Option<&'a [u8]> {
        let len = self.u32()?;
        self.take(len as usize)
    }

    fn text(&mut self) -> Option<String> {
        Some(String::from_utf8_lossy(self.bytes()?).into_owned())
    }

    fn attrs(&mut self) -> Option<Attrs> {
        let flags = self.u32()?;
        let mut attrs = Attrs::default();
        if flags & 1 != 0 {
            attrs.size = Some(self.u64()?);
        }
        if flags & 2 != 0 {
            attrs.owner = Some((self.u32()?, self.u32()?));
        }
        if flags & 4 != 0 {
            attrs.mode = Some(self.u32()?);
        }
        if flags & 8 != 0 {
            self.take(8)?;
        }
        if flags & 0x8000_0000 != 0 {
            for _ in 0..self.u32()? {
                self.bytes()?;
                self.bytes()?;
            }
        }
        Some(attrs)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
