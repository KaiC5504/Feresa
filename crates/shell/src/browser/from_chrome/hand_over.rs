//! `feresa.exe` as Chrome starts it for the extension: it takes one message, passes it to the
//! window and gives back what the window says.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::{env, process, ptr};

use windows_sys::Win32::Foundation::{ERROR_PIPE_BUSY, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Pipes::WaitNamedPipeW;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
};

use super::{EXTENSION, Reply, is_same_file, pipe_name, read_message, write_message};
use crate::browser::cookies;
use crate::core_link::image_of;
use crate::places;
use crate::wide;

const CHROME: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\chrome.exe";
/// Another copy may still be going in.
const FREE_WITHIN_MS: u32 = 10_000;
const NOT_OPEN: &str = "Open Feresa, then press again.";
const BUSY: &str = "Feresa is still copying. Press again in a moment.";
const CUT_OFF: &str = "Feresa did not finish the copy. Press again.";

/// The extension Chrome starts this program for, which it names first.
pub fn asked_by(mut args: impl Iterator<Item = String>) -> Option<String> {
    args.nth(1)
        .filter(|first| first.starts_with("chrome-extension://"))
}

/// The program's whole work when Chrome starts it. An error says nothing of what was in the message.
pub fn run(extension: &str) -> Result<(), &'static str> {
    if extension != EXTENSION {
        return Err("That is not Feresa's extension.");
    }
    if !is_started_by_chrome() {
        return Err("Only Chrome can start this.");
    }
    let pipe = pipe_name(&places::data_dir());
    pass(&mut io::stdin().lock(), &mut io::stdout().lock(), &pipe)
        .map_err(|_| "Chrome's message did not come through.")
}

/// A message that is cut off is not passed on.
pub(super) fn pass(from: &mut impl Read, to: &mut impl Write, pipe: &str) -> io::Result<()> {
    let mut message = read_message(from)?;
    let sealed = cookies::seal(&message);
    cookies::wipe(&mut message);
    let reply = match open(pipe) {
        Err(err) if is_busy(&err) => refused(BUSY),
        Err(_) => refused(NOT_OPEN),
        Ok(mut window) => write_message(&mut window, &sealed?)
            .and_then(|()| read_message(&mut window))
            .unwrap_or_else(|_| refused(CUT_OFF)),
    };
    write_message(to, &reply)
}

fn refused(why: &str) -> Vec<u8> {
    serde_json::to_vec(&Reply::Refused(why.into())).unwrap_or_default()
}

fn open(pipe: &str) -> io::Result<File> {
    let name = wide(pipe);
    loop {
        let opened = OpenOptions::new()
            .read(true)
            .write(true)
            // Whoever made the pipe may not act as the owner.
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(pipe);
        match opened {
            Err(err) if is_busy(&err) => {
                // SAFETY: the name is NUL-terminated and outlives the call.
                if unsafe { WaitNamedPipeW(name.as_ptr(), FREE_WITHIN_MS) } == 0 {
                    return Err(err);
                }
            }
            opened => return opened,
        }
    }
}

fn is_busy(err: &io::Error) -> bool {
    err.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
}

fn is_started_by_chrome() -> bool {
    let program = |pid: Option<u32>| pid.and_then(|pid| Some((pid, image_of(pid)?)));
    let mut parent = program(parent_of(process::id()));
    // Some versions of Chrome start it through the command prompt.
    let prompt = env::var_os("SystemRoot").map(|root| Path::new(&root).join(r"System32\cmd.exe"));
    if let (Some((pid, image)), Some(prompt)) = (&parent, prompt)
        && is_same_file(image, &prompt)
    {
        parent = program(parent_of(*pid));
    }
    parent.is_some_and(|(_, image)| {
        [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER]
            .into_iter()
            .filter_map(installed_chrome)
            .any(|chrome| is_same_file(&image, &chrome))
    })
}

fn installed_chrome(root: HKEY) -> Option<PathBuf> {
    let key = wide(CHROME);
    let mut path = [0u16; 1024];
    let mut size = size_of_val(&path) as u32;
    // SAFETY: the key is NUL-terminated, and `size` is the buffer's own.
    let status = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            ptr::null(),
            RRF_RT_REG_SZ,
            ptr::null_mut(),
            path.as_mut_ptr().cast(),
            &raw mut size,
        )
    };
    let length = path.iter().position(|unit| *unit == 0)?;
    (status == 0).then(|| String::from_utf16_lossy(&path[..length]).into())
}

fn parent_of(pid: u32) -> Option<u32> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

    // SAFETY: a plain call; the result is checked, then owned.
    let snapshot = unsafe {
        let raw = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if raw == INVALID_HANDLE_VALUE {
            return None;
        }
        OwnedHandle::from_raw_handle(raw)
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        // SAFETY: a plain struct of numbers, for which all zeros is a value.
        ..unsafe { std::mem::zeroed() }
    };
    // SAFETY: the snapshot is open, and the entry says its own size.
    let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while more != 0 {
        if entry.th32ProcessID == pid {
            return Some(entry.th32ParentProcessID);
        }
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    None
}
