//! Reading the load from Windows.

use std::io;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::GetSystemTimes;
use windows_sys::Win32::System::WindowsProgramming::DRIVE_FIXED;

use super::{LoadSource, Sample, Space};

/// The CPU is measured between two readings; an older one says nothing about now.
const STALE: Duration = Duration::from_secs(10);
const FIRST_GAP: Duration = Duration::from_millis(200);

#[derive(Clone, Copy)]
struct Times {
    at: Instant,
    idle: u64,
    /// Idle time included.
    total: u64,
}

#[derive(Default)]
pub struct SystemLoad {
    last: Mutex<Option<Times>>,
}

impl LoadSource for SystemLoad {
    fn read(&self, drives: bool) -> io::Result<Sample> {
        let (ram_used, ram_total) = memory()?;
        Ok(Sample {
            cpu: self.cpu()?,
            threads: std::thread::available_parallelism()?.get() as u32,
            ram_used,
            ram_total,
            drives: drives.then(fixed_drives),
        })
    }
}

impl SystemLoad {
    fn cpu(&self) -> io::Result<u8> {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let before = match *last {
            Some(times) if times.at.elapsed() < STALE => times,
            _ => {
                let times = system_times()?;
                std::thread::sleep(FIRST_GAP);
                times
            }
        };
        let now = system_times()?;
        *last = Some(now);
        let total = now.total.saturating_sub(before.total);
        let busy = total.saturating_sub(now.idle.saturating_sub(before.idle));
        Ok(super::percent(busy, total))
    }
}

fn system_times() -> io::Result<Times> {
    let [mut idle, mut kernel, mut user] = [FILETIME::default(); 3];
    // SAFETY: three out pointers to live FILETIMEs.
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let ticks =
        |time: FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    Ok(Times {
        at: Instant::now(),
        idle: ticks(idle),
        // Kernel time counts the idle time in.
        total: ticks(kernel) + ticks(user),
    })
}

/// Used and total, in bytes.
fn memory() -> io::Result<(u64, u64)> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `status` carries its own size, as the call requires.
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let total = status.ullTotalPhys;
    Ok((total.saturating_sub(status.ullAvailPhys), total))
}

/// One that gives no answer, such as a locked one, is left out.
fn fixed_drives() -> Vec<Space> {
    // SAFETY: plain call; no drives gives 0.
    let present = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|n| present & (1 << n) != 0)
        .filter_map(|n| {
            let letter = char::from(b'A' + n);
            let root: Vec<u16> = format!("{letter}:\\\0").encode_utf16().collect();
            // SAFETY: `root` ends in a null and outlives the call.
            if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
                return None;
            }
            let (mut free, mut total) = (0, 0);
            // SAFETY: `root` as above; the out pointers are live, and the last may be null.
            let ok = unsafe {
                GetDiskFreeSpaceExW(root.as_ptr(), &mut free, &mut total, std::ptr::null_mut())
            };
            (ok != 0 && total > 0).then(|| Space {
                letter: letter.into(),
                free,
                total,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_gives_a_reading_that_makes_sense() {
        let source = SystemLoad::default();
        let sample = source.read(true).unwrap();
        assert!(sample.cpu <= 100);
        assert!(sample.threads > 0);
        assert!(sample.ram_used > 0 && sample.ram_used < sample.ram_total);
        let drives = sample.drives.unwrap();
        let system = std::env::var("SystemDrive").unwrap();
        let system = drives
            .iter()
            .find(|d| system.starts_with(&d.letter))
            .expect("the system drive is a fixed one");
        assert!(system.free < system.total);
        assert!(source.read(false).unwrap().drives.is_none());
    }
}
