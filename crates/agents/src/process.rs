//! One agent program running as a child: lines in on stdin, lines out on stdout, and an end
//! that takes its whole process tree with it.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io;
use std::os::windows::io::{AsHandle, AsRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::process::Stdio;
use std::ptr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use windows_sys::Win32::Foundation::ERROR_OPERATION_ABORTED;
use windows_sys::Win32::System::IO::CancelIoEx;
use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED};

use crate::alone::spawn_alone;
use crate::job::Job;
use crate::lines::MAX_LINE;

const STDERR_TAIL: usize = 64 << 10;
/// Pause before reading stderr again after a read error, so a lasting error cannot spin.
const STDERR_RETRY: Duration = Duration::from_millis(10);
/// Between two tries of `end_idle_read`: the first can come before the read has begun.
const IDLE_AGAIN: Duration = Duration::from_millis(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spawn {
    pub exe: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    Line(String),
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exit {
    pub code: Option<i32>,
    pub stderr_tail: String,
}

pub struct AgentProcess {
    job: Job,
    child: Child,
    pid: u32,
    stdin: Option<ChildStdin>,
    stdout: Lines<BufReader<ChildStdout>>,
    stdout_pipe: OwnedHandle,
    stderr_tail: Arc<Mutex<Tail>>,
    stderr_reader: Option<JoinHandle<()>>,
    stderr_pipe: OwnedHandle,
    /// Told when a read of stderr got nothing: the pipe was empty, or it cannot be read.
    stderr_idle: Arc<Notify>,
    exited: bool,
}

impl AgentProcess {
    /// Must be called inside a tokio runtime: stderr is read by a task of its own.
    pub fn spawn(spec: Spawn) -> io::Result<AgentProcess> {
        let job = Job::new()?;
        let mut command = Command::new(&spec.exe);
        command
            .args(&spec.args)
            .current_dir(&spec.cwd)
            .env_clear()
            .envs(spec.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED)
            .kill_on_drop(true);
        let mut child = spawn_alone(&mut command)?;
        let pid = child
            .id()
            .ok_or_else(|| io::Error::other("the child has no process id"))?;
        job.adopt_suspended(&child)?;
        let stdin = piped(child.stdin.take())?;
        let stdout = piped(child.stdout.take())?;
        let stderr = piped(child.stderr.take())?;
        let stdout_pipe = stdout.as_handle().try_clone_to_owned()?;
        let stderr_pipe = stderr.as_handle().try_clone_to_owned()?;
        let stderr_tail = Arc::new(Mutex::new(Tail::default()));
        let stderr_idle = Arc::new(Notify::new());
        let stderr_reader =
            tokio::spawn(keep_tail(stderr, stderr_tail.clone(), stderr_idle.clone()));
        Ok(AgentProcess {
            job,
            child,
            pid,
            stdin: Some(stdin),
            stdout: Lines::new(BufReader::with_capacity(1 << 16, stdout), MAX_LINE),
            stdout_pipe,
            stderr_tail,
            stderr_reader: Some(stderr_reader),
            stderr_pipe,
            stderr_idle,
            exited: false,
        })
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Adds `'\n'` and flushes, waiting until the child has taken the line. Not cancel-safe:
    /// a cancelled call may have sent part of the line. A write stuck on a child that stopped
    /// reading ends only through `kill_tree` or `stop`.
    pub async fn write_line(&mut self, line: &str) -> io::Result<()> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "stdin is closed"))?;
        stdin.write_all(line.as_bytes()).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await
    }

    /// The next stdout line. Cancel-safe: a line cut short by a cancelled call is completed by
    /// the next one.
    pub async fn next_line(&mut self) -> Output {
        self.stdout.next().await
    }

    /// The next stdout line, as `next_line`, except that once the program itself has exited the
    /// lines still in the pipe arrive and then `Closed`, even while a grandchild that inherited
    /// stdout keeps it open. Cancel-safe.
    pub async fn next_line_or_exit(&mut self) -> Output {
        if !self.exited {
            tokio::select! {
                output = self.stdout.next() => return output,
                _ = self.child.wait() => self.exited = true,
            }
        }
        loop {
            end_idle_read(&self.stdout_pipe);
            if let Ok(output) = tokio::time::timeout(IDLE_AGAIN, self.stdout.next()).await {
                return output;
            }
        }
    }

    pub fn close_stdin(&mut self) {
        self.stdin = None;
    }

    /// Ends every process of the tree at once.
    pub fn kill_tree(&mut self) {
        if let Err(error) = self.job.terminate() {
            tracing::warn!(%error, pid = self.pid, "could not end the job; killing the root only");
            let _ = self.child.start_kill();
        }
    }

    /// Live processes in the tree.
    pub fn tree_size(&self) -> u32 {
        self.job.active_processes().unwrap_or_else(|error| {
            tracing::warn!(%error, pid = self.pid, "could not count the processes in the job");
            0
        })
    }

    /// Waits for the program to exit. It does not read stdout: a program that fills the pipe
    /// never exits unless the caller keeps calling `next_line`, or uses `stop` instead.
    pub async fn wait(&mut self) -> Exit {
        let code = self
            .child
            .wait()
            .await
            .ok()
            .and_then(|status| status.code());
        self.read_stderr_left().await;
        let stderr_tail = self.tail().text();
        Exit { code, stderr_tail }
    }

    /// Once the program has exited, waits until all it wrote to stderr is in the tail. A
    /// grandchild that inherited the pipe can keep it open long after.
    async fn read_stderr_left(&mut self) {
        // A grandchild that never stops writing keeps the pipe from being empty. The pipe holds less
        // than this, so once this much more is read, all from before the exit is.
        let enough = self.tail().seen + 2 * STDERR_TAIL as u64;
        while let Some(reader) = self.stderr_reader.as_mut() {
            end_idle_read(&self.stderr_pipe);
            tokio::select! {
                _ = reader => self.stderr_reader = None,
                () = self.stderr_idle.notified() => return,
                () = tokio::time::sleep(IDLE_AGAIN) => if self.tail().seen >= enough {
                    return;
                },
            }
        }
    }

    fn tail(&self) -> MutexGuard<'_, Tail> {
        self.stderr_tail
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends input, waits up to `grace` for the program to leave by itself, then kills the tree.
    pub async fn stop(mut self, grace: Duration) -> Exit {
        self.close_stdin();
        if tokio::time::timeout(grace, self.exit_reading_stdout())
            .await
            .is_err()
        {
            self.kill_tree();
        }
        self.wait().await
    }

    /// Waits for the program to exit while discarding its stdout, so a program blocked on a
    /// full pipe can still finish and leave.
    async fn exit_reading_stdout(&mut self) {
        let exited = self.child.wait();
        tokio::pin!(exited);
        let mut open = true;
        loop {
            tokio::select! {
                _ = &mut exited => return,
                output = self.stdout.next(), if open => open = output != Output::Closed,
            }
        }
    }
}

