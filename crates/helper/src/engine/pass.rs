//! Passing every running child from one helper to the next. The new one gets copies of each
//! child's handles and goes on from the byte where the old one stopped. The old one keeps its
//! copies and hears of every change for a while, so it can go on itself should the new one die.

use std::fs::File;
use std::io::{self, Write};
use std::mem::take;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use feresa_helper_protocol::{
    HANDOVER, MAX_WRITE_CHUNK, Pass, PassedAll, PassedChild, PassedHandles, PassedRest, Ready,
    RecordBody, negotiate, read_frame,
};
use windows_sys::Win32::Foundation::{
    DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation,
    WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Console::{GetStdHandle, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, PROCESS_DUP_HANDLE, TerminateProcess, WaitForSingleObject,
};

use super::console::{self, Pty};
use super::job::Job;
use super::spawn::{check, owned, start_beside};
use super::{ChildState, Engine, Handles, Inner, Limits, State, child};

/// How long the new helper has for each answer.
const ANSWER: Duration = Duration::from_secs(10);
/// How long a write an earlier helper still has under way may hold up the next hand-over.
const FREED: Duration = Duration::from_secs(2);

/// How often a helper that is only finishing a write looks whether it has.
const LOOK: Duration = Duration::from_millis(20);

/// A copy of a handle of this process, not inheritable.
pub(super) fn duplicate_here(handle: HANDLE) -> io::Result<OwnedHandle> {
    // SAFETY: the pseudo handle of this process is always valid.
    let copy = copy_into(unsafe { GetCurrentProcess() }, handle)?;
    // SAFETY: the copy was just made in this process and is owned by nothing else.
    unsafe { owned(copy as HANDLE) }
}

fn copy_into(process: HANDLE, handle: HANDLE) -> io::Result<u64> {
    copy_with(process, handle, 0, DUPLICATE_SAME_ACCESS)
}

fn copy_with(process: HANDLE, handle: HANDLE, access: u32, options: u32) -> io::Result<u64> {
    let mut copy = std::ptr::null_mut();
    // SAFETY: `process` may be duplicated into, a bad `handle` makes the call fail, and `copy` is
    // a valid out pointer.
    check(unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            handle,
            process,
            &mut copy,
            access,
            0,
            options,
        )
    })?;
    Ok(copy as u64)
}

fn send(to: &mut File, pass: &Pass) -> io::Result<()> {
    to.write_all(&pass.to_frame().encode()?)
}

/// Every message of the other helper, until its end of the pipe closes.
fn listen(mut from: File) -> Receiver<Pass> {
    let (heard, passes) = mpsc::channel();
    thread::spawn(move || {
        while let Ok(frame) = read_frame(&mut from) {
            // One this build does not know can only be an addition it may miss.
            if let Ok(pass) = Pass::from_frame(frame)
                && heard.send(pass).is_err()
            {
                return;
            }
        }
    });
    passes
}

impl Handles {
    fn copy_into(&self, process: HANDLE) -> io::Result<PassedHandles> {
        let copy = |handle: RawHandle| copy_into(process, handle);
        let optional = |file: &Option<Arc<File>>| {
            file.as_ref()
                .map_or(Ok(0), |file| copy(file.as_raw_handle()))
        };
        let console = match self.pty.as_ref().and_then(|pty| pty.parts()) {
            Some([signal, reference, host]) => Some([copy(signal)?, copy(reference)?, copy(host)?]),
            None => None,
        };
        Ok(PassedHandles {
            stdin: optional(&self.stdin)?,
            stdout: copy(self.stdout.as_raw_handle())?,
            stderr: optional(&self.stderr)?,
            process: copy(self.process.as_raw_handle())?,
            job: copy(self.job.raw())?,
            console,
        })
    }

