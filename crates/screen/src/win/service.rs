//! The service on the device whose screen it is. It has the rights that the lock screen and the admin prompts ask
//! for, and hands them to nobody whose key is not on its list: what comes over the pipe is sealed by the other
//! device itself, so the core that passes it on, or any program that pretends to be it, can ask for nothing. Whatever
//! can use that other device's key can.

use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle};
use std::pin::pin;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicIsize;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use feresa_protocol::ScreenTold;
use tokio::net::windows::named_pipe::{NamedPipeClient, NamedPipeServer, ServerOptions};
use tokio::sync::{Mutex, Notify, mpsc, watch};
use tokio::time::{sleep, timeout};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_CALL_NOT_IMPLEMENTED, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, HANDLE,
    HANDLE_FLAG_INHERIT, HLOCAL, LocalFree, NO_ERROR, SetHandleInformation, WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    DuplicateTokenEx, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, SecurityIdentification,
    SetTokenInformation, TOKEN_ALL_ACCESS, TokenPrimary, TokenSessionId,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING, SECURITY_IDENTIFICATION,
    SECURITY_SQOS_PRESENT,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows::Win32::System::Pipes::{CreatePipe, GetNamedPipeServerSessionId};
use windows::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;
use windows::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP,
    SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING,
    SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE, SERVICE_STOP_PENDING,
    SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS, SetServiceStatus,
    StartServiceCtrlDispatcherW,
};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CreateProcessAsUserW, GetCurrentProcess,
    HIGH_PRIORITY_CLASS, OpenProcessToken, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
    STARTUPINFOW, WaitForSingleObject,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use super::install::{forget, home, trusted};
use super::{PIPE, SERVICE, wide};
use crate::seal::{self, Met, Opener, Said, Sealer};

/// What a client needs of the pipe: to read and to write, but not to make another instance of it, which would let it
/// pretend to be the service.
const CLIENT: u32 = 0x0012_019b;
/// Full rights for the system, and the above for whoever is signed in at the device.
const WHO_MAY: PCWSTR = w!("D:P(A;;GA;;;SY)(A;;0x12019B;;;IU)");
/// How long a stranger may take to say who it is.
const HELLO: Duration = Duration::from_secs(10);
/// How long the part with the picture may take to put the device's own screen back.
const TIDY: Duration = Duration::from_secs(6);
/// Longer than this no network keeps a picture.
const STUCK: Duration = Duration::from_secs(10);
const LAST_WORDS: Duration = Duration::from_secs(1);
const MAX_FRAME: usize = 64 << 20;
const MAX_LOG: u64 = 1 << 20;

static STOP: Notify = Notify::const_new();
static STATUS: AtomicIsize = AtomicIsize::new(0);

/// To a file beside the program, as nobody sees what a service prints.
fn log(line: &str) {
    let path = home().join("service.log");
    let full = std::fs::metadata(&path).is_ok_and(|it| it.len() > MAX_LOG);
    let mut open = OpenOptions::new();
    let open = if full {
        open.write(true).truncate(true)
    } else {
        open.append(true)
    };
    if let Ok(mut file) = open.create(true).open(&path) {
        let since = std::time::UNIX_EPOCH
            .elapsed()
            .unwrap_or_default()
            .as_secs();
        let _ = writeln!(file, "{since} {line}");
    }
}

