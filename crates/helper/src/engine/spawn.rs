//! Starting a child with `CreateProcessW`: suspended, put in its own job, then resumed, so it
//! runs no instruction outside the job. A piped child inherits exactly its three pipe ends
//! through `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`; a console child inherits nothing.
//!
//! The pipe ends are inheritable while the child starts, and a program started the usual way
//! takes every inheritable handle in the process, so anything else this process starts with
//! inheritance on goes through `start_alone`.

use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr;
use std::sync::{Arc, PoisonError, RwLock};

use feresa_helper_protocol::{Mode, Spawn};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, HANDLE, HANDLE_FLAG_INHERIT,
    INVALID_HANDLE_VALUE, SetHandleInformation,
};
use windows_sys::Win32::System::Console::{HPCON, SetConsoleCtrlHandler};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_SUSPENDED,
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION,
    ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess,
    UpdateProcThreadAttribute,
};

use super::SpawnError;
use super::console::Pty;
use super::job::Job;

const PIPE_BUFFER: u32 = 64 << 10;

/// Read while a handle of the engine's is inheritable, so children still start side by side
/// (each inherits only its own handles through its list); written by `start_alone`.
static INHERITABLE: RwLock<()> = RwLock::new(());

/// Runs `start`, which starts a program the usual way (as `std::process::Command` does,
/// inheriting every inheritable handle in this process), while no handle of an engine in this
/// process is inheritable, so the program cannot take a child's pipe ends and hold its output
/// open.
pub fn start_alone<T>(start: impl FnOnce() -> T) -> T {
    let _alone = INHERITABLE.write().unwrap_or_else(PoisonError::into_inner);
    start()
}

/// A child running inside its job.
pub(super) struct Started {
    pub pid: u32,
    pub process: OwnedHandle,
    // Before `pty`: a console closed while nobody reads its output may wait forever, and a
    // closed reading end lets it finish.
    pub io: Io,
    pub pty: Option<Arc<Pty>>,
    pub job: Job,
}

/// The helper's ends of the child's streams.
pub(super) enum Io {
    Piped {
        stdin: File,
        stdout: File,
        stderr: File,
    },
    Console {
        input: File,
        output: File,
    },
}