impl Drop for AgentProcess {
    fn drop(&mut self) {
        self.kill_tree();
        if let Some(reader) = self.stderr_reader.take() {
            reader.abort();
        }
    }
}

fn piped<T>(pipe: Option<T>) -> io::Result<T> {
    pipe.ok_or_else(|| io::Error::other("a standard stream of the child is not piped"))
}

/// Ends a read that waits on an empty pipe; one that has data keeps it. A read of a program's
/// output ended so after the program's exit has therefore missed nothing the program wrote, which
/// no time limit can promise on a busy machine.
fn end_idle_read(pipe: &OwnedHandle) {
    // SAFETY: the handle is open, and a null OVERLAPPED stands for every read on the pipe. With no
    // read waiting it fails, and changes nothing.
    unsafe { CancelIoEx(pipe.as_raw_handle(), ptr::null()) };
}

/// Reads stderr to its end so the program never blocks on it, keeping only the last bytes.
async fn keep_tail(mut stderr: ChildStderr, tail: Arc<Mutex<Tail>>, idle: Arc<Notify>) {
    let mut chunk = vec![0; 8192];
    loop {
        match stderr.read(&mut chunk).await {
            Ok(0) => return,
            Ok(read) => tail
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(&chunk[..read]),
            // Giving up would leave the program to block once the pipe is full.
            Err(error) => {
                idle.notify_one();
                if error.raw_os_error() != Some(ERROR_OPERATION_ABORTED as i32) {
                    tokio::time::sleep(STDERR_RETRY).await;
                }
            }
        }
    }
}

/// The last `STDERR_TAIL` bytes of stderr.
#[derive(Default)]
struct Tail {
    bytes: VecDeque<u8>,
    cut: bool,
    /// All that was ever pushed.
    seen: u64,
}

