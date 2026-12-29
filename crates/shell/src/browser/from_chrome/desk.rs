//! The window's side: it waits at a pipe for what Chrome's extension sends, one copy at a time.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::Path;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows_sys::Win32::Foundation::{ERROR_NO_DATA, ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};

use super::message::cookies_in;
use super::{Reply, is_same_file, read_message, write_message};
use crate::browser::cookies::{self, Cookie};
use crate::core_link::image_of;
use crate::wide;

const BUFFER: u32 = 64 * 1024;
/// The window an update replaces may still have the pipe.
const TRY_EVERY: Duration = Duration::from_secs(1);
const CALLS_AGAIN: Duration = Duration::from_millis(20);
const NOT_WHOLE: &str = "The copy did not arrive whole, so nothing was changed. Press again.";

pub struct Desk(File);

impl Desk {
    pub fn open(pipe: &str) -> io::Result<Desk> {
        let name = wide(pipe);
        // SAFETY: the name is NUL-terminated and outlives the call; the handle is checked, then owned.
        unsafe {
            let raw = CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                BUFFER,
                BUFFER,
                0,
                ptr::null(),
            );
            if raw == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            Ok(Desk(File::from_raw_handle(raw)))
        }
    }

    /// Takes the next caller. Only `program`, the `feresa.exe` that Chrome starts, gets an answer.
    /// One that goes, or is turned away, changed nothing; an error is the pipe's own.
    pub fn take(
        &mut self,
        program: &Path,
        import: impl FnOnce(Vec<Cookie>) -> Reply,
    ) -> io::Result<()> {
        let pipe = self.0.as_raw_handle();
        // SAFETY: the pipe is open for the call, which waits as no overlapped structure is given.
        if unsafe { ConnectNamedPipe(pipe, ptr::null_mut()) } == 0 {
            let err = io::Error::last_os_error();
            // `ERROR_NO_DATA`: it came and went before this looked, and still has to be let go.
            if ![ERROR_PIPE_CONNECTED, ERROR_NO_DATA]
                .map(|code| Some(code as i32))
                .contains(&err.raw_os_error())
            {
                return Err(err);
            }
        }
        let _ = self.answer(program, import);
        // SAFETY: the pipe is open for the call.
        match unsafe { DisconnectNamedPipe(pipe) } {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        }
    }

    fn answer(
        &mut self,
        program: &Path,
        import: impl FnOnce(Vec<Cookie>) -> Reply,
    ) -> io::Result<()> {
        let mut pid = 0;
        // SAFETY: the pipe is open for the call.
        let known = unsafe { GetNamedPipeClientProcessId(self.0.as_raw_handle(), &mut pid) } != 0;
        let caller = known.then(|| image_of(pid)).flatten();
        if !caller.is_some_and(|image| is_same_file(&image, program)) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut message = cookies::unseal(&read_message(&mut self.0)?)?;
        let cookies = cookies_in(&message);
        cookies::wipe(&mut message);
        let reply = match cookies {
            Ok(cookies) => import(cookies),
            Err(_) => Reply::Refused(NOT_WHOLE.into()),
        };
        write_message(&mut self.0, &serde_json::to_vec(&reply)?)?;
        // Until it is read: letting the caller go throws away what it has not read.
        self.0.sync_all()
    }
}

/// Ends what `serve` began, once the copy under way is over.
pub struct Serving {
    pipe: String,
    is_over: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Serving {
    pub fn end(self) {
        self.is_over.store(true, Ordering::SeqCst);
        // It waits for a caller, and this is one. Between two callers it takes none.
        thread::spawn(move || {
            while !self.thread.is_finished() {
                let _ = OpenOptions::new().read(true).write(true).open(&self.pipe);
                thread::sleep(CALLS_AGAIN);
            }
        });
    }
}

/// Answers on a thread of its own, until that is ended.
pub fn serve(
    pipe: String,
    program: impl AsRef<Path> + Send + 'static,
    import: impl Fn(Vec<Cookie>) -> Reply + Send + 'static,
) -> Serving {
    let is_over = Arc::new(AtomicBool::new(false));
    let (own_pipe, ends) = (pipe.clone(), is_over.clone());
    let thread = thread::spawn(move || {
        let goes_on = || !is_over.load(Ordering::SeqCst);
        while goes_on() {
            if let Ok(mut desk) = Desk::open(&pipe) {
                while goes_on() && desk.take(program.as_ref(), &import).is_ok() {}
            }
            if goes_on() {
                thread::sleep(TRY_EVERY);
            }
        }
    });
    Serving {
        pipe: own_pipe,
        is_over: ends,
        thread,
    }
}