pub(super) fn start(spawn: &Spawn) -> Result<Started, SpawnError> {
    let failed = |what: &str, err: io::Error| SpawnError {
        not_found: matches!(
            err.raw_os_error().map(|code| code as u32),
            Some(ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
        ),
        message: format!("{what} {}: {err}", spawn.exe),
    };
    let mut command_line =
        command_line(&spawn.exe, &spawn.args).map_err(|err| failed("cannot start", err))?;
    let env = env_block(&spawn.env).map_err(|err| failed("cannot start", err))?;
    let cwd = (!spawn.cwd.is_empty())
        .then(|| wide(&spawn.cwd))
        .transpose()
        .map_err(|err| failed("cannot start", err))?;
    let job = Job::new().map_err(|err| failed("no job for", err))?;
    let mut info = STARTUPINFOEXW::default();
    info.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    info.StartupInfo.dwFlags = STARTF_USESTDHANDLES;

    let mut create = |info: &mut STARTUPINFOEXW, inherit: bool, flags: u32| {
        let mut process = PROCESS_INFORMATION::default();
        // SAFETY: every pointer is valid for the call: the command line is mutable and
        // NUL-terminated, the environment is a double-NUL-terminated UTF-16 block, the
        // directory is NUL-terminated or null, and `info` carries an initialized attribute
        // list whose values outlive the call.
        check(unsafe {
            CreateProcessW(
                ptr::null(),
                command_line.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                inherit.into(),
                EXTENDED_STARTUPINFO_PRESENT
                    | CREATE_SUSPENDED
                    | CREATE_UNICODE_ENVIRONMENT
                    | flags,
                env.as_ptr().cast(),
                cwd.as_ref().map_or(ptr::null(), |cwd| cwd.as_ptr()),
                &info.StartupInfo,
                &mut process,
            )
        })
        .map(|()| process)
    };

    let (process, io, pty) = match spawn.mode {
        Mode::Piped => {
            // Taken before the pipes, so on an early return they close before it is let go.
            let _inheritable = INHERITABLE.read().unwrap_or_else(PoisonError::into_inner);
            let pipes = (|| Ok::<_, io::Error>((pipe()?, pipe()?, pipe()?)))()
                .map_err(|err| failed("no pipes for", err))?;
            let (
                (stdin_read, stdin_write),
                (stdout_read, stdout_write),
                (stderr_read, stderr_write),
            ) = pipes;
            let inherited = [
                stdin_read.as_raw_handle(),
                stdout_write.as_raw_handle(),
                stderr_write.as_raw_handle(),
            ];
            let mut attributes = Attributes::new().map_err(|err| failed("cannot start", err))?;
            // SAFETY: the list holds a pointer to `inherited`, which outlives `create`, the
            // list's only use.
            unsafe {
                attributes.set(
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                    inherited.as_ptr().cast(),
                    size_of_val(&inherited),
                )
            }
            .map_err(|err| failed("cannot start", err))?;
            // The handle list only takes inheritable handles. They are ours alone and closed
            // right after the child has its copies.
            for handle in inherited {
                set_inheritable(handle).map_err(|err| failed("cannot start", err))?;
            }
            info.StartupInfo.hStdInput = inherited[0];
            info.StartupInfo.hStdOutput = inherited[1];
            info.StartupInfo.hStdError = inherited[2];
            info.lpAttributeList = attributes.list();
            let process = create(&mut info, true, CREATE_NO_WINDOW);
            drop((stdin_read, stdout_write, stderr_write));
            let io = Io::Piped {
                stdin: File::from(stdin_write),
                stdout: File::from(stdout_read),
                stderr: File::from(stderr_read),
            };
            (process, io, None)
        }
        Mode::Console { cols, rows } => {
            let made = {
                // `CreatePseudoConsole` makes inheritable copies of its pipe ends while it
                // starts the console's own process.
                let _inheritable = INHERITABLE.read().unwrap_or_else(PoisonError::into_inner);
                Pty::new(cols, rows)
            };
            let (pty, input, output) = made.map_err(|err| failed("no console for", err))?;
            let mut attributes = Attributes::new().map_err(|err| failed("cannot start", err))?;
            // SAFETY: for this attribute the value is the console handle itself, which `pty`
            // keeps open past `create`.
            unsafe {
                attributes.set(
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                    pty.raw() as *const c_void,
                    size_of::<HPCON>(),
                )
            }
            .map_err(|err| failed("cannot start", err))?;
            // Left unset, a child whose parent has its own stdio redirected writes there
            // instead of to the console.
            info.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
            info.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
            info.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
            info.lpAttributeList = attributes.list();
            // A child takes on whether its parent ignores Ctrl+C, and a process started in a
            // new process group, as the helper and the core are, ignores it; a shell must
            // stop what it runs when Ctrl+C is typed into its console.
            // SAFETY: with no handler this only clears this process's ignore flag.
            unsafe { SetConsoleCtrlHandler(None, 0) };
            let process = create(&mut info, false, 0);
            (process, Io::Console { input, output }, Some(Arc::new(pty)))
        }
    };
    let process = match process {
        Ok(process) => process,
        Err(err) => {
            drop(io);
            drop(pty);
            return Err(failed("cannot start", err));
        }
    };
    // SAFETY: CreateProcessW succeeded, so both handles are open and ours alone.
    let (process_handle, thread) = unsafe {
        (
            OwnedHandle::from_raw_handle(process.hProcess),
            OwnedHandle::from_raw_handle(process.hThread),
        )
    };
    let ran = job.assign(process.hProcess).and_then(|()| {
        // SAFETY: `thread` is the open handle of the child's suspended first thread.
        match unsafe { ResumeThread(thread.as_raw_handle()) } {
            u32::MAX => Err(io::Error::last_os_error()),
            _ => Ok(()),
        }
    });
    if let Err(err) = ran {
        // SAFETY: `process_handle` is open; the child never ran.
        unsafe { TerminateProcess(process_handle.as_raw_handle(), 1) };
        drop(io);
        drop(pty);
        return Err(failed("cannot start", err));
    }
    Ok(Started {
        pid: process.dwProcessId,
        process: process_handle,
        io,
        pty,
        job,
    })
}

/// `exe` started outside every job it may leave, with one end of each of two pipes as its stdin
/// and stdout and no other handle of this process.
pub(super) fn start_beside(
    exe: &Path,
    args: &[String],
) -> io::Result<(OwnedHandle, u32, File, File)> {
    let mut line = command_line(&exe.to_string_lossy(), args)?;
    // Taken before the pipes, so on an early return they close before it is let go.
    let _inheritable = INHERITABLE.read().unwrap_or_else(PoisonError::into_inner);
    let (its_input, to) = pipe()?;
    let (from, its_output) = pipe()?;
    let inherited = [its_input.as_raw_handle(), its_output.as_raw_handle()];
    let mut attributes = Attributes::new()?;
    // SAFETY: the list holds a pointer to `inherited`, which outlives the list's only use.
    unsafe {
        attributes.set(
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            inherited.as_ptr().cast(),
            size_of_val(&inherited),
        )
    }?;
    for handle in inherited {
        set_inheritable(handle)?;
    }
    let mut info = STARTUPINFOEXW::default();
    info.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    info.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    info.StartupInfo.hStdInput = inherited[0];
    info.StartupInfo.hStdOutput = inherited[1];
    info.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
    info.lpAttributeList = attributes.list();
    let mut create = |flags| {
        let mut process = PROCESS_INFORMATION::default();
        // SAFETY: the command line is mutable and NUL-terminated, `info` carries an initialized
        // attribute list, and the null pointers ask for this process's environment and folder.
        check(unsafe {
            CreateProcessW(
                ptr::null(),
                line.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                1,
                EXTENDED_STARTUPINFO_PRESENT | flags,
                ptr::null(),
                ptr::null(),
                &info.StartupInfo,
                &mut process,
            )
        })
        .map(|()| process)
    };
    let flags = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;
    let process = match create(flags | CREATE_BREAKAWAY_FROM_JOB) {
        Err(err) if err.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => create(flags),
        other => other,
    }?;
    // SAFETY: CreateProcessW succeeded, so both handles are open and ours alone.
    let handle = unsafe {
        drop(OwnedHandle::from_raw_handle(process.hThread));
        OwnedHandle::from_raw_handle(process.hProcess)
    };
    Ok((
        handle,
        process.dwProcessId,
        File::from(to),
        File::from(from),
    ))
}

/// An anonymous pipe, both ends not inheritable: `(read, write)`.
pub(super) fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let (mut read, mut write) = (ptr::null_mut(), ptr::null_mut());
    // SAFETY: both out pointers are valid; null attributes make the handles not inheritable.
    check(unsafe { CreatePipe(&mut read, &mut write, ptr::null(), PIPE_BUFFER) })?;
    // SAFETY: CreatePipe succeeded, so both handles are open and ours alone.
    Ok(unsafe {
        (
            OwnedHandle::from_raw_handle(read),
            OwnedHandle::from_raw_handle(write),
        )
    })
}