    /// # Safety
    /// The values are handles duplicated into this process and used nowhere else.
    unsafe fn passed(passed: PassedHandles) -> io::Result<Handles> {
        // SAFETY: the caller's promise.
        let own = |value: u64| unsafe { owned(value as HANDLE) };
        let file = |value: u64| own(value).map(|handle| Arc::new(File::from(handle)));
        let optional = |value: u64| (value != 0).then(|| file(value)).transpose();
        let pty = match passed.console {
            Some([signal, reference, host]) => {
                let parts = [own(signal)?, own(reference)?, own(host)?];
                Some(Arc::new(Pty::from_parts(parts)?))
            }
            None => None,
        };
        Ok(Handles {
            stdin: optional(passed.stdin)?,
            stdout: file(passed.stdout)?,
            stderr: optional(passed.stderr)?,
            process: Arc::new(own(passed.process)?),
            pty,
            job: Job::passed(own(passed.job)?),
        })
    }
}

impl ChildState {
    fn passed(&self, process: HANDLE) -> io::Result<PassedChild> {
        Ok(PassedChild {
            key: self.key.clone(),
            pid: self.pid,
            tag: self.tag.clone(),
            handles: self
                .handles
                .as_ref()
                .map(|handles| handles.copy_into(process))
                .transpose()?,
        })
    }

    /// What the new holder needs besides the records: the last things to say about a child.
    fn rest(&self, id: u64) -> Vec<Pass> {
        let (stderr, stderr_cut) = self.stderr.parts();
        let mut said = vec![Pass::Rest(
            id,
            PassedRest {
                size: self.size,
                last_seq: self.last_seq,
                out_offset: self.out_offset,
                close_stdin: self.close_stdin,
                stdin_done: self.stdin_done,
                tree_ended: self.tree_ended,
                writing: self.writing || self.held_back,
                stderr_cut,
            },
        )];
        // The piece being written now is this helper's to finish.
        let under_way = if self.writing {
            child::piece(self.stdin.front().map_or(0, Vec::len) - self.stdin_at)
        } else {
            0
        };
        let mut skip = self.stdin_at + under_way;
        for bytes in &self.stdin {
            let from = skip.min(bytes.len());
            skip -= from;
            let left = &bytes[from..];
            said.extend(
                left.chunks(MAX_WRITE_CHUNK)
                    .map(|chunk| Pass::Stdin(id, chunk.to_vec())),
            );
        }
        if !stderr.is_empty() {
            said.push(Pass::Stderr(id, stderr));
        }
        said
    }
}

impl State {
    /// Tells the helper standing by of a child just started here, so that it holds that one too.
    pub(super) fn pass_new(&mut self, id: u64) {
        let Some(process) = self.before.as_ref().map(|it| it.as_raw_handle()) else {
            return;
        };
        if self.peer.is_none() {
            return;
        }
        let Some(child) = self.children.get(&id) else {
            return;
        };
        match child.passed(process) {
            Ok(passed) => {
                let rest = child.rest(id);
                self.tell(|| Pass::Child(id, passed));
                for pass in rest {
                    self.tell(|| pass);
                }
            }
            // It can no longer go on with everything, so it is not to go on at all.
            Err(_) => self.leave_peer(),
        }
    }