/// Only Windows' service manager can start it.
pub fn run() -> ExitCode {
    let mut name = wide(SERVICE);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(name.as_mut_ptr()),
            lpServiceProc: Some(main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    // SAFETY: the table ends with an empty entry and outlives the call.
    match unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn tell(handle: SERVICE_STATUS_HANDLE, state: SERVICE_STATUS_CURRENT_STATE) {
    let stopping = state == SERVICE_STOP_PENDING;
    let status = SERVICE_STATUS {
        dwWaitHint: if stopping {
            (TIDY + STUCK).as_millis() as u32
        } else {
            0
        },
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN,
        ..Default::default()
    };
    // SAFETY: a plain call.
    let _ = unsafe { SetServiceStatus(handle, &status) };
}

unsafe extern "system" fn main(_: u32, _: *mut PWSTR) {
    // SAFETY: the name is the one in the table.
    let handle =
        unsafe { RegisterServiceCtrlHandlerExW(&HSTRING::from(SERVICE), Some(control), None) };
    let Ok(handle) = handle else { return };
    STATUS.store(handle.0 as isize, Relaxed);
    tell(handle, SERVICE_RUNNING);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    match runtime {
        Ok(runtime) => runtime.block_on(async {
            if let Err(err) = listen().await {
                log(&format!("cannot go on: {err}"));
            }
        }),
        Err(err) => log(&format!("cannot start: {err}")),
    }
    tell(handle, SERVICE_STOPPED);
}

unsafe extern "system" fn control(what: u32, _: u32, _: *mut c_void, _: *mut c_void) -> u32 {
    match what {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            tell(
                SERVICE_STATUS_HANDLE(STATUS.load(Relaxed) as *mut _),
                SERVICE_STOP_PENDING,
            );
            STOP.notify_one();
        }
        SERVICE_CONTROL_INTERROGATE => {}
        _ => return ERROR_CALL_NOT_IMPLEMENTED.0,
    }
    NO_ERROR.0
}

struct Rights(PSECURITY_DESCRIPTOR);

impl Rights {
    fn new() -> io::Result<Self> {
        let mut rights = PSECURITY_DESCRIPTOR::default();
        // SAFETY: freed when dropped.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                WHO_MAY,
                SDDL_REVISION_1,
                &mut rights,
                None,
            )?;
        }
        Ok(Rights(rights))
    }

    fn pipe(&self, first: bool) -> io::Result<NamedPipeServer> {
        let mut with = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: false.into(),
        };
        // SAFETY: the attributes are whole, and Windows copies them.
        unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .in_buffer_size(1 << 16)
                .out_buffer_size(1 << 20)
                .create_with_security_attributes_raw(PIPE, (&raw mut with).cast())
        }
    }
}

impl Drop for Rights {
    fn drop(&mut self) {
        // SAFETY: Windows made it for this process.
        unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
    }
}

