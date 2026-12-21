//! A child's threads: stdout into Out records, stderr into its tail, stdin written in order,
//! and the exit rule.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::sync::{Arc, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use feresa_helper_protocol::RecordBody;
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};

use super::console::Pty;
use super::spawn::Io;
use super::{ChildState, Inner};

/// The threads block only on a pipe or the lock.
const STACK: usize = 256 << 10;

pub(super) fn run(
    inner: &Arc<Inner>,
    id: u64,
    process: OwnedHandle,
    io: Io,
    pty: Option<Arc<Pty>>,
) -> io::Result<()> {
    let (stdin, stdout, stderr) = match io {
        Io::Piped {
            stdin,
            stdout,
            stderr,
        } => (stdin, stdout, Some(stderr)),
        Io::Console { input, output } => (input, output, None),
    };
    let reader = start(inner, "child stdout", move |inner| {
        read_stdout(inner, id, stdout)
    })?;
    let writer = start(inner, "child stdin", move |inner| {
        write_stdin(inner, id, stdin)
    })?;
    if let Some(stderr) = stderr {
        start(inner, "child stderr", move |inner| {
            read_stderr(inner, id, stderr)
        })?;
    }
    start(inner, "child exit", move |inner| {
        wait_exit(inner, id, process, pty, reader, writer)
    })?;
    Ok(())
}

fn start(
    inner: &Arc<Inner>,
    name: &str,
    work: impl FnOnce(&Inner) + Send + 'static,
) -> io::Result<JoinHandle<()>> {
    let inner = inner.clone();
    thread::Builder::new()
        .name(name.to_string())
        .stack_size(STACK)
        .spawn(move || work(&inner))
}

fn read_stdout(inner: &Inner, id: u64, mut pipe: File) {
    let mut buffer = vec![0; inner.limits.max_out];
    loop {
        inner.wait_for_room(id);
        match pipe.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                let mut state = inner.lock();
                let Some(child) = state.children.get_mut(&id) else {
                    continue;
                };
                let offset = child.out_offset;
                child.out_offset += read as u64;
                let bytes = buffer[..read].to_vec();
                state.push(id, RecordBody::Out { offset, bytes });
            }
        }
    }
    inner.update(id, |child| child.stdout_done = true);
    inner.changed.notify_all();
}

/// Reads stderr to its end so the child never blocks on it, keeping only the tail.
fn read_stderr(inner: &Inner, id: u64, mut pipe: File) {
    let limit = inner.limits.stderr_tail;
    let mut buffer = vec![0; 8 << 10];
    while let Ok(read @ 1..) = pipe.read(&mut buffer) {
        inner.update(id, |child| child.stderr.push(&buffer[..read], limit));
    }
    inner.update(id, |child| child.stderr_done = true);
    inner.changed.notify_all();
}

/// Writes the queue in order, then closes stdin when asked, or stops once the tree has ended.
fn write_stdin(inner: &Inner, id: u64, mut pipe: File) {
    let mut broken = false;
    loop {
        let bytes = {
            let state = inner.lock();
            let mut state = inner
                .changed
                .wait_while(state, |state| {
                    state.children.get(&id).is_some_and(|child| {
                        child.stdin.is_empty() && !child.close_stdin && !child.tree_ended
                    })
                })
                .unwrap_or_else(PoisonError::into_inner);
            let Some(child) = state.children.get_mut(&id) else {
                return;
            };
            match child.stdin.pop_front() {
                Some(bytes) => bytes,
                None => break,
            }
        };
        // A child that stopped reading is ending; the rest of the queue goes nowhere.
        broken = broken || pipe.write_all(&bytes).is_err();
        inner.update(id, |child| child.stdin_queued -= bytes.len());
    }
    drop(pipe);
    let mut state = inner.lock();
    if state
        .children
        .get(&id)
        .is_some_and(|child| child.close_stdin)
    {
        state.push(id, RecordBody::StdinClosed);
    }
}

/// When the root exits: output is read for `settle` more, what is left of the tree is ended,
/// and once output, stdin and stderr are done the Exit record is the last.
fn wait_exit(
    inner: &Inner,
    id: u64,
    process: OwnedHandle,
    pty: Option<Arc<Pty>>,
    reader: JoinHandle<()>,
    writer: JoinHandle<()>,
) {
    // SAFETY: the handle is open for as long as `process` lives.
    unsafe { WaitForSingleObject(process.as_raw_handle(), INFINITE) };
    let mut code = 0;
    // SAFETY: as above, and `code` is a valid out pointer.
    let code = (unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } != 0)
        .then_some(code as i32);
    let settle = inner.limits.settle;
    inner.wait_for(id, settle, |child| child.stdout_done);
    inner.update(id, |child| {
        child.job.terminate();
        child.tree_ended = true;
    });
    inner.changed.notify_all();
    // A console holds its output open until closed; the reader drains it meanwhile.
    if let Some(pty) = pty {
        pty.close();
    }
    let _ = reader.join();
    let _ = writer.join();
    inner.wait_for(id, settle, |child| child.stderr_done);
    let mut state = inner.lock();
    let Some(child) = state.children.get_mut(&id) else {
        return;
    };
    let stderr_tail = child.stderr.text();
    child.stdin.clear();
    child.stdin_queued = 0;
    state.push(id, RecordBody::Exit { code, stderr_tail });
}

impl Inner {
    /// Blocks while the child's unsaved records are past a limit: nothing is dropped, the
    /// child waits on its full pipe. Once its tree has ended, what is left in the pipe is read
    /// regardless, so the Exit and a closing console never wait for a Saved.
    fn wait_for_room(&self, id: u64) {
        let limits = self.limits;
        let state = self.lock();
        let _state = self
            .changed
            .wait_while(state, |state| {
                !state.ending
                    && state.children.get(&id).is_some_and(|child| {
                        !child.tree_ended
                            && (child.unsaved >= limits.child_unsaved
                                || state.unsaved >= limits.all_unsaved)
                    })
            })
            .unwrap_or_else(PoisonError::into_inner);
    }

    /// Waits at most `limit` until `done`, or until the child is gone.
    fn wait_for(&self, id: u64, limit: Duration, done: impl Fn(&ChildState) -> bool) {
        let state = self.lock();
        let _state = self
            .changed
            .wait_timeout_while(state, limit, |state| {
                state.children.get(&id).is_some_and(|child| !done(child))
            })
            .unwrap_or_else(PoisonError::into_inner);
    }

    fn update(&self, id: u64, change: impl FnOnce(&mut ChildState)) {
        if let Some(child) = self.lock().children.get_mut(&id) {
            change(child);
        }
    }
}

/// The last bytes of stderr.
#[derive(Default)]
pub(super) struct Tail {
    bytes: VecDeque<u8>,
    cut: bool,
}

impl Tail {
    fn push(&mut self, chunk: &[u8], max: usize) {
        self.bytes.extend(chunk);
        let excess = self.bytes.len().saturating_sub(max);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stderr_tail_drops_a_character_cut_in_half() {
        let mut tail = Tail::default();
        tail.push("é".as_bytes(), 8);
        tail.push(&[b'e'; 7], 8);
        assert_eq!(tail.text(), "eeeeeee");
    }
}