    /// Takes in what the other helper says about a child: all of it before this one holds the
    /// children, and each change while it stands by.
    fn hear(&mut self, pass: Pass, limits: &Limits, standing_by: bool) -> io::Result<()> {
        match pass {
            Pass::Child(id, passed) => {
                let handles = passed
                    .handles
                    // SAFETY: the other helper made these copies for this process, named once.
                    .map(|handles| unsafe { Handles::passed(handles) })
                    .transpose()?;
                let child = ChildState {
                    key: passed.key,
                    pid: passed.pid,
                    tag: passed.tag,
                    handles,
                    ..ChildState::default()
                };
                self.children.insert(id, child);
                self.last_child = self.last_child.max(id);
                if standing_by {
                    self.adopted.push(id);
                }
            }
            Pass::Record(id, record) => {
                if standing_by && let Some(child) = self.children.get_mut(&id) {
                    match &record.body {
                        RecordBody::Out { offset, bytes } => {
                            child.out_offset = offset + bytes.len() as u64;
                            child.recorded = Some(bytes.clone());
                        }
                        RecordBody::In { bytes, .. } => child.queue(bytes.clone()),
                        RecordBody::StdinClosed => child.stdin_is_done(),
                        RecordBody::Exit { .. } => {
                            child.stdin.clear();
                            child.stdin_queued = 0;
                            child.let_go();
                        }
                    }
                }
                self.keep(id, record);
            }
            Pass::Saved(id, seq) => self.forget(id, seq),
            Pass::Rest(id, rest) => {
                let Some(child) = self.children.get_mut(&id) else {
                    return Ok(());
                };
                child.size = rest.size;
                child.out_offset = rest.out_offset;
                child.close_stdin = rest.close_stdin;
                child.tree_ended = rest.tree_ended;
                child.held_back = rest.writing;
                child.stderr = child::Tail::from_parts(Vec::new(), rest.stderr_cut);
                if let Some(handles) = &child.handles {
                    child.stderr_done = handles.stderr.is_none();
                }
                if rest.stdin_done {
                    child.stdin_is_done();
                }
                // With everything saved there was no record to come.
                if child.last_seq == 0 && child.kept.is_empty() {
                    child.last_seq = rest.last_seq;
                }
                if rest.last_seq != child.last_seq {
                    return Err(io::Error::other(format!(
                        "child {id} came with records up to {} of {}",
                        child.last_seq, rest.last_seq
                    )));
                }
            }
            Pass::Stdin(id, bytes) => self.change(id, |child| child.queue(bytes)),
            Pass::Stderr(id, bytes) => self.change(id, |child| {
                child.stderr.push(&bytes, limits.stderr_tail);
            }),
            Pass::Free(id) => self.change(id, |child| child.held_back = false),
            Pass::Took(id) => self.change(id, |child| child.recorded = None),
            Pass::Wrote(id, n) => self.change(id, |child| child.wrote(n as usize)),
            Pass::CloseStdin(id) => self.change(id, |child| child.close_stdin = true),
            Pass::Size(id, size) => {
                self.change(id, |child| child.size = child.size.and(Some(size)));
            }
            Pass::TreeEnded(id) => self.change(id, |child| {
                child.tree_ended = true;
                child.stdin_is_done();
                // Else the console goes on, and its output never ends.
                if let Some(pty) = child.handles.as_ref().and_then(|it| it.pty.as_ref()) {
                    pty.let_go();
                }
            }),
            _ => {}
        }
        Ok(())
    }
}

impl ChildState {
    /// Closes this process's handles of a child that ended in the other helper.
    fn let_go(&mut self) {
        if let Some(handles) = self.handles.take()
            && let Some(pty) = &handles.pty
        {
            pty.let_go();
        }
    }
}

/// The helper that has just been given every child.
pub struct Successor {
    process: Arc<OwnedHandle>,
    pub pid: u32,
    passes: Receiver<Pass>,
    /// How long nobody read a child.
    pub gap: Duration,
}

impl Successor {
    fn end(&self) {
        self.terminate();
        self.ended_within(ANSWER);
    }

    fn terminate(&self) {
        // SAFETY: the handle is this helper's own of a program it started.
        unsafe { TerminateProcess(self.process.as_raw_handle(), 1) };
    }

    fn ended_within(&self, wait: Duration) -> bool {
        // SAFETY: as above.
        let waited =
            unsafe { WaitForSingleObject(self.process.as_raw_handle(), wait.as_millis() as u32) };
        waited == WAIT_OBJECT_0
    }

    fn answer(&self) -> Result<Pass, String> {
        match self.passes.recv_timeout(ANSWER) {
            Ok(Pass::Refused(why)) => Err(why),
            Ok(pass) => Ok(pass),
            Err(RecvTimeoutError::Timeout) => Err("it did not answer in time".to_string()),
            Err(RecvTimeoutError::Disconnected) => Err("it ended".to_string()),
        }
    }
}

/// A new helper that waits for the children. It ends with this, unless they are handed to it.
pub struct Prepared(Option<(Successor, File)>);

impl Prepared {
    /// Does all of a hand-over that takes time and touches no child.
    pub fn start(exe: &Path, args: &[String]) -> Result<Prepared, String> {
        console::parts_hold()?;
        Prepared::started(exe, args)
    }

    fn started(exe: &Path, args: &[String]) -> Result<Prepared, String> {
        let (process, pid, to, from) =
            start_beside(exe, args).map_err(|err| format!("it cannot be started: {err}"))?;
        let successor = Successor {
            process: Arc::new(process),
            pid,
            passes: listen(from),
            gap: Duration::ZERO,
        };
        let prepared = Prepared(Some((successor, to)));
        let (successor, _) = prepared.0.as_ref().expect("just made");
        match successor.answer()? {
            Pass::Ready(ready) if negotiate(ready.versions, HANDOVER).is_some() => Ok(prepared),
            Pass::Ready(ready) => Err(format!("it speaks {:?}", ready.versions)),
            other => Err(format!("it began with {other:?}")),
        }
    }

