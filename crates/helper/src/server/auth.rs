//! Who may reach the helper: the pipe's DACL and instances, the calling program, the token.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr;

use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows_sys::Win32::Foundation::{HANDLE, HLOCAL, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    TokenUser,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};

use super::Trust;
use crate::engine::spawn::check;

/// The helper holds every instance the pipe allows for its whole life. A core checks the
/// server's pid, and Windows reports whoever made the first instance on every instance, so an
/// instance some other program added would pass that check.
const INSTANCES: usize = 2;

/// The descriptor `D:P(A;;GA;;;<current user>)`, for every instance of the pipe.
pub(super) struct PipeSecurity(PSECURITY_DESCRIPTOR);

// SAFETY: the descriptor is allocated once, only read after that, and freed once on drop.
unsafe impl Send for PipeSecurity {}
unsafe impl Sync for PipeSecurity {}

impl PipeSecurity {
    pub(super) fn new() -> io::Result<PipeSecurity> {
        let sddl: Vec<u16> = format!("D:P(A;;GA;;;{})", user_sid()?)
            .encode_utf16()
            .chain([0])
            .collect();
        let mut descriptor = ptr::null_mut();
        // SAFETY: `sddl` is NUL-terminated; the descriptor comes back in `descriptor`, freed on
        // drop with LocalFree as the call documents.
        check(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                ptr::null_mut(),
            )
        })?;
        Ok(PipeSecurity(descriptor))
    }

    /// An instance that takes local clients only and is not inheritable. The first must be the
    /// pipe's first instance anywhere: a name some other program holds fails.
    pub(super) fn instance(&self, name: &str, first: bool) -> io::Result<NamedPipeServer> {
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0,
            bInheritHandle: 0,
        };
        // SAFETY: `attributes` and the descriptor it points to are valid for the call.
        unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .max_instances(INSTANCES)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(name, (&raw mut attributes).cast())
        }
    }

    /// Every instance the pipe allows, the first made first.
    pub(super) fn instances(&self, name: &str) -> io::Result<Vec<NamedPipeServer>> {
        (0..INSTANCES)
            .map(|i| self.instance(name, i == 0))
            .collect()
    }
}

impl Drop for PipeSecurity {
    fn drop(&mut self) {
        // SAFETY: the descriptor came from ConvertStringSecurityDescriptorToSecurityDescriptorW.
        unsafe { LocalFree(self.0 as HLOCAL) };
    }
}

fn user_sid() -> io::Result<String> {
    let mut raw = ptr::null_mut();
    // SAFETY: the pseudo handle of this process; the token comes back in `raw`.
    check(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) })?;
    // SAFETY: OpenProcessToken succeeded, so `raw` is open and ours alone.
    let token = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut len = 0;
    // SAFETY: a null buffer asks for the size only; that call reports failure by design.
    unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            ptr::null_mut(),
            0,
            &mut len,
        )
    };
    let mut buffer = vec![0usize; (len as usize).div_ceil(size_of::<usize>())];
    // SAFETY: the buffer holds `len` bytes, aligned for the TOKEN_USER the call writes.
    check(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            len,
            &mut len,
        )
    })?;
    // SAFETY: the call above filled the buffer with a TOKEN_USER.
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    let mut text = ptr::null_mut();
    // SAFETY: the SID points into `buffer`, alive here; the string is freed with LocalFree.
    check(unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) })?;
    // SAFETY: ConvertSidToStringSidW gave a NUL-terminated string.
    let sid = unsafe {
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
    };
    // SAFETY: allocated by ConvertSidToStringSidW for us to free.
    unsafe { LocalFree(text as HLOCAL) };
    Ok(sid)
}

/// Why the program at the other end of the pipe may not connect, if it may not. Checked while
/// it holds the pipe, so its pid cannot have been reused.
pub(super) fn refuse_caller(
    trust: &Trust,
    core_exe: &Path,
    pipe: &NamedPipeServer,
) -> Option<String> {
    let mut pid = 0;
    // SAFETY: the handle is the connected instance's, open for the call.
    if let Err(err) = check(unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut pid) })
    {
        return Some(format!("no client pid: {err}"));
    }
    let allowed = match trust {
        Trust::ThisProcess if pid == std::process::id() => return None,
        Trust::ThisProcess => return Some(format!("pid {pid} is not this process")),
        Trust::Exe(exe) => vec![exe.clone()],
        Trust::CoreBeside => {
            let stem = core_exe.file_stem().unwrap_or_default().to_string_lossy();
            vec![
                core_exe.to_path_buf(),
                core_exe.with_file_name(format!("{stem}.old.exe")),
            ]
        }
    };
    match image_path(pid) {
        Ok(image) if allowed.iter().any(|exe| same_file(exe, &image)) => None,
        Ok(image) => Some(format!("pid {pid} runs {}", image.display())),
        Err(err) => Some(format!("no program path for pid {pid}: {err}")),
    }
}

fn image_path(pid: u32) -> io::Result<PathBuf> {
    // SAFETY: a plain open by pid; the result is checked before use.
    let raw: HANDLE = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: OpenProcess succeeded, so `raw` is open and ours alone.
    let process = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut buffer = vec![0u16; 32 * 1024];
    let mut len = buffer.len() as u32;
    // SAFETY: the buffer holds `len` UTF-16 units.
    check(unsafe {
        QueryFullProcessImageNameW(
            process.as_raw_handle(),
            PROCESS_NAME_WIN32,
            buffer.as_mut_ptr(),
            &mut len,
        )
    })?;
    Ok(OsString::from_wide(&buffer[..len as usize]).into())
}

/// Both paths name one existing file, whatever their spelling.
fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a.as_os_str().eq_ignore_ascii_case(b.as_os_str()),
        _ => false,
    }
}

/// 32 random bytes as hex.
pub(super) fn new_token() -> anyhow::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|err| anyhow::anyhow!("the system gave no random bytes: {err}"))?;
    Ok(bytes
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        }))
}