/// Whose turn it is. The screen is shown to one device at a time, and the newest one gets it.
struct Turns {
    /// Its number, and why the one before it ends.
    newest: watch::Sender<(u64, &'static str)>,
    one: Mutex<()>,
}

impl Turns {
    fn next(&self, why: &'static str) -> u64 {
        self.newest.send_modify(|it| *it = (it.0 + 1, why));
        self.newest.borrow().0
    }
}

async fn listen() -> io::Result<()> {
    let rights = Rights::new()?;
    let turns = Arc::new(Turns {
        newest: watch::Sender::new((0, "")),
        one: Mutex::new(()),
    });
    let mut next = rights.pipe(true)?;
    let all = tokio::task::LocalSet::new();
    all.run_until(async {
        loop {
            tokio::select! {
                connected = next.connect() => connected?,
                () = STOP.notified() => {
                    turns.next("Feresa's service there was stopped.");
                    let _ = timeout(TIDY + STUCK, turns.one.lock()).await;
                    return Ok(());
                }
            }
            let pipe = std::mem::replace(&mut next, rights.pipe(false)?);
            let turns = turns.clone();
            tokio::task::spawn_local(async move {
                if let Err(err) = meet(pipe, &turns).await {
                    log(&format!("a connection ended: {err}"));
                }
            });
        }
    })
    .await
}

async fn meet(mut pipe: NamedPipeServer, turns: &Turns) -> io::Result<()> {
    let (mut from, mut to) = tokio::io::split(&mut pipe);
    let known = trusted();
    let answer = timeout(HELLO, seal::answer(&mut from, &mut to, &known)).await??;
    let (sealer, opener) = match answer {
        Met::In(both) => *both,
        Met::Forget(id) => {
            forget(&id)?;
            // It may be the one that is looking.
            turns.next("The two devices are no longer paired.");
            return Ok(());
        }
        Met::Stranger => {
            // It still has to read why.
            sleep(Duration::from_secs(1)).await;
            return Ok(());
        }
    };
    let mine = turns.next("Another device shows this screen now.");
    let _one = turns.one.lock().await;
    let mut turn = turns.newest.subscribe();
    if turn.borrow().0 != mine {
        return Ok(());
    }
    let agent = Agent::start()?;
    let over = async {
        turn.wait_for(|newest| newest.0 != mine)
            .await
            .map_or("", |it| it.1)
    };
    let Agent {
        ask,
        told,
        ended,
        _job,
    } = agent;
    tokio::select! {
        ended = pass_on(&mut from, opener, ask) => ended,
        ended = pass_back(&mut to, sealer, told, over) => ended,
    }?;
    // It hears that nobody asks any more, lets go of the keys and puts the screen back; the job ends one that hangs.
    let _ = timeout(TIDY, ended).await;
    Ok(())
}

async fn pass_on(
    from: &mut (impl tokio::io::AsyncRead + Unpin),
    mut opener: Opener,
    ask: std::sync::mpsc::Sender<Vec<u8>>,
) -> io::Result<()> {
    loop {
        let said = match opener.read(from).await {
            Ok(said) => said,
            // Hanging up is how it ends.
            Err(err) if matches!(err.kind(), ErrorKind::UnexpectedEof | ErrorKind::BrokenPipe) => {
                return Ok(());
            }
            Err(err) => {
                log(&format!("what came was not understood: {err}"));
                return Ok(());
            }
        };
        if matches!(said, Said::Bytes(_)) || ask.send(said.to_bytes()).is_err() {
            return Ok(());
        }
    }
}

async fn pass_back(
    to: &mut (impl tokio::io::AsyncWrite + Unpin),
    mut sealer: Sealer,
    mut told: mpsc::Receiver<Vec<u8>>,
    over: impl Future<Output = &'static str>,
) -> io::Result<()> {
    let mut over = pin!(over);
    let why = loop {
        let bytes = tokio::select! {
            biased;
            why = &mut over => break why,
            bytes = told.recv() => bytes,
        };
        let Some(bytes) = bytes else { return Ok(()) };
        let said = Said::from_bytes(&bytes)?;
        if !matches!(timeout(STUCK, sealer.write(to, &said)).await, Ok(Ok(()))) {
            return Ok(());
        }
    };
    let told = serde_json::to_string(&ScreenTold::Ended { why: why.into() })?;
    let _ = timeout(LAST_WORDS, sealer.write(to, &Said::Text(told))).await;
    Ok(())
}

/// The part with the picture, running at the device's screen.
struct Agent {
    ask: std::sync::mpsc::Sender<Vec<u8>>,
    told: mpsc::Receiver<Vec<u8>>,
    ended: tokio::task::JoinHandle<()>,
    /// Ends the process with it.
    _job: OwnedHandle,
}

/// A pipe of which the process that is started gets one end.
fn pipe(theirs_reads: bool) -> io::Result<(OwnedHandle, OwnedHandle)> {
    let (mut read, mut write) = (HANDLE::default(), HANDLE::default());
    // SAFETY: both ends are owned from here on.
    unsafe {
        CreatePipe(&mut read, &mut write, None, 1 << 20)?;
        let (read, write) = (
            OwnedHandle::from_raw_handle(read.0),
            OwnedHandle::from_raw_handle(write.0),
        );
        let (ours, theirs) = if theirs_reads {
            (write, read)
        } else {
            (read, write)
        };
        SetHandleInformation(
            HANDLE(theirs.as_raw_handle()),
            HANDLE_FLAG_INHERIT.0,
            HANDLE_FLAG_INHERIT,
        )?;
        Ok((ours, theirs))
    }
}

impl Agent {
    fn start() -> io::Result<Self> {
        let exe = std::env::current_exe()?;
        let program = wide(&exe.to_string_lossy());
        let mut line = wide(&format!("\"{}\" screen-agent", exe.display()));
        let mut desktop = wide(r"winsta0\default");
        let (to_it, its_in) = pipe(true)?;
        let (from_it, its_out) = pipe(false)?;
        // SAFETY: every handle is owned or closed here, and every pointer outlives its call.
        let (process, job) = unsafe {
            let (mut own, mut token) = (HANDLE::default(), HANDLE::default());
            OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut own)?;
            let own = OwnedHandle::from_raw_handle(own.0);
            DuplicateTokenEx(
                HANDLE(own.as_raw_handle()),
                TOKEN_ALL_ACCESS,
                None,
                SecurityIdentification,
                TokenPrimary,
                &mut token,
            )?;
            let token = OwnedHandle::from_raw_handle(token.0);
            let session = WTSGetActiveConsoleSessionId();
            SetTokenInformation(
                HANDLE(token.as_raw_handle()),
                TokenSessionId,
                (&raw const session).cast(),
                4,
            )?;

            let job = OwnedHandle::from_raw_handle(CreateJobObjectW(None, None)?.0);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                HANDLE(job.as_raw_handle()),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )?;