    pub fn pid(&self) -> Option<u32> {
        self.0.as_ref().map(|(successor, _)| successor.pid)
    }

    fn taken(mut self) -> Option<(Successor, File)> {
        self.0
            .take_if(|(successor, _)| !successor.ended_within(Duration::ZERO))
    }
}

impl Drop for Prepared {
    fn drop(&mut self) {
        if let Some((successor, _)) = &self.0 {
            successor.terminate();
        }
    }
}

/// Ends the new helper when a write to it takes too long: one that hangs would hold up the
/// children for good.
struct Overseer(Arc<(Mutex<bool>, Condvar)>);

impl Overseer {
    fn of(process: Arc<OwnedHandle>) -> Overseer {
        let done = Arc::new((Mutex::new(false), Condvar::new()));
        let told = done.clone();
        thread::spawn(move || {
            let (done, changed) = &*told;
            let done = done.lock().unwrap_or_else(PoisonError::into_inner);
            let (done, _) = changed
                .wait_timeout_while(done, ANSWER, |done| !*done)
                .unwrap_or_else(PoisonError::into_inner);
            if !*done {
                // SAFETY: the handle is open for as long as `process` lives.
                unsafe { TerminateProcess(process.as_raw_handle(), 1) };
            }
        });
        Overseer(done)
    }
}

impl Drop for Overseer {
    fn drop(&mut self) {
        *self.0.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.0.1.notify_all();
    }
}

/// How standing by ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoodBy {
    /// The new helper goes on alone.
    Over,
    /// It died, and this one holds the children again.
    TakenBack,
}

impl Engine {
    /// Gives every child to `prepared`, or to an `exe` started now. On an error nothing has
    /// changed. After it the pipe's name and the lock are to be let go, then `stand_by` called.
    pub fn hand_over(
        &self,
        prepared: Option<Prepared>,
        exe: &Path,
        args: &[String],
        token: &str,
    ) -> Result<Successor, String> {
        let ready = prepared.and_then(Prepared::taken);
        if ready.is_none() && self.has_consoles() {
            console::parts_hold()?;
        }
        self.freed()?;
        let ready = match ready {
            Some(ready) => Some(ready),
            None => Prepared::started(exe, args)?.taken(),
        };
        let (mut successor, mut to) = ready.ok_or("it ended")?;
        let overseer = Overseer::of(successor.process.clone());
        let passed = self.pass_all(&mut successor, &mut to, token);
        drop(overseer);
        match passed {
            Ok(()) => {
                let mut state = self.inner.lock();
                // One that finished before this has nobody waiting for word of it any more.
                for id in state.children.keys().copied().collect::<Vec<_>>() {
                    if state.children[&id].writing {
                        continue;
                    }
                    if send(&mut to, &Pass::Free(id)).is_err() {
                        break;
                    }
                }
                state.peer = Some(to);
                Ok(successor)
            }
            Err(why) => {
                self.take_back(&successor);
                Err(why)
            }
        }
    }

    fn has_consoles(&self) -> bool {
        let state = self.inner.lock();
        let mut handles = state.children.values().filter_map(|it| it.handles.as_ref());
        handles.any(|handles| handles.pty.is_some())
    }

    /// Waits until the helper before this one has written all it had begun, then lets it go.
    fn freed(&self) -> Result<(), String> {
        let state = self.inner.lock();
        let (mut state, waited) = self
            .inner
            .changed
            .wait_timeout_while(state, FREED, |state| {
                state.children.values().any(|child| child.held_back)
            })
            .unwrap_or_else(PoisonError::into_inner);
        if waited.timed_out() {
            return Err("the helper before this one still writes to a child".to_string());
        }
        state.leave_peer();
        Ok(())
    }

