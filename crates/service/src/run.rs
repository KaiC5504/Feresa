use std::ffi::c_void;
use std::io;
use std::pin::Pin;
use std::process::ExitCode;
use std::sync::OnceLock;
use std::sync::atomic::AtomicIsize;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use tokio::sync::Notify;
use windows::Win32::Foundation::{ERROR_CALL_NOT_IMPLEMENTED, NO_ERROR};
use windows::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP,
    SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING,
    SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE, SERVICE_STATUS_HANDLE, SERVICE_STOP_PENDING,
    SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS, SetServiceStatus,
    StartServiceCtrlDispatcherW,
};
use windows::core::{HSTRING, PWSTR};

use crate::{Service, wide};

/// What a service does while it runs.
pub struct Runs {
    pub service: &'static Service,
    /// The longest it may take to end once it is `stopped`.
    pub tidy: Duration,
    pub log: fn(&str),
    pub work: fn() -> Work,
}

pub type Work = Pin<Box<dyn Future<Output = io::Result<()>>>>;

static RUNS: OnceLock<Runs> = OnceLock::new();
static STOP: Notify = Notify::const_new();
static STATUS: AtomicIsize = AtomicIsize::new(0);

/// Until Windows wants the service to end.
pub async fn stopped() {
    STOP.notified().await;
}

/// Only Windows' service manager can start it.
pub fn run(runs: Runs) -> ExitCode {
    let mut name = wide(runs.service.name);
    if RUNS.set(runs).is_err() {
        return ExitCode::FAILURE;
    }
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
        dwWaitHint: match RUNS.get() {
            Some(runs) if stopping => runs.tidy.as_millis() as u32,
            _ => 0,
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
    let Some(runs) = RUNS.get() else { return };
    let name = HSTRING::from(runs.service.name);
    // SAFETY: the name is the one in the table.
    let handle = unsafe { RegisterServiceCtrlHandlerExW(&name, Some(control), None) };
    let Ok(handle) = handle else { return };
    STATUS.store(handle.0 as isize, Relaxed);
    tell(handle, SERVICE_RUNNING);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    match runtime {
        Ok(runtime) => {
            if let Err(err) = runtime.block_on((runs.work)()) {
                (runs.log)(&format!("cannot go on: {err}"));
            }
        }
        Err(err) => (runs.log)(&format!("cannot start: {err}")),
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