            let start = STARTUPINFOW {
                cb: size_of::<STARTUPINFOW>() as u32,
                lpDesktop: PWSTR(desktop.as_mut_ptr()),
                dwFlags: STARTF_USESTDHANDLES,
                hStdInput: HANDLE(its_in.as_raw_handle()),
                hStdOutput: HANDLE(its_out.as_raw_handle()),
                ..Default::default()
            };
            let mut made = PROCESS_INFORMATION::default();
            CreateProcessAsUserW(
                Some(HANDLE(token.as_raw_handle())),
                PCWSTR(program.as_ptr()),
                Some(PWSTR(line.as_mut_ptr())),
                None,
                None,
                true,
                CREATE_NO_WINDOW | CREATE_SUSPENDED | HIGH_PRIORITY_CLASS,
                None,
                None,
                &start,
                &mut made,
            )?;
            let process = OwnedHandle::from_raw_handle(made.hProcess.0);
            let in_job = AssignProcessToJobObject(HANDLE(job.as_raw_handle()), made.hProcess);
            ResumeThread(made.hThread);
            let _ = CloseHandle(made.hThread);
            in_job?;
            (process, job)
        };
        drop((its_in, its_out));

        let (ask, asks) = std::sync::mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            let mut to = File::from(to_it);
            for bytes in asks {
                let len = (bytes.len() as u32).to_le_bytes();
                if to.write_all(&[&len[..], &bytes].concat()).is_err() {
                    return;
                }
            }
        });
        let (tell, told) = mpsc::channel(8);
        std::thread::spawn(move || {
            let mut from = File::from(from_it);
            while let Ok(bytes) = read(&mut from) {
                if tell.blocking_send(bytes).is_err() {
                    return;
                }
            }
        });
        let ended = tokio::task::spawn_blocking(move || {
            // SAFETY: the handle is open for as long as it is waited for.
            let over = unsafe { WaitForSingleObject(HANDLE(process.as_raw_handle()), u32::MAX) };
            debug_assert_eq!(over, WAIT_OBJECT_0);
        });
        Ok(Agent {
            ask,
            told,
            ended,
            _job: job,
        })
    }
}

fn read(from: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut len = [0; 4];
    from.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_FRAME {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; len];
    from.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// The way to the service on this device; `None` where there is none.
pub async fn connect() -> io::Result<Option<NamedPipeClient>> {
    const BUSY_TRIES: u32 = 40;
    let mut tries = 0;
    let handle = loop {
        match open() {
            Ok(handle) => break handle,
            Err(err) if err.code() == ERROR_FILE_NOT_FOUND.to_hresult() => return Ok(None),
            Err(err) if err.code() != ERROR_PIPE_BUSY.to_hresult() || tries == BUSY_TRIES => {
                return Err(err.into());
            }
            Err(_) => tries += 1,
        }
        sleep(Duration::from_millis(50)).await;
    };
    // Services are the only ones there, so nobody signed in here is on the other end.
    if session_of_server(&handle)? != 0 {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "another program took the place of Feresa's service",
        ));
    }
    // SAFETY: it was opened for overlapped use, and is given away whole.
    unsafe { NamedPipeClient::from_raw_handle(handle.into_raw_handle()) }.map(Some)
}

fn open() -> windows::core::Result<OwnedHandle> {
    // SAFETY: the handle is owned from here on.
    unsafe {
        let handle = CreateFileW(
            &HSTRING::from(PIPE),
            CLIENT,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            None,
        )?;
        Ok(OwnedHandle::from_raw_handle(handle.0))
    }
}

fn session_of_server(pipe: &OwnedHandle) -> windows::core::Result<u32> {
    let mut session = u32::MAX;
    // SAFETY: a plain query on an open pipe.
    unsafe { GetNamedPipeServerSessionId(HANDLE(pipe.as_raw_handle()), &mut session)? };
    Ok(session)
}
