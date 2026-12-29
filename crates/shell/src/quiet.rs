//! Starts a program without the pointer turning into the one that says a program is starting, which
//! `std::process` cannot ask of Windows.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{
    AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle, RawHandle,
};
use std::path::Path;
use std::{io, mem, ptr};

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, HANDLE_FLAG_INHERIT, SetHandleInformation,
};
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CreateProcessW, GetExitCodeProcess, INFINITE, PROCESS_INFORMATION,
    STARTF_FORCEOFFFEEDBACK, STARTF_USESTDHANDLES, STARTUPINFOW, TerminateProcess,
    WaitForSingleObject,
};

use crate::wide;

/// A program that goes on when this is dropped.
pub struct Started {
    process: OwnedHandle,
    pid: u32,
}

impl Started {
    pub fn id(&self) -> u32 {
        self.pid
    }

    /// What it ended with; without an end yet, Windows' own number for that.
    pub fn exit_code(&self) -> u32 {
        let mut code = 0;
        // SAFETY: the handle is open, and the number outlives the call.
        unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) };
        code
    }

    /// Ends it, and returns once it is gone.
    pub fn end(&self) {
        let process = self.process.as_raw_handle();
        // SAFETY: the handle is open and may do both, as this program started the other.
        unsafe {
            TerminateProcess(process, 1);
            WaitForSingleObject(process, INFINITE);
        }
    }
}

impl AsRawHandle for Started {
    fn as_raw_handle(&self) -> RawHandle {
        self.process.as_raw_handle()
    }
}

/// Has `start` make a program outside this one's job by the flag it is given, so that it outlives this one.
pub(crate) fn outside_job<T>(mut start: impl FnMut(u32) -> io::Result<T>) -> io::Result<T> {
    match start(CREATE_BREAKAWAY_FROM_JOB) {
        // A job that forbids breaking away refuses the whole start; the program then shares the job.
        Err(err) if err.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => start(0),
        other => other,
    }
}

pub fn start(exe: &Path, args: &[OsString], flags: u32) -> io::Result<Started> {
    let mut line = quoted(exe.as_os_str());
    for arg in args {
        line.push(u16::from(b' '));
        line.extend(quoted(arg));
    }
    line.push(0);
    let program = wide(exe);
    let says = [
        inherited(io::stdout().as_handle()),
        inherited(io::stderr().as_handle()),
    ];
    let [out, err] = says.each_ref().map(|own| {
        own.as_ref()
            .map_or(ptr::null_mut(), AsRawHandle::as_raw_handle)
    });
    // SAFETY: both texts are NUL-terminated and outlive the call, as do the handles, the structs
    // are plain data, and the two handles it gives are owned here.
    unsafe {
        let info = STARTUPINFOW {
            cb: mem::size_of::<STARTUPINFOW>() as u32,
            dwFlags: STARTF_FORCEOFFFEEDBACK | STARTF_USESTDHANDLES,
            hStdOutput: out,
            hStdError: err,
            ..mem::zeroed()
        };
        let mut made: PROCESS_INFORMATION = mem::zeroed();
        let started = CreateProcessW(
            program.as_ptr(),
            line.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            1,
            flags,
            ptr::null(),
            ptr::null(),
            &info,
            &mut made,
        );
        if started == 0 {
            return Err(io::Error::last_os_error());
        }
        drop(OwnedHandle::from_raw_handle(made.hThread));
        Ok(Started {
            process: OwnedHandle::from_raw_handle(made.hProcess),
            pid: made.dwProcessId,
        })
    }
}

/// What this program writes to, for the other to write there too; a window's program may have none.
fn inherited(own: BorrowedHandle) -> Option<OwnedHandle> {
    if own.as_raw_handle().is_null() {
        return None;
    }
    let handle = own.try_clone_to_owned().ok()?;
    // SAFETY: the handle is open and owned here.
    unsafe {
        SetHandleInformation(
            handle.as_raw_handle(),
            HANDLE_FLAG_INHERIT,
            HANDLE_FLAG_INHERIT,
        )
    };
    Some(handle)
}

/// As the other program's runtime takes it apart again: backslashes count only before a quote.
fn quoted(arg: &OsStr) -> Vec<u16> {
    let (quote, backslash) = (u16::from(b'"'), u16::from(b'\\'));
    let mut out = vec![quote];
    let mut backslashes = 0;
    for unit in arg.encode_wide() {
        if unit == quote {
            out.extend(std::iter::repeat_n(backslash, backslashes + 1));
        }
        backslashes = if unit == backslash {
            backslashes + 1
        } else {
            0
        };
        out.push(unit);
    }
    out.extend(std::iter::repeat_n(backslash, backslashes));
    out.push(quote);
    out
}

#[cfg(test)]
mod tests {
    use std::os::windows::ffi::OsStringExt;

    use windows_sys::Win32::Foundation::WAIT_TIMEOUT;

    use super::*;

    #[test]
    fn an_argument_is_quoted_as_programs_read_it() {
        let read = |arg: &str| OsString::from_wide(&quoted(OsStr::new(arg)));
        assert_eq!(read(r"C:\My Apps\feresa.exe"), r#""C:\My Apps\feresa.exe""#);
        assert_eq!(read(r"C:\My Apps\"), r#""C:\My Apps\\""#);
        assert_eq!(read(r#"a\"b"#), r#""a\\\"b""#);
        assert_eq!(read(""), r#""""#);
    }

    #[test]
    fn a_program_starts_with_its_arguments_and_can_be_ended() {
        let cmd = Path::new(r"C:\Windows\System32\cmd.exe");
        let ends = start(cmd, &["/c".into(), "exit".into(), "0".into()], 0).unwrap();
        // SAFETY: the handle is open.
        assert_eq!(
            unsafe { WaitForSingleObject(ends.as_raw_handle(), 20_000) },
            0
        );
        let ping = Path::new(r"C:\Windows\System32\ping.exe");
        let waits = start(ping, &["-n", "60", "127.0.0.1"].map(Into::into), 0).unwrap();
        // SAFETY: the handle is open.
        assert_eq!(
            unsafe { WaitForSingleObject(waits.as_raw_handle(), 0) },
            WAIT_TIMEOUT
        );
        waits.end();
        // SAFETY: the handle is open.
        assert_eq!(unsafe { WaitForSingleObject(waits.as_raw_handle(), 0) }, 0);
        assert!(start(Path::new(r"C:\no such program.exe"), &[], 0).is_err());
    }
}
