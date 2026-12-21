//! A ConPTY made with `CreatePseudoConsole`.

use std::fs::File;
use std::io;
use std::os::windows::io::AsRawHandle;
use std::sync::{Mutex, PoisonError};

use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, PSEUDOCONSOLE_INHERIT_CURSOR,
    ResizePseudoConsole,
};

use super::spawn::pipe;

/// Closing it while its output goes unread can wait until someone reads, so it is closed on a
/// thread of its own while the reader drains.
pub(super) struct Pty(Mutex<Option<HPCON>>);

impl Pty {
    /// The console, with the helper's ends of its input and output. The console first asks
    /// where the cursor is and waits for the answer, which the core sends as initial input.
    pub(super) fn new(cols: u16, rows: u16) -> io::Result<(Pty, File, File)> {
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
                PSEUDOCONSOLE_INHERIT_CURSOR,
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

fn size(cols: u16, rows: u16) -> COORD {
    COORD {
        X: cols.min(i16::MAX as u16) as i16,
        Y: rows.min(i16::MAX as u16) as i16,
    }
}