fn set_inheritable(handle: HANDLE) -> io::Result<()> {
    // SAFETY: `handle` is open for the call.
    check(unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) })
}

/// A one-attribute list for `STARTUPINFOEXW`.
struct Attributes(Vec<usize>);

impl Attributes {
    fn new() -> io::Result<Attributes> {
        let mut size = 0;
        // SAFETY: a null list asks for the size only; that call reports failure by design.
        unsafe { InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut size) };
        let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
        // SAFETY: the buffer is `size` bytes, aligned for the pointers the list holds.
        check(unsafe {
            InitializeProcThreadAttributeList(buffer.as_mut_ptr().cast(), 1, 0, &mut size)
        })?;
        Ok(Attributes(buffer))
    }

    fn list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }

    /// # Safety
    /// What `value` points to must stay valid for as long as the list is used.
    unsafe fn set(&mut self, attribute: u32, value: *const c_void, size: usize) -> io::Result<()> {
        // SAFETY: the list is initialized; the caller vouches for `value`.
        check(unsafe {
            UpdateProcThreadAttribute(
                self.list(),
                0,
                attribute as usize,
                value,
                size,
                ptr::null_mut(),
                ptr::null(),
            )
        })
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: the list was initialized in `new`.
        unsafe { DeleteProcThreadAttributeList(self.list()) };
    }
}