    fn pass_all(
        &self,
        successor: &mut Successor,
        to: &mut File,
        token: &str,
    ) -> Result<(), String> {
        let failed = |err: io::Error| format!("it cannot be given the children: {err}");
        let process = successor.process.as_raw_handle();
        // The bulk goes while the children are still read, so little is left for the gap.
        let ids: Vec<u64> = self.inner.lock().children.keys().copied().collect();
        let mut told = Vec::new();
        for id in ids {
            let (child, records) = {
                let state = self.inner.lock();
                let Some(child) = state.children.get(&id) else {
                    continue;
                };
                let records: Vec<_> = child.kept.iter().map(|(it, _)| it.clone()).collect();
                (child.passed(process).map_err(failed)?, records)
            };
            send(to, &Pass::Child(id, child)).map_err(failed)?;
            let mut last = 0;
            for record in records {
                last = record.seq;
                send(to, &Pass::Record(id, record)).map_err(failed)?;
            }
            told.push((id, last));
        }
        // SAFETY: the pseudo handle of this process is always valid.
        let this = unsafe { GetCurrentProcess() };
        let before = copy_with(process, this, PROCESS_DUP_HANDLE, 0).map_err(failed)?;

        let state = self.inner.park();
        let began = Instant::now();
        for (id, last) in told {
            let Some(child) = state.children.get(&id) else {
                continue;
            };
            let new = child.kept.iter().filter(|(record, _)| record.seq > last);
            for (record, _) in new {
                send(to, &Pass::Record(id, record.clone())).map_err(failed)?;
            }
            for pass in child.rest(id) {
                send(to, &pass).map_err(failed)?;
            }
        }
        let all = PassedAll {
            token: token.to_string(),
            last_child: state.last_child,
            before,
        };
        send(to, &Pass::All(all)).map_err(failed)?;
        drop(state);
        match successor.answer()? {
            Pass::Holding => {
                successor.gap = began.elapsed();
                Ok(())
            }
            other => Err(format!("it answered {other:?}")),
        }
    }

