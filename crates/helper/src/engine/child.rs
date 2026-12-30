//! A child's threads: stdout into Out records, stderr into its tail, stdin written in order,
//! and the exit rule.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Write};
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::sync::{Arc, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use feresa_helper_protocol::{Pass, RecordBody};
use windows_sys::Win32::Foundation::ERROR_OPERATION_ABORTED;
use windows_sys::Win32::Storage::FileSystem::ReadFile;
use windows_sys::Win32::System::IO::CancelSynchronousIo;
use windows_sys::Win32::System::Pipes::PeekNamedPipe;
use windows_sys::Win32::System::Threading::{
    GetCurrentThread, GetExitCodeProcess, INFINITE, WaitForSingleObject,
};

use super::pass::duplicate_here;
use super::spawn::check;
use super::{ChildState, Inner, State};

/// The threads block only on a pipe or the lock.
const STACK: usize = 256 << 10;
/// The most written to stdin at a time: what a helper that hands over must still finish.
const PIECE: usize = 16 << 10;
/// How much of `left` bytes the next write takes.
pub(super) fn piece(left: usize) -> usize {
    left.min(PIECE)
}

/// How long a thread told to stop reading has before it is told again: one that was only about to
/// read had nothing to cancel.
const PARK_AGAIN: Duration = Duration::from_millis(1);

const OUT: usize = 0;
const ERR: usize = 1;

/// One of the two threads that read a child.
#[derive(Default)]
pub(super) struct Reader {
    thread: Option<OwnedHandle>,
    reading: bool,
}

impl Reader {
    /// Ends its read if that waits on an empty pipe. It has then taken nothing.
    fn cancel(&self) {
        if let Some(thread) = &self.thread {
            // SAFETY: the thread's handle is open. With no read under way it fails.
            unsafe { CancelSynchronousIo(thread.as_raw_handle()) };
        }
    }
}

pub(super) fn run(inner: &Arc<Inner>, id: u64) -> io::Result<()> {
    let (stdin, stderr) = {
        let state = inner.lock();
        let handles = state.children.get(&id).and_then(|it| it.handles.as_ref());
        let Some(handles) = handles else {
            return Ok(());
        };
        (handles.stdin.is_some(), handles.stderr.is_some())
    };
    start(inner, "child stdout", move |inner| read_stdout(inner, id))?;
    if stdin {
        start(inner, "child stdin", move |inner| write_stdin(inner, id))?;
    }
    if stderr {
        start(inner, "child stderr", move |inner| read_stderr(inner, id))?;
    }
    start(inner, "child exit", move |inner| wait_exit(inner, id))
}

fn start(
    inner: &Arc<Inner>,
    name: &str,
    work: impl FnOnce(&Inner) + Send + 'static,
) -> io::Result<()> {
    let inner = inner.clone();
    thread::Builder::new()
        .name(name.to_string())
        .stack_size(STACK)
        .spawn(move || work(&inner))?;
    Ok(())
}

/// Reads what is there, waiting for something; an empty `buffer` only waits. A write of nothing
/// at the other end gives `Ok(0)`, the end of the pipe an error.
fn read(pipe: &File, buffer: &mut [u8]) -> io::Result<usize> {
    let mut read = 0;
    // SAFETY: the pipe is open, and the buffer and `read` are valid for the call, which is not
    // overlapped.
    check(unsafe {
        ReadFile(
            pipe.as_raw_handle(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            &mut read,
            std::ptr::null_mut(),
        )
    })?;
    Ok(read as usize)
}

/// What is there, left where it is.
fn peek(pipe: &File, buffer: &mut [u8]) -> io::Result<usize> {
    let mut read = 0;
    // SAFETY: as in `read`; the counts not wanted may be null.
    check(unsafe {
        PeekNamedPipe(
            pipe.as_raw_handle(),
            buffer.as_mut_ptr().cast(),
            buffer.len() as u32,
            &mut read,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    })?;
    Ok(read as usize)
}

/// How much the pipe holds.
fn held(pipe: &File) -> io::Result<usize> {
    let mut held = 0;
    // SAFETY: as in `peek`.
    check(unsafe {
        PeekNamedPipe(
            pipe.as_raw_handle(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            &mut held,
            std::ptr::null_mut(),
        )
    })?;
    Ok(held as usize)
}

/// Takes exactly `count` bytes that are known to be there off the pipe.
fn take(pipe: &File, mut count: usize, buffer: &mut [u8]) {
    while count > 0 {
        match read(pipe, &mut buffer[..count]) {
            Ok(read) => count -= read,
            Err(err) if was_parked(&err) => {}
            Err(_) => return,
        }
    }
}

fn was_parked(err: &io::Error) -> bool {
    err.raw_os_error() == Some(ERROR_OPERATION_ABORTED as i32)
}

/// Takes what the other helper recorded off the pipe, if it died before it did. The bytes are
/// still at the front then, as nobody else reads this pipe.
pub(super) fn settle_recorded(pipe: &File, recorded: &[u8]) {
    let mut front = vec![0; recorded.len()];
    if peek(pipe, &mut front).is_ok_and(|read| read == recorded.len()) && front == recorded {
        take(pipe, recorded.len(), &mut front);
    }
}

/// Loses the next output of a child, for the test that has to notice it.
pub(super) fn lose_some(pipe: &File) {
    let _ = read(pipe, &mut [0; 64]);
}

fn read_stdout(inner: &Inner, id: u64) {
    let mut buffer = vec![0; inner.limits.max_out];
    while let Some((pipe, shared)) = inner.may_read(id, OUT) {
        // While another helper stands by, output is recorded there before it leaves the pipe, so
        // it is lost with neither.
        let found = if shared {
            read(&pipe, &mut []).and_then(|_| peek(&pipe, &mut buffer))
        } else {
            read(&pipe, &mut buffer)
        };
        match found {
            // A write of nothing, which may still stand at the front of the pipe.
            Ok(0) if shared => thread::sleep(PARK_AGAIN),
            Ok(count) => {
                if count > 0 {
                    let mut state = inner.lock();
                    if let Some(child) = state.children.get_mut(&id) {
                        let offset = child.out_offset;
                        child.out_offset += count as u64;
                        let bytes = buffer[..count].to_vec();
                        state.push(id, RecordBody::Out { offset, bytes });
                    }
                }
                if shared {
                    take(&pipe, count, &mut buffer);
                    inner.lock().tell(|| Pass::Took(id));
                }
            }
            Err(err) if was_parked(&err) => {}
            Err(_) => {
                inner.update(id, |child| {
                    child.stdout_done = true;
                    child.readers[OUT].reading = false;
                });
                break;
            }
        }
        inner.update(id, |child| child.readers[OUT].reading = false);
        inner.changed.notify_all();
    }
    inner.changed.notify_all();
}

/// Reads stderr to its end so the child never blocks on it, keeping only the tail. Once the child
/// has exited, all it wrote is in the pipe, and the end is where that has been read: a process
/// outside the tree can hold the pipe open, and write to it, long after.
fn read_stderr(inner: &Inner, id: u64) {
    let limit = inner.limits.stderr_tail;
    let mut buffer = vec![0; 8 << 10];
    let mut left = usize::MAX;
    while let Some((pipe, _)) = inner.may_read(id, ERR) {
        let ending = inner
            .lock()
            .children
            .get(&id)
            .is_some_and(|it| it.stderr_ending);
        let found = if ending {
            held(&pipe).and_then(|held| {
                left = left.min(held);
                match left {
                    0 => Err(io::ErrorKind::UnexpectedEof.into()),
                    _ => read(&pipe, &mut buffer),
                }
            })
        } else {
            read(&pipe, &mut buffer)
        };
        if ending && let Ok(count) = found {
            left = left.saturating_sub(count);
        }
        let mut state = inner.lock();
        if let Ok(count @ 1..) = found {
            state.tell(|| Pass::Stderr(id, buffer[..count].to_vec()));
        }
        if let Some(child) = state.children.get_mut(&id) {
            child.readers[ERR].reading = false;
            match found {
                Ok(count) => child.stderr.push(&buffer[..count], limit),
                Err(err) if was_parked(&err) => {}
                Err(_) => child.stderr_done = true,
            }
        }
        let done = state.children.get(&id).is_none_or(|it| it.stderr_done);
        drop(state);
        inner.changed.notify_all();
        if done {
            return;
        }
    }
}

/// Writes the queue in order, then closes stdin when asked, or stops once the tree has ended.
fn write_stdin(inner: &Inner, id: u64) {
    let mut broken = false;
    loop {
        let (pipe, piece) = {
            let state = inner.lock();
            let mut state = inner.wait_while(state, |state| {
                state.children.get(&id).is_some_and(|child| {
                    !child.exited
                        && (state.parked
                            || child.held_back
                            || (child.stdin.is_empty() && !child.close_stdin && !child.tree_ended))
                })
            });
            let Some(child) = state.children.get_mut(&id) else {
                return;
            };
            let pipe = child.handles.as_ref().and_then(|it| it.stdin.clone());
            let Some(pipe) = pipe else {
                return;
            };
            let Some(first) = child.stdin.front() else {
                break;
            };
            let end = child.stdin_at + piece(first.len() - child.stdin_at);
            let piece = first[child.stdin_at..end].to_vec();
            child.writing = true;
            (pipe, piece)
        };
        // A child that stopped reading is ending; the rest of the queue goes nowhere.
        broken = broken || (&*pipe).write_all(&piece).is_err();
        drop(pipe);
        let mut state = inner.lock();
        if let Some(child) = state.children.get_mut(&id) {
            child.writing = false;
            child.wrote(piece.len());
        }
        let parked = state.parked;
        state.tell(|| match parked {
            true => Pass::Free(id),
            false => Pass::Wrote(id, piece.len() as u64),
        });
        drop(state);
        inner.changed.notify_all();
    }
    let mut state = inner.lock();
    let closing = state.children.get_mut(&id).is_some_and(|child| {
        child.stdin_is_done();
        child.close_stdin
    });
    if closing {
        state.push(id, RecordBody::StdinClosed);
    }
    drop(state);
    inner.changed.notify_all();
}

/// When the root exits: output is read for `settle` more, what is left of the tree is ended,
/// and once output, stdin and stderr are done the Exit record is the last.
fn wait_exit(inner: &Inner, id: u64) {
    let process = {
        let state = inner.lock();
        let handles = state.children.get(&id).and_then(|it| it.handles.as_ref());
        let Some(handles) = handles else {
            return;
        };
        handles.process.clone()
    };
    // SAFETY: the handle is open for as long as `process` lives.
    unsafe { WaitForSingleObject(process.as_raw_handle(), INFINITE) };
    let mut code = 0;
    // SAFETY: as above, and `code` is a valid out pointer.
    let code = (unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } != 0)
        .then_some(code as i32);
    let settle = inner.limits.settle;
    if inner.holding(id).is_none() {
        return;
    }
    inner.wait_for(id, settle, |child| child.stdout_done);
    let pty = {
        let Some(mut state) = inner.holding(id) else {
            return;
        };
        state.tell(|| Pass::TreeEnded(id));
        let Some(child) = state.children.get_mut(&id) else {
            return;
        };
        child.terminate();
        child.tree_ended = true;
        child.handles.as_ref().and_then(|it| it.pty.clone())
    };
    inner.changed.notify_all();
    // A console holds its output open until closed; the reader drains it meanwhile.
    if let Some(pty) = pty {
        pty.close();
    }
    drop(inner.wait_while(inner.lock(), |state| {
        state.children.get(&id).is_some_and(|child| {
            !child.exited && !(child.stdout_done && child.stdin_done && !child.held_back)
        })
    }));
    inner.finish_errors(id);
    let Some(mut state) = inner.holding(id) else {
        return;
    };
    let Some(child) = state.children.get_mut(&id) else {
        return;
    };
    let stderr_tail = child.stderr.text();
    child.stdin.clear();
    child.stdin_at = 0;
    child.stdin_queued = 0;
    let handles = child.handles.take();
    state.push(id, RecordBody::Exit { code, stderr_tail });
    drop(state);
    drop(handles);
    inner.changed.notify_all();
}

impl Inner {
    fn wait_while<'a>(
        &self,
        state: MutexGuard<'a, State>,
        condition: impl Fn(&State) -> bool,
    ) -> MutexGuard<'a, State> {
        self.changed
            .wait_while(state, |state| condition(state))
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The pipe to read next, and whether another helper stands by; None once there is nothing
    /// more to read here. Blocks while this helper's children are another's, and while the child's
    /// unsaved records are past a limit: nothing is dropped, the child waits on its full pipe.
    /// Once its tree has ended, what is left in the pipe is read regardless, so the Exit and a
    /// closing console never wait for a Saved.
    fn may_read(&self, id: u64, which: usize) -> Option<(Arc<File>, bool)> {
        let limits = self.limits;
        let mut state = self.wait_while(self.lock(), |state| {
            state.children.get(&id).is_some_and(|child| {
                let full = which == OUT
                    && !state.ending
                    && !child.tree_ended
                    && (child.unsaved >= limits.child_unsaved
                        || state.unsaved >= limits.all_unsaved);
                !child.exited && (state.parked || full)
            })
        });
        let shared = state.peer.is_some();
        let child = state.children.get_mut(&id).filter(|child| !child.exited)?;
        let handles = child.handles.as_ref()?;
        let pipe = match which {
            OUT => handles.stdout.clone(),
            _ => handles.stderr.clone()?,
        };
        let reader = &mut child.readers[which];
        if reader.thread.is_none() {
            // SAFETY: the pseudo handle of this thread; the copy means it for every thread.
            reader.thread = duplicate_here(unsafe { GetCurrentThread() }).ok();
        }
        reader.reading = true;
        Some((pipe, shared))
    }

    /// Stops every thread here from touching a child, and returns once no pipe is being read. A
    /// read that is cancelled has taken nothing. A write under way goes on to its end.
    pub(super) fn park(&self) -> MutexGuard<'_, State> {
        let mut state = self.lock();
        state.parked = true;
        self.changed.notify_all();
        loop {
            let mut reading = false;
            for reader in state.children.values().flat_map(|child| &child.readers) {
                if reader.reading {
                    reading = true;
                    reader.cancel();
                }
            }
            if !reading {
                return state;
            }
            state = self
                .changed
                .wait_timeout(state, PARK_AGAIN)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    pub(super) fn unpark(&self) {
        self.lock().parked = false;
        self.changed.notify_all();
    }

    /// The state once the children are this helper's, or None when this one has ended elsewhere.
    fn holding(&self, id: u64) -> Option<MutexGuard<'_, State>> {
        let alive = |state: &State| state.children.get(&id).is_some_and(|child| !child.exited);
        let state = self.wait_while(self.lock(), |state| state.parked && alive(state));
        alive(&state).then_some(state)
    }

    /// Returns once all that a child that has exited wrote to its stderr is in the tail, or the
    /// child is gone. The cancel only wakes the reader: what it has left to read it finds out from
    /// the pipe, as a read can also have been cancelled by `park`, before the child exited.
    fn finish_errors(&self, id: u64) {
        while let Some(mut state) = self.holding(id) {
            let Some(child) = state.children.get_mut(&id) else {
                return;
            };
            if child.stderr_done {
                return;
            }
            child.stderr_ending = true;
            if child.readers[ERR].reading {
                child.readers[ERR].cancel();
            }
            drop(self.changed.wait_timeout(state, PARK_AGAIN));
        }
    }

    /// Waits at most `limit` until `done`, or until the child is gone.
    fn wait_for(&self, id: u64, limit: Duration, done: impl Fn(&ChildState) -> bool) {
        let state = self.lock();
        let _state = self
            .changed
            .wait_timeout_while(state, limit, |state| {
                state
                    .children
                    .get(&id)
                    .is_some_and(|child| !child.exited && !done(child))
            })
            .unwrap_or_else(PoisonError::into_inner);
    }

    fn update(&self, id: u64, change: impl FnOnce(&mut ChildState)) {
        self.lock().change(id, change);
    }
}

/// The last bytes of stderr.
#[derive(Default)]
pub struct Tail {
    bytes: VecDeque<u8>,
    cut: bool,
}

impl Tail {
    /// The bytes, and whether some before them were dropped.
    pub(super) fn parts(&self) -> (Vec<u8>, bool) {
        (self.bytes.iter().copied().collect(), self.cut)
    }

    pub(super) fn from_parts(bytes: Vec<u8>, cut: bool) -> Tail {
        Tail {
            bytes: bytes.into(),
            cut,
        }
    }

    pub fn push(&mut self, chunk: &[u8], max: usize) {
        self.bytes.extend(chunk);
        let excess = self.bytes.len().saturating_sub(max);
        if excess > 0 {
            self.bytes.drain(..excess);
            self.cut = true;
        }
    }

    pub fn text(&self) -> String {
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use feresa_helper_protocol::{Mode, Spawn};
    use feresa_testing::{pause, until};

    use super::super::{Limits, spawn};
    use super::*;

    /// Child 1 that runs `line`, with none of its threads.
    fn unread(line: &str) -> Arc<Inner> {
        let handles = spawn::start(&Spawn {
            key: String::new(),
            mode: Mode::Piped,
            exe: "cmd.exe".to_string(),
            args: ["/d", "/c", line].map(str::to_string).to_vec(),
            cwd: String::new(),
            env: std::env::vars().collect(),
            input: Vec::new(),
            tag: String::new(),
        })
        .unwrap()
        .1;
        let child = ChildState {
            handles: Some(handles),
            stdin_done: true,
            ..ChildState::default()
        };
        let inner = Inner {
            limits: Limits {
                settle: Duration::ZERO,
                ..Limits::default()
            },
            state: Default::default(),
            changed: Default::default(),
        };
        inner.lock().children.insert(1, child);
        Arc::new(inner)
    }

    #[tokio::test]
    async fn the_exit_has_all_errors_however_late_they_are_read() {
        let inner = unread("echo why it stopped>&2&exit 7");
        start(&inner, "child stdout", |inner| read_stdout(inner, 1)).unwrap();
        start(&inner, "child exit", |inner| wait_exit(inner, 1)).unwrap();
        until("its tree has ended", || {
            inner.lock().children[&1].tree_ended
        })
        .await;
        let late = "the exit waits for the reader, which has not begun";
        pause(Duration::from_millis(300), late).await;
        start(&inner, "child stderr", |inner| read_stderr(inner, 1)).unwrap();

        until("the exit is recorded", || inner.lock().children[&1].exited).await;
        let state = inner.lock();
        let (last, _) = state.children[&1].kept.back().unwrap();
        let RecordBody::Exit { code, stderr_tail } = &last.body else {
            panic!("not the exit: {last:?}");
        };
        assert_eq!((*code, stderr_tail.trim()), (Some(7), "why it stopped"));
    }

    #[tokio::test]
    async fn errors_written_after_the_exit_are_not_read_without_end() {
        // Nearly as much as the pipe takes, so it is hardly ever empty.
        const PIECE: usize = 60 << 10;
        let inner = unread("exit");
        let (errors, writer) = spawn::pipe().unwrap();
        {
            let mut state = inner.lock();
            let child = state.children.get_mut(&1).unwrap();
            child.handles.as_mut().unwrap().stderr = Some(Arc::new(errors.into()));
            child.stderr_ending = true;
        }
        let written = Arc::new(AtomicUsize::new(0));
        let count = written.clone();
        let writing = thread::spawn(move || {
            let mut writer = File::from(writer);
            while writer.write_all(&[b'x'; PIECE]).is_ok() {
                count.fetch_add(1, Ordering::SeqCst);
            }
        });
        until("the pipe is full", || written.load(Ordering::SeqCst) > 0).await;

        read_stderr(&inner, 1);
        assert!(inner.lock().children[&1].stderr_done);
        // What the pipe held at first, one piece that waited, and what then fits again.
        let written = written.load(Ordering::SeqCst);
        assert!(written <= 4, "{written} pieces");
        inner.lock().children.clear();
        until("the writer ends", || writing.is_finished()).await;
    }

    #[test]
    fn the_stderr_tail_drops_a_character_cut_in_half() {
        let mut tail = Tail::default();
        tail.push("é".as_bytes(), 8);
        tail.push(&[b'e'; 7], 8);
        assert_eq!(tail.text(), "eeeeeee");
    }
}
