use std::io::{self, ErrorKind};
use std::os::windows::io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle};
use std::time::Duration;

use tokio::net::windows::named_pipe::{NamedPipeClient, NamedPipeServer, ServerOptions};
use tokio::time::sleep;
use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, HANDLE, HLOCAL, LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING, SECURITY_IDENTIFICATION,
    SECURITY_SQOS_PRESENT,
};
use windows::Win32::System::Pipes::GetNamedPipeServerSessionId;
use windows::core::{HSTRING, PCWSTR, w};

/// What a client needs of the pipe: to read and to write, but not to make another instance of it, which would let it
/// pretend to be the service.
const CLIENT: u32 = 0x0012_019b;
/// Full rights for the system, and the above for whoever is signed in at the device.
const WHO_MAY: PCWSTR = w!("D:P(A;;GA;;;SY)(A;;0x12019B;;;IU)");

pub(crate) struct Descriptor(pub PSECURITY_DESCRIPTOR);

impl Descriptor {
    pub fn new(who_may: PCWSTR) -> windows::core::Result<Self> {
        let mut rights = PSECURITY_DESCRIPTOR::default();
        // SAFETY: freed when dropped.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                who_may,
                SDDL_REVISION_1,
                &mut rights,
                None,
            )?;
        }
        Ok(Self(rights))
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: Windows made it for this process.
        unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
    }
}

/// Who may use a service's pipe, and for what.
pub struct Rights(Descriptor);

impl Rights {
    pub fn new() -> io::Result<Self> {
        Ok(Rights(Descriptor::new(WHO_MAY)?))
    }

    /// The next end for a client to connect to. The `first` one fails where another program took the name.
    pub fn pipe(&self, name: &str, first: bool) -> io::Result<NamedPipeServer> {
        let mut with = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0.0,
            bInheritHandle: false.into(),
        };
        // SAFETY: the attributes are whole, and Windows copies them.
        unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .in_buffer_size(1 << 16)
                .out_buffer_size(1 << 20)
                .create_with_security_attributes_raw(name, (&raw mut with).cast())
        }
    }
}

/// The way to the service with this pipe on this device; `None` where there is none.
pub async fn connect(pipe: &str) -> io::Result<Option<NamedPipeClient>> {
    const BUSY_TRIES: u32 = 40;
    let mut tries = 0;
    let handle = loop {
        match open(pipe) {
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

fn open(pipe: &str) -> windows::core::Result<OwnedHandle> {
    // SAFETY: the handle is owned from here on.
    unsafe {
        let handle = CreateFileW(
            &HSTRING::from(pipe),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_program_of_somebody_signed_in_is_not_taken_for_the_service() {
        let name = format!(r"\\.\pipe\feresa-service-test-{}", std::process::id());
        assert!(connect(&name).await.unwrap().is_none());
        let fake = ServerOptions::new().create(&name).unwrap();
        let met = connect(&name).await;
        // A test that runs as a service itself is on the right side of that line.
        if session_of_this_process() != 0 {
            assert_eq!(met.unwrap_err().kind(), ErrorKind::PermissionDenied);
        }
        drop(fake);
    }

    fn session_of_this_process() -> u32 {
        use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
        let mut session = 0;
        // SAFETY: a plain query about this process.
        unsafe { ProcessIdToSessionId(std::process::id(), &mut session).unwrap() };
        session
    }
}
