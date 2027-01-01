use std::ffi::c_void;
use std::io;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_CANCELLED, ERROR_SERVICE_ALREADY_RUNNING,
    ERROR_SERVICE_EXISTS, ERROR_SERVICE_REQUEST_TIMEOUT, HWND, WAIT_OBJECT_0,
};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::Storage::FileSystem::CreateDirectoryW;
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
    CreateServiceW, DeleteService, ENUM_SERVICE_TYPE, OpenSCManagerW, OpenServiceW,
    QueryServiceStatus, SC_ACTION, SC_ACTION_RESTART, SC_HANDLE, SC_MANAGER_ALL_ACCESS,
    SC_MANAGER_CONNECT, SERVICE_ALL_ACCESS, SERVICE_AUTO_START, SERVICE_CONFIG_DESCRIPTION,
    SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONTROL_STOP, SERVICE_DESCRIPTIONW,
    SERVICE_ERROR_NORMAL, SERVICE_FAILURE_ACTIONSW, SERVICE_QUERY_STATUS, SERVICE_STATUS,
    SERVICE_STOPPED, SERVICE_WIN32_OWN_PROCESS, StartServiceW,
};
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS,
    SHELLEXECUTEINFOW, SHGetKnownFolderPath, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SW_HIDE};
use windows::core::{HSTRING, PCWSTR, PWSTR, Result as WinResult, w};

use crate::pipe::Descriptor;
use crate::{Service, wide};

const STOPS_WITHIN: Duration = Duration::from_secs(15);

/// Only an administrator can write there, so no other program can change what runs with full rights.
pub fn folder_in_programs(name: &str) -> PathBuf {
    // SAFETY: Windows gives a whole string, freed once read.
    let programs = unsafe {
        SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None)
            .ok()
            .map(|path| {
                let text = path.to_string().unwrap_or_default();
                windows::Win32::System::Com::CoTaskMemFree(Some(path.0.cast()));
                text
            })
    };
    PathBuf::from(programs.unwrap_or_else(|| r"C:\Program Files".into())).join(name)
}

/// Makes a folder that only the system and administrators can look into, unless it is there.
pub fn make_private(folder: &Path) -> WinResult<()> {
    make_folder(folder, w!("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"))
}

fn make_folder(folder: &Path, who_may: PCWSTR) -> WinResult<()> {
    let rights = Descriptor::new(who_may)?;
    let with = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: rights.0.0,
        bInheritHandle: false.into(),
    };
    // SAFETY: the attributes are whole, and Windows copies them.
    match unsafe { CreateDirectoryW(&HSTRING::from(folder), Some(&with)) } {
        Err(err) if err.code() != ERROR_ALREADY_EXISTS.to_hresult() => Err(err),
        _ => Ok(()),
    }
}

/// The service says that it stopped a moment before its program lets go of its files.
pub fn once_free<T>(what: impl Fn() -> io::Result<T>) -> io::Result<T> {
    let since = Instant::now();
    loop {
        match what() {
            Err(_) if since.elapsed() < STOPS_WITHIN => sleep(Duration::from_millis(100)),
            done => return done,
        }
    }
}

struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: closed once.
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

fn manager(rights: u32) -> WinResult<Handle> {
    // SAFETY: closed when dropped.
    unsafe { OpenSCManagerW(None, None, rights) }.map(Handle)
}

fn stop(service: &Handle) -> WinResult<()> {
    let mut status = SERVICE_STATUS::default();
    let since = Instant::now();
    // SAFETY: plain calls on an open service.
    unsafe {
        let _ = ControlService(service.0, SERVICE_CONTROL_STOP, &mut status);
        loop {
            QueryServiceStatus(service.0, &mut status)?;
            if status.dwCurrentState == SERVICE_STOPPED {
                return Ok(());
            }
            if since.elapsed() > STOPS_WITHIN {
                return Err(ERROR_SERVICE_REQUEST_TIMEOUT.into());
            }
            sleep(Duration::from_millis(100));
        }
    }
}

impl Service {
    fn open(&self, rights: u32) -> WinResult<Handle> {
        let all = manager(SC_MANAGER_CONNECT)?;
        // SAFETY: closed when dropped.
        unsafe { OpenServiceW(all.0, &HSTRING::from(self.name), rights) }.map(Handle)
    }

    /// Whether it is on this device, running or not.
    pub fn is_set_up(&self) -> bool {
        self.open(SERVICE_QUERY_STATUS).is_ok()
    }

    /// Needs an administrator. Nothing to do where there is none.
    pub fn stop(&self) -> WinResult<()> {
        self.open(SERVICE_ALL_ACCESS)
            .map_or(Ok(()), |service| stop(&service))
    }

    /// Needs an administrator. Nothing to do where there is none.
    pub fn remove(&self) -> WinResult<()> {
        let Ok(service) = self.open(SERVICE_ALL_ACCESS) else {
            return Ok(());
        };
        stop(&service)?;
        // SAFETY: a plain call.
        unsafe { DeleteService(service.0) }
    }