    /// Lets the new helper take the name and the lock, which are free now, and holds on to copies
    /// of everything for `spare` after it serves, to go on should it die.
    pub fn stand_by(&self, successor: Successor, spare: Duration) -> StoodBy {
        self.inner.lock().tell(|| Pass::Go);
        let mut until = Instant::now() + ANSWER;
        let mut serving = false;
        let mut left = false;
        loop {
            let now = Instant::now();
            if now >= until {
                if !serving && !left {
                    break;
                }
                left = true;
            }
            if left {
                let mut state = self.inner.lock();
                // Its last write to a child is nobody else's to finish.
                if !state.children.values().any(|child| child.writing) {
                    state.given_away = true;
                    return StoodBy::Over;
                }
            }
            let wait = if left { LOOK } else { until - now };
            match successor.passes.recv_timeout(wait) {
                Ok(Pass::Serving) => {
                    serving = true;
                    until = Instant::now() + spare;
                }
                Ok(Pass::Leave) => left = true,
                Ok(pass) => {
                    let heard = self.inner.lock().hear(pass, &self.inner.limits, true);
                    self.inner.changed.notify_all();
                    // This one could not go on with everything any more.
                    left |= heard.is_err();
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) if left => thread::sleep(LOOK),
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        self.take_back(&successor);
        StoodBy::TakenBack
    }

    /// Ends the new helper and goes on with every child from where that one stopped.
    fn take_back(&self, successor: &Successor) {
        successor.end();
        // What it said last is still there after its end.
        let last: Vec<Pass> = successor.passes.iter().collect();
        let mut state = self.inner.lock();
        for pass in last {
            let _ = state.hear(pass, &self.inner.limits, true);
        }
        state.peer = None;
        for child in state.children.values_mut() {
            child.held_back = false;
            child.detach();
            if let Some(recorded) = child.recorded.take()
                && let Some(handles) = &child.handles
            {
                child::settle_recorded(&handles.stdout, &recorded);
            }
        }
        let new = take(&mut state.adopted);
        drop(state);
        for id in new {
            let _ = child::run(&self.inner, id);
        }
        self.inner.unpark();
    }

    /// For a helper that could not take over after all: its end leaves the children to the other.
    pub fn give_away(&self) {
        self.inner.lock().given_away = true;
    }

    /// Tells the helper standing by that this one can be reached.
    pub fn serving(&self) {
        self.inner.lock().tell(|| Pass::Serving);
    }
}

/// What the helper before this one gave it.
pub struct Taken {
    pub engine: Arc<Engine>,
    pub token: String,
    free: Receiver<()>,
}

impl Taken {
    /// Returns once the name and the lock are free: the other helper said so, or has ended.
    pub fn names_free(&self) {
        let _ = self.free.recv();
    }
}

/// The new helper's end of `Engine::hand_over`, over the stdin and stdout it was started with.
pub fn take_from_predecessor(limits: Limits, build: &str) -> io::Result<Taken> {
    let std = |which| -> io::Result<File> {
        // SAFETY: the two standard handles are this process's own pipes, used by nothing else, as
        // the helper prints nothing. Children must not inherit them.
        unsafe {
            let raw = GetStdHandle(which);
            check(SetHandleInformation(raw, HANDLE_FLAG_INHERIT, 0))?;
            Ok(File::from(OwnedHandle::from_raw_handle(raw)))
        }
    };
    let (mut from, mut to) = (std(STD_INPUT_HANDLE)?, std(STD_OUTPUT_HANDLE)?);
    let engine = Engine::new(limits);
    let token = match take_all(&engine, &mut from, to.try_clone()?, build) {
        Ok(token) => token,
        Err(err) => {
            // The children are the other helper's still.
            engine.give_away();
            let _ = send(&mut to, &Pass::Refused(err.to_string()));
            return Err(err);
        }
    };
    let (go, free) = mpsc::channel();
    let inner = Arc::downgrade(&engine.inner);
    thread::spawn(move || {
        while let Ok(frame) = read_frame(&mut from) {
            match Pass::from_frame(frame) {
                Ok(Pass::Go) => {
                    let _ = go.send(());
                }
                Ok(pass) => {
                    let Some(inner) = inner.upgrade() else {
                        return;
                    };
                    let _ = inner.lock().hear(pass, &inner.limits, true);
                    inner.changed.notify_all();
                }
                Err(_) => {}
            }
        }
        if let Some(inner) = inner.upgrade() {
            forget_predecessor(&inner);
        }
    });
    Ok(Taken {
        engine,
        token,
        free,
    })
}

/// What a test breaks in a new helper, named in `FERESA_HELPER_FAULT`; nothing in a release build.
fn fault(name: &str) -> bool {
    cfg!(debug_assertions) && std::env::var_os("FERESA_HELPER_FAULT").is_some_and(|it| it == name)
}

/// Returns the token once every child is here and read on.
fn take_all(engine: &Engine, from: &mut File, mut to: File, build: &str) -> io::Result<String> {
    let inner = &engine.inner;
    console::parts_hold().map_err(io::Error::other)?;
    send(
        &mut to,
        &Pass::Ready(Ready {
            versions: HANDOVER,
            build: build.to_string(),
        }),
    )?;
    let all = loop {
        let frame = read_frame(&mut *from).map_err(io::Error::other)?;
        match Pass::from_frame(frame).map_err(io::Error::other)? {
            Pass::All(all) => break all,
            pass => inner.lock().hear(pass, &inner.limits, false)?,
        }
    };
    if fault("die") {
        std::process::exit(9);
    }
    let ids: Vec<u64> = {
        let mut state = inner.lock();
        if fault("drop") {
            for child in state.children.values_mut() {
                if let Some(handles) = &child.handles {
                    child::lose_some(&handles.stdout);
                }
            }
        }
        state.last_child = state.last_child.max(all.last_child);
        // SAFETY: the other helper made this copy for this process, named once.
        state.before = unsafe { owned(all.before as HANDLE) }.ok();
        send(&mut to, &Pass::Holding)?;
        state.peer = Some(to);
        state.children.keys().copied().collect()
    };
    for id in ids {
        child::run(inner, id)?;
    }
    Ok(all.token)
}

/// The helper before this one has ended, and with it any write it still had under way.
fn forget_predecessor(inner: &Inner) {
    let mut state = inner.lock();
    if state.parked {
        return;
    }
    state.peer = None;
    state.before = None;
    for child in state.children.values_mut() {
        child.held_back = false;
    }
    drop(state);
    inner.changed.notify_all();
}