/// The exe quoted, then each argument quoted the way the C runtime splits them again.
pub(crate) fn command_line(exe: &str, args: &[String]) -> io::Result<Vec<u16>> {
    if exe.contains('"') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a quote in the program path",
        ));
    }
    let mut line = format!("\"{exe}\"");
    for arg in args {
        line.push(' ');
        push_arg(&mut line, arg);
    }
    wide(&line)
}

fn push_arg(line: &mut String, arg: &str) {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\x0b', '"']) {
        line.push_str(arg);
        return;
    }
    line.push('"');
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                line.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                line.push('"');
                backslashes = 0;
            }
            _ => {
                line.extend(std::iter::repeat_n('\\', backslashes));
                line.push(c);
                backslashes = 0;
            }
        }
    }
    line.extend(std::iter::repeat_n('\\', backslashes * 2));
    line.push('"');
}

/// `NAME=value` entries sorted by name ignoring case, as Windows keeps them, then an empty one.
fn env_block(env: &[(String, String)]) -> io::Result<Vec<u16>> {
    let mut entries: Vec<&(String, String)> = env.iter().collect();
    entries.sort_by_cached_key(|(name, _)| name.to_uppercase());
    let mut block = Vec::new();
    for (name, value) in entries {
        if name.is_empty() || name.contains('\0') || value.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a bad environment entry",
            ));
        }
        block.extend(name.encode_utf16());
        block.push(u16::from(b'='));
        block.extend(value.encode_utf16());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

fn wide(text: &str) -> io::Result<Vec<u16>> {
    if text.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a NUL in a string",
        ));
    }
    Ok(text.encode_utf16().chain([0]).collect())
}

pub(crate) fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Takes ownership of a handle a Win32 call just returned, so it is closed exactly once.
///
/// # Safety
/// `raw` must be null, INVALID_HANDLE_VALUE, or an open handle that nothing else owns.
pub(super) unsafe fn owned(raw: HANDLE) -> io::Result<OwnedHandle> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the caller guarantees `raw` is open and unowned.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(exe: &str, args: &[&str]) -> String {
        let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        let wide = command_line(exe, &args).unwrap();
        String::from_utf16(&wide[..wide.len() - 1]).unwrap()
    }

    #[test]
    fn arguments_are_quoted_as_the_c_runtime_reads_them() {
        assert_eq!(line(r"C:\a b\x.exe", &["plain"]), r#""C:\a b\x.exe" plain"#);
        assert_eq!(line("x", &["", "a b", r"a\b"]), r#""x" "" "a b" a\b"#);
        assert_eq!(line("x", &[r#"say "hi""#]), r#""x" "say \"hi\"""#);
        assert_eq!(line("x", &[r"dir\ x\"]), r#""x" "dir\ x\\""#);
        assert_eq!(line("x", &[r#"a\"b"#]), r#""x" "a\\\"b""#);
    }

    #[test]
    fn the_environment_block_is_sorted_and_ends_twice() {
        let env = [
            ("b".to_string(), "2".to_string()),
            ("A".to_string(), "1".to_string()),
        ];
        let block = env_block(&env).unwrap();
        assert_eq!(String::from_utf16(&block).unwrap(), "A=1\0b=2\0\0");
        assert_eq!(env_block(&[]).unwrap(), [0, 0]);
    }
}