    /// Has Windows run `program` from now on, also after a restart. Needs an administrator.
    pub fn start(&self, program: &Path) -> WinResult<()> {
        let all = manager(SC_MANAGER_ALL_ACCESS)?;
        let line = HSTRING::from(format!("\"{}\" {}", program.display(), self.argument));
        let (name, title) = (HSTRING::from(self.name), HSTRING::from(self.title));
        // SAFETY: plain calls; every string and struct outlives its call.
        unsafe {
            let made = CreateServiceW(
                all.0,
                &name,
                &title,
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                &line,
                None,
                None,
                None,
                None,
                None,
            );
            let service = match made {
                Ok(made) => Handle(made),
                Err(err) if err.code() == ERROR_SERVICE_EXISTS.to_hresult() => {
                    let there = Handle(OpenServiceW(all.0, &name, SERVICE_ALL_ACCESS)?);
                    ChangeServiceConfigW(
                        there.0,
                        ENUM_SERVICE_TYPE(SERVICE_WIN32_OWN_PROCESS.0),
                        SERVICE_AUTO_START,
                        SERVICE_ERROR_NORMAL,
                        &line,
                        None,
                        None,
                        None,
                        None,
                        None,
                        &title,
                    )?;
                    there
                }
                Err(err) => return Err(err),
            };
            let mut about = wide(self.about);
            let about = SERVICE_DESCRIPTIONW {
                lpDescription: PWSTR(about.as_mut_ptr()),
            };
            ChangeServiceConfig2W(
                service.0,
                SERVICE_CONFIG_DESCRIPTION,
                Some((&raw const about).cast()),
            )?;
            let mut again = [SC_ACTION {
                Type: SC_ACTION_RESTART,
                Delay: 2000,
            }; 3];
            let failing = SERVICE_FAILURE_ACTIONSW {
                dwResetPeriod: 600,
                cActions: again.len() as u32,
                lpsaActions: again.as_mut_ptr(),
                ..Default::default()
            };
            ChangeServiceConfig2W(
                service.0,
                SERVICE_CONFIG_FAILURE_ACTIONS,
                Some((&raw const failing).cast::<c_void>()),
            )?;
            match StartServiceW(service.0, None) {
                Err(err) if err.code() != ERROR_SERVICE_ALREADY_RUNNING.to_hresult() => Err(err),
                _ => Ok(()),
            }
        }
    }
}

/// Runs this very program with `arguments` as an administrator, which Windows asks for at the screen, and waits
/// until it ended. Answers whether it said that all went well, and `PermissionDenied` when the prompt is declined.
///
/// With `bring_back` it is for a press the owner just made in the window in front, and is called with that window when
/// another has its place after the prompt. The prompt belongs to it then: the core has no window, and Windows can
/// leave the prompt of a program without one blinking in the taskbar.
pub fn ask_admin(
    arguments: &str,
    bring_back: Option<fn(HWND)>,
    within: Duration,
) -> io::Result<bool> {
    let own = std::env::current_exe()?;
    let (own, with) = (HSTRING::from(own.as_path()), HSTRING::from(arguments));
    // SAFETY: takes nothing.
    let front = || unsafe { GetForegroundWindow() };
    let asked_in = bring_back.map_or(HWND::default(), |_| front());
    let keep_front = || match bring_back {
        Some(bring_back) if !asked_in.is_invalid() && front() != asked_in => bring_back(asked_in),
        _ => {}
    };
    let mut ask = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        hwnd: asked_in,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(own.as_ptr()),
        lpParameters: PCWSTR(with.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: the strings outlive the call, and the process is closed once it ended.
    unsafe {
        let asked = ShellExecuteExW(&mut ask);
        keep_front();
        if let Err(err) = asked {
            return Err(if err.code() == ERROR_CANCELLED.to_hresult() {
                io::ErrorKind::PermissionDenied.into()
            } else {
                io::Error::other(err.message())
            });
        }
        let over = WaitForSingleObject(ask.hProcess, within.as_millis() as u32);
        let mut code = 1;
        let _ = GetExitCodeProcess(ask.hProcess, &mut code);
        let _ = CloseHandle(ask.hProcess);
        keep_front();
        Ok(over == WAIT_OBJECT_0 && code == 0)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_folder_has_only_the_rights_it_was_made_with() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("private");
        // Everyone may ask what its rights are, and nobody may look into it.
        make_folder(&folder, w!("D:P(A;OICI;RCSD;;;WD)")).unwrap();
        let refused = fs::read_dir(&folder).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        assert!(fs::write(folder.join("new"), "").is_err());
        make_folder(&folder, w!("D:P(A;OICI;RCSD;;;WD)")).unwrap();
    }

    #[test]
    fn a_service_that_is_not_there_is_not_set_up() {
        let none = Service {
            name: "FeresaNoSuchService",
            title: "",
            about: "",
            argument: "",
            pipe: r"\\.\pipe\feresa-no-such",
        };
        assert!(!none.is_set_up());
        none.stop().unwrap();
        none.remove().unwrap();
    }
}
