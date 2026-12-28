//! Windows' own word on each program that starts or ends in a chat's or a terminal's job, so nothing has to be
//! looked for meanwhile.

use std::collections::HashMap;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, OnceLock, PoisonError, Weak};
use std::time::Duration;

use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::IO::{
    CreateIoCompletionPort, GetQueuedCompletionStatus, PostQueuedCompletionStatus,
};
use windows_sys::Win32::System::JobObjects::{
    JOBOBJECT_ASSOCIATE_COMPLETION_PORT, JobObjectAssociateCompletionPortInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::SystemServices::{
    JOB_OBJECT_MSG_ABNORMAL_EXIT_PROCESS, JOB_OBJECT_MSG_EXIT_PROCESS, JOB_OBJECT_MSG_NEW_PROCESS,
};
use windows_sys::Win32::System::Threading::INFINITE;

/// How far behind Windows its thread can be: most of a second was seen while a program was loading
/// from a busy drive.
pub(super) const BEHIND: Duration = Duration::from_secs(if cfg!(test) { 60 } else { 2 });
/// The key of a mark. The jobs have those from 1 on.
const MARK: usize = 0;

/// Hears of the programs of one job.
pub(super) trait Hears: Send + Sync {
    fn started(&self, id: u32);
    fn ended(&self, id: u32);
}

struct Port {
    handle: OwnedHandle,
    followers: Mutex<HashMap<usize, Weak<dyn Hears>>>,
    marks: Mutex<Marks>,
    passed: Condvar,
}

/// The last mark that was put behind what Windows had told by then, and the last one reached.
#[derive(Default)]
struct Marks {
    put: u32,
    reached: u32,
}

/// Tells `follower` of its job's programs from here on.
pub(super) fn listen(job: &OwnedHandle, follower: Weak<dyn Hears>) -> io::Result<()> {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    let port = port()?;
    let key = NEXT.fetch_add(1, Ordering::Relaxed);
    {
        let mut followers = port
            .followers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        followers.retain(|_, follower| follower.strong_count() > 0);
        followers.insert(key, follower);
    }
    // A job keeps the port of a core before this one until it is taken off.
    associate(job, 0, ptr::null_mut()).or_else(|err| {
        tracing::debug!("a chat's job had no port to take off: {err}");
        io::Result::Ok(())
    })?;
    associate(job, key, port.handle.as_raw_handle())
}

/// Waits until all that Windows has told so far is passed on.
pub(super) fn catch_up() {
    let Ok(port) = port() else { return };
    let mut marks = port.marks.lock().unwrap_or_else(PoisonError::into_inner);
    marks.put += 1;
    let mark = marks.put;
    // SAFETY: the port is never closed, and nothing is read through the null.
    let put = unsafe {
        PostQueuedCompletionStatus(port.handle.as_raw_handle(), mark, MARK, ptr::null_mut())
    };
    if put == 0 {
        let err = io::Error::last_os_error();
        tracing::warn!("cannot wait for what Windows tells of programs: {err}");
        return;
    }
    let is_behind = |it: &mut Marks| it.reached < mark;
    let waited = port.passed.wait_timeout_while(marks, BEHIND, is_behind);
    if waited.unwrap_or_else(PoisonError::into_inner).1.timed_out() {
        tracing::warn!("what Windows tells of programs is not passed on in time");
    }
}

fn associate(job: &OwnedHandle, key: usize, port: HANDLE) -> io::Result<()> {
    let to = JOBOBJECT_ASSOCIATE_COMPLETION_PORT {
        CompletionKey: ptr::without_provenance_mut(key),
        CompletionPort: port,
    };
    // SAFETY: the job is open, and `to` is what this class takes, with its size.
    let ok = unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectAssociateCompletionPortInformation,
            (&raw const to).cast(),
            size_of_val(&to) as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// One for the whole program, with a thread that waits on it.
fn port() -> io::Result<&'static Port> {
    static PORT: OnceLock<Result<Port, String>> = OnceLock::new();
    let port = PORT.get_or_init(|| {
        let port = open().map_err(|err| err.to_string())?;
        std::thread::Builder::new()
            .name("programs".into())
            .spawn(hear)
            .map_err(|err| err.to_string())?;
        Ok(port)
    });
    port.as_ref().map_err(|err| io::Error::other(err.as_str()))
}

fn open() -> io::Result<Port> {
    // SAFETY: makes a new port, with no file and no port before it; the result is checked.
    let raw = unsafe { CreateIoCompletionPort(INVALID_HANDLE_VALUE, ptr::null_mut(), 0, 1) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(Port {
        // SAFETY: `raw` is a fresh handle owned by nothing else.
        handle: unsafe { OwnedHandle::from_raw_handle(raw) },
        followers: Mutex::default(),
        marks: Mutex::default(),
        passed: Condvar::new(),
    })
}

fn hear() {
    let Ok(port) = port() else { return };
    loop {
        let (mut what, mut key, mut id) = (0, 0, ptr::null_mut());
        // SAFETY: the port is never closed, and the out pointers are live.
        let ok = unsafe {
            GetQueuedCompletionStatus(
                port.handle.as_raw_handle(),
                &mut what,
                &mut key,
                &mut id,
                INFINITE,
            )
        };
        if ok == 0 {
            continue;
        }
        if key == MARK {
            let mut marks = port.marks.lock().unwrap_or_else(PoisonError::into_inner);
            marks.reached = what;
            port.passed.notify_all();
            continue;
        }
        let follower = {
            let followers = port
                .followers
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            followers.get(&key).and_then(Weak::upgrade)
        };
        let Some(follower) = follower else { continue };
        // Where a file's port has a pointer, a job's has the process id.
        let id = id.addr() as u32;
        match what {
            JOB_OBJECT_MSG_NEW_PROCESS => follower.started(id),
            JOB_OBJECT_MSG_EXIT_PROCESS | JOB_OBJECT_MSG_ABNORMAL_EXIT_PROCESS => {
                follower.ended(id);
            }
            _ => {}
        }
    }
}
