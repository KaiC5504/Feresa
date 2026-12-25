//! A ConPTY made with `CreatePseudoConsole`.

use std::fs::File;
use std::io;
use std::os::windows::io::{AsRawHandle, IntoRawHandle, OwnedHandle};
use std::ptr;
use std::sync::{Mutex, PoisonError};

use windows_sys::Win32::Foundation::{CloseHandle, GetHandleInformation, HANDLE};
use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType};
use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, PSEUDOCONSOLE_INHERIT_CURSOR,
    ResizePseudoConsole,
};
use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapAlloc, HeapFree};
use windows_sys::Win32::System::Threading::GetProcessId;

use super::pass::duplicate_here;
use super::spawn::pipe;

/// What an `HPCON` points at: `PseudoConsole` in Microsoft's winconpty.h. Windows itself uses it
/// across its own versions, but documents it nowhere, so `parts_hold` tries it before a console
/// changes hands.
#[repr(C)]
#[derive(Clone, Copy)]
struct Parts {
    signal: HANDLE,
    reference: HANDLE,
    host: HANDLE,
}

/// Closing it while its output goes unread can wait until someone reads, so it is closed on a
/// thread of its own while the reader drains.
pub(super) struct Pty(Mutex<Option<HPCON>>);

impl Pty {
    /// The console, with the helper's ends of its input and output. The console first asks
    /// where the cursor is and waits for the answer, which the core sends as initial input.
    pub(super) fn new(cols: u16, rows: u16) -> io::Result<(Pty, File, File)> {
        Pty::make(cols, rows, PSEUDOCONSOLE_INHERIT_CURSOR)
    }

    fn make(cols: u16, rows: u16, flags: u32) -> io::Result<(Pty, File, File)> {
        let (input_read, input_write) = pipe()?;
        let (output_read, output_write) = pipe()?;
        let mut console = 0;
        // SAFETY: both pipe handles are open, and `console` is a valid out pointer. The
        // console keeps copies of the ends it was given, so ours close at the end of scope.
        let result = unsafe {
            CreatePseudoConsole(
                size(cols, rows),
                input_read.as_raw_handle(),
                output_write.as_raw_handle(),
                flags,
                &mut console,
            )
        };
        if result < 0 {
            return Err(io::Error::other(format!(
                "CreatePseudoConsole failed: {result:#x}"
            )));
        }
        Ok((
            Pty(Mutex::new(Some(console))),
            File::from(input_write),
            File::from(output_read),
        ))
    }

    pub(super) fn raw(&self) -> HPCON {
        self.lock().unwrap_or_default()
    }

    /// The signal, reference and host handles, for passing the console on; None once closed.
    pub(super) fn parts(&self) -> Option<[HANDLE; 3]> {
        let console = (*self.lock())?;
        // SAFETY: an open HPCON points at a `Parts`, which `parts_hold` has tried.
        let parts = unsafe { *(console as *const Parts) };
        Some([parts.signal, parts.reference, parts.host])
    }

    /// A console from the handles of one that another helper made.
    pub(super) fn from_parts(handles: [OwnedHandle; 3]) -> io::Result<Pty> {
        // SAFETY: a plain allocation, checked before use. `ClosePseudoConsole` frees it from this
        // same heap and closes the three handles, which it owns from here on.
        unsafe {
            let parts = HeapAlloc(GetProcessHeap(), 0, size_of::<Parts>()).cast::<Parts>();
            if parts.is_null() {
                return Err(io::Error::other("no memory for a console"));
            }
            let [signal, reference, host] = handles.map(IntoRawHandle::into_raw_handle);
            parts.write(Parts {
                signal,
                reference,
                host,
            });
            Ok(Pty(Mutex::new(Some(parts as HPCON))))
        }
    }

    /// Closes only this process's handles of a console another helper keeps, where
    /// `ClosePseudoConsole` could wait for the console itself to end.
    pub(super) fn let_go(&self) {
        let Some(console) = self.lock().take() else {
            return;
        };
        // SAFETY: taken out of the lock, so nothing uses the console after this; its memory is
        // from the process heap, as in `from_parts`.
        unsafe {
            let parts = console as *mut Parts;
            let Parts {
                signal,
                reference,
                host,
            } = *parts;
            for handle in [signal, reference, host] {
                CloseHandle(handle);
            }
            HeapFree(GetProcessHeap(), 0, parts.cast());
        }
    }

    pub(super) fn resize(&self, cols: u16, rows: u16) {
        // Held across the call, so the console cannot be closed under it.
        if let Some(console) = *self.lock() {
            // SAFETY: the console stays open while the lock is held. A failure means it is
            // closing, so there is nothing left to resize.
            unsafe { ResizePseudoConsole(console, size(cols, rows)) };
        }
    }

    pub(super) fn close(&self) {
        let console = self.lock().take();
        if let Some(console) = console {
            // SAFETY: taken out of the lock, so this is the only close.
            unsafe { ClosePseudoConsole(console) };
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<HPCON>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.close();
    }
}

/// Whether a console can be rebuilt from its three handles on this Windows, tried on one made for
/// that.
pub(super) fn parts_hold() -> Result<(), String> {
    let failed = |what: &str| format!("a console cannot be rebuilt here: {what}");
    let (pty, input, output) = Pty::make(80, 25, 0).map_err(|err| failed(&err.to_string()))?;
    // Nobody reads this console, and with its pipes gone it closes without waiting for that.
    drop((input, output));
    let console = pty.raw();
    // SAFETY: the console is open; three handles are read where Windows keeps them, and each is
    // checked to be what it should before anything is done with it.
    let parts = unsafe { ptr::read_unaligned(console as *const Parts) };
    let mut flags = 0;
    // SAFETY: these calls only look at a handle value, and fail for one that is none.
    let shaped = unsafe {
        GetFileType(parts.signal) == FILE_TYPE_PIPE
            && GetHandleInformation(parts.reference, &mut flags) != 0
            && GetProcessId(parts.host) != 0
    };
    if !shaped {
        return Err(failed("its parts are not where they should be"));
    }
    let mut copies = Vec::new();
    for handle in [parts.signal, parts.reference, parts.host] {
        copies.push(duplicate_here(handle).map_err(|err| failed(&err.to_string()))?);
    }
    let copies = copies.try_into().map_err(|_| failed("a part is missing"))?;
    let rebuilt = Pty::from_parts(copies).map_err(|err| failed(&err.to_string()))?;
    // SAFETY: the rebuilt console is open.
    let resized = unsafe { ResizePseudoConsole(rebuilt.raw(), size(100, 30)) };
    rebuilt.let_go();
    if resized < 0 {
        return Err(failed(&format!("resizing it gave {resized:#x}")));
    }
    Ok(())
}

fn size(cols: u16, rows: u16) -> COORD {
    COORD {
        X: cols.min(i16::MAX as u16) as i16,
        Y: rows.min(i16::MAX as u16) as i16,
    }
}
