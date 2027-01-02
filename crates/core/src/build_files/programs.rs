//! Whether a worktree's build files are in use, by looking at every program that runs.

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};

use windows_sys::Wdk::System::Threading::ProcessBasicInformation;
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::ProcessStatus::EnumProcesses;
use windows_sys::Win32::System::Threading::{PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ};

use crate::load::{Process, open_process, tree};
use crate::worktrees::path_key;

/// These run for as long as a build or test does, also between two test programs.
const BUILDERS: [&str; 4] = ["cargo.exe", "cargo-nextest.exe", "rustc.exe", "rustdoc.exe"];

/// Whether a program in `target` runs, or a build or test of `worktree`.
pub fn any_of(worktree: &Path, target: &Path) -> io::Result<bool> {
    let (worktree, target) = (path_key(worktree), path_key(target));
    let mut all = ids()?.into_iter().filter_map(Process::open);
    Ok(all.any(|process| {
        let Some(program) = process.file() else {
            return false;
        };
        let builds = Path::new(&program).file_name().is_some_and(|name| {
            BUILDERS
                .iter()
                .any(|builder| name.eq_ignore_ascii_case(builder))
        });
        is_in(&as_key(&program), &target) || builds && may_work_in(&process, &worktree)
    }))
}

/// `worktree` is its key.
pub fn may_work_in(process: &Process, worktree: &str) -> bool {
    match started_with(process.id) {
        Some((folder, command)) => {
            is_in(&path_key(&folder), worktree) || as_key(&command).contains(worktree)
        }
        // One that does not tell may work here, but for one that has ended: Windows lists it for a
        // while after its memory is gone, and those of other projects end all the time.
        None => process.end_time().is_none(),
    }
}

/// `true` too when Windows does not tell.
pub fn is_running(id: u32) -> bool {
    ids().map_or(true, |ids| ids.contains(&id))
}

fn as_key(text: &str) -> String {
    text.replace('\\', "/").to_lowercase()
}

fn is_in(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn ids() -> io::Result<Vec<u32>> {
    let mut ids = vec![0u32; 4096];
    loop {
        let size = size_of_val(&ids[..]) as u32;
        let mut filled = 0;
        // SAFETY: `ids` is writable for `size` bytes and the out pointer is live.
        if unsafe { EnumProcesses(ids.as_mut_ptr(), size, &mut filled) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if filled < size {
            ids.truncate(filled as usize / size_of::<u32>());
            return Ok(ids);
        }
        // Filled to the end, which is also how a list that was cut off looks.
        ids.resize(ids.len() * 2, 0);
    }
}

/// The folder a program works in and its command line. Windows has no call for either, so they are
/// read where every 64-bit program keeps them.
fn started_with(id: u32) -> Option<(PathBuf, String)> {
    const PARAMETERS: usize = 0x20;
    const FOLDER: usize = 0x38;
    const COMMAND: usize = 0x70;
    let process = open_process(id, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ)?;
    // PROCESS_BASIC_INFORMATION: six fields as wide as a pointer, the second the block's address.
    let mut basic = [0usize; 6];
    tree::ask(&process, ProcessBasicInformation, &mut basic)?;
    if basic[1] == 0 {
        return None;
    }
    let mut parameters = [0usize];
    read(&process, basic[1] + PARAMETERS, &mut parameters)?;
    let folder = text(&process, parameters[0] + FOLDER)?;
    let command = text(&process, parameters[0] + COMMAND)?;
    Some((folder.into(), command.to_string_lossy().into_owned()))
}

/// A UNICODE_STRING: its length in bytes in the lowest 16 bits, then where its characters are.
fn text(process: &OwnedHandle, at: usize) -> Option<OsString> {
    let mut string = [0usize; 2];
    read(process, at, &mut string)?;
    let mut characters = vec![0u16; usize::from(string[0] as u16) / 2];
    read(process, string[1], &mut characters)?;
    Some(OsString::from_wide(&characters))
}

fn read<T: Copy>(process: &OwnedHandle, at: usize, into: &mut [T]) -> Option<()> {
    let size = size_of_val(into);
    let mut done = 0;
    // SAFETY: `into` is writable for `size` bytes; an address that is not the other program's to
    // read only makes the call fail.
    let ok = unsafe {
        ReadProcessMemory(
            process.as_raw_handle(),
            at as *const _,
            into.as_mut_ptr().cast(),
            size,
            &mut done,
        )
    };
    (ok != 0 && done == size).then_some(())
}