impl Tail {
    fn push(&mut self, chunk: &[u8]) {
        self.bytes.extend(chunk);
        self.seen += chunk.len() as u64;
        let excess = self.bytes.len().saturating_sub(STDERR_TAIL);
        if excess > 0 {
            self.bytes.drain(..excess);
            self.cut = true;
        }
    }

    fn text(&self) -> String {
        let bytes: Vec<u8> = self.bytes.iter().copied().collect();
        // The cut can land inside a UTF-8 character; its leftover continuation bytes would
        // decode as replacement characters.
        let skip = if self.cut {
            bytes
                .iter()
                .take(3)
                .take_while(|b| (**b & 0xC0) == 0x80)
                .count()
        } else {
            0
        };
        String::from_utf8_lossy(&bytes[skip..]).into_owned()
    }
}

pub(crate) struct Lines<R> {
    reader: R,
    max: usize,
    /// The line read so far; it survives a cancelled `next`.
    pending: Vec<u8>,
    /// Inside a line already known to be over `max`, reading on to its end.
    skipping: bool,
    closed: bool,
}

impl<R: AsyncBufRead + Unpin> Lines<R> {
    pub(crate) fn new(reader: R, max: usize) -> Lines<R> {
        Lines {
            reader,
            max,
            pending: Vec::new(),
            skipping: false,
            closed: false,
        }
    }

    pub(crate) async fn next(&mut self) -> Output {
        // Room for a line of `max` bytes and a `\r\n` terminator.
        let limit = self.max + 2;
        loop {
            if self.closed {
                return Output::Closed;
            }
            let room = (limit - self.pending.len()) as u64;
            // A read error ends stdout just as its end does; both leave `pending` unterminated.
            let _ = (&mut self.reader)
                .take(room)
                .read_until(b'\n', &mut self.pending)
                .await;
            let terminated = self.pending.last() == Some(&b'\n');
            if !terminated {
                if self.pending.len() < limit {
                    self.closed = true;
                } else {
                    self.skipping = true;
                    self.pending.clear();
                    continue;
                }
            }
            let mut bytes = std::mem::take(&mut self.pending);
            if std::mem::take(&mut self.skipping) {
                tracing::warn!(
                    max = self.max,
                    "dropped a stdout line over the length limit"
                );
                continue;
            }
            if terminated {
                bytes.pop();
                if bytes.last() == Some(&b'\r') {
                    bytes.pop();
                }
            } else if bytes.is_empty() {
                continue;
            }
            if bytes.len() > self.max {
                tracing::warn!(
                    max = self.max,
                    "dropped a stdout line over the length limit"
                );
                continue;
            }
            return Output::Line(
                String::from_utf8(bytes)
                    .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn read_all(input: &[u8], max: usize) -> Vec<String> {
        let mut lines = Lines::new(input, max);
        let mut got = Vec::new();
        while let Output::Line(line) = lines.next().await {
            got.push(line);
        }
        assert_eq!(lines.next().await, Output::Closed);
        got
    }

    #[tokio::test]
    async fn lines_at_the_limit_arrive_whole_and_longer_ones_are_dropped() {
        let input = b"abcd\nabcde\nab\r\nwxyz\r\nabcdefghijkl\r\n\nok\nabcde\r\nlast";
        assert_eq!(
            read_all(input, 4).await,
            ["abcd", "ab", "wxyz", "", "ok", "last"]
        );
    }

    #[tokio::test]
    async fn a_long_last_line_without_a_terminator_is_dropped() {
        assert_eq!(read_all(b"ok\nabcdefghij", 4).await, ["ok"]);
        assert_eq!(read_all(b"ok\nabcde", 4).await, ["ok"]);
        assert_eq!(read_all(b"", 4).await, Vec::<String>::new());
    }

    #[test]
    fn stderr_tail_drops_a_character_cut_in_half() {
        let mut tail = Tail::default();
        tail.push("é".as_bytes());
        tail.push(&vec![b'e'; STDERR_TAIL - 1]);
        assert_eq!(tail.text(), "e".repeat(STDERR_TAIL - 1));
    }

    #[test]
    fn stderr_tail_keeps_a_stray_byte_when_nothing_was_cut() {
        let mut tail = Tail::default();
        tail.push(&[0xA9, b'x']);
        assert_eq!(tail.text(), "\u{FFFD}x");
    }
}
