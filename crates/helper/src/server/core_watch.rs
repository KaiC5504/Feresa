//! What the helper does with no core: start a vanished one again, and give up after a while.

use std::collections::VecDeque;
use std::io;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr;
use std::time::Duration;

use tokio::time::Instant;
use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CreateProcessW,
    PROCESS_INFORMATION, STARTUPINFOW,
};

use crate::engine::spawn::{check, command_line};

/// When a core that left without Detach or Shutdown is started again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestartRule {
    /// How long after the pipe closed.
    pub after: Duration,
    /// At most this many starts...
    pub max: u32,
    /// ...in this long.
    pub within: Duration,
}

impl Default for RestartRule {
    fn default() -> RestartRule {
        RestartRule {
            after: Duration::from_secs(1),
            max: 3,
            within: Duration::from_secs(10 * 60),
        }
    }
}

pub(super) struct CoreWatch {
    rule: RestartRule,
    no_core_exit: Duration,
    starts: VecDeque<Instant>,
    restart_at: Option<Instant>,
    alone_since: Option<Instant>,
}

impl CoreWatch {
    pub(super) fn new(rule: RestartRule, no_core_exit: Duration) -> CoreWatch {
        CoreWatch {
            rule,
            no_core_exit,
            starts: VecDeque::new(),
            restart_at: None,
            alone_since: Some(Instant::now()),
        }
    }

    /// A core was here until just now and is to come back at once, or it has gone too.
    pub(super) fn expected(&mut self, within: Duration) {
        self.restart_at = Some(Instant::now() + within);
    }

    pub(super) fn connected(&mut self) {
        self.restart_at = None;
        self.alone_since = None;
    }

    /// The core left on purpose: nothing is started.
    pub(super) fn detached(&mut self) {
        self.alone_since = Some(Instant::now());
    }

    /// The core went without a word. False when it has been started too often to try again.
    pub(super) fn vanished(&mut self) -> bool {
        let now = Instant::now();
        self.alone_since = Some(now);
        while self
            .starts
            .front()
            .is_some_and(|&start| now.duration_since(start) >= self.rule.within)
        {
            self.starts.pop_front();
        }
        let allowed = self.starts.len() < self.rule.max as usize;
        if allowed {
            self.restart_at = Some(now + self.rule.after);
        }
        allowed
    }

    pub(super) fn restart_at(&self) -> Option<Instant> {
        self.restart_at
    }

    pub(super) fn restarting(&mut self) {
        self.restart_at = None;
        self.starts.push_back(Instant::now());
    }

    /// When the helper ends everything and exits for want of a core.
    pub(super) fn give_up_at(&self) -> Option<Instant> {
        self.alone_since.map(|since| since + self.no_core_exit)
    }
}

/// Starts the core detached, as the window does: its own hidden console, outside the helper's
/// job when it may leave it, and inheriting none of the helper's handles (a child's pipe end it
/// held would keep that child's output open).
pub(super) fn start_core(core_exe: &Path, data_dir: &Path, dev: bool) -> io::Result<u32> {
    let mut args = vec![
        "--data-dir".to_string(),
        data_dir.to_string_lossy().into_owned(),
    ];
    if dev {
        args.push("--dev".to_string());
    }
    let mut line = command_line(&core_exe.to_string_lossy(), &args)?;
    let info = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut create = |flags| {
        let mut process = PROCESS_INFORMATION::default();
        // SAFETY: the command line is mutable and NUL-terminated, `info` is initialized, and
        // the null pointers ask for the helper's environment and folder.
        check(unsafe {
            CreateProcessW(
                ptr::null(),
                line.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                0,
                flags,
                ptr::null(),
                ptr::null(),
                &info,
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
    // SAFETY: CreateProcessW succeeded, so both handles are open and ours to close.
    drop(unsafe {
        (
            OwnedHandle::from_raw_handle(process.hProcess),
            OwnedHandle::from_raw_handle(process.hThread),
        )
    });
    Ok(process.dwProcessId)
}
