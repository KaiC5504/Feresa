//! Reading the load from Windows.

use std::collections::HashMap;
use std::io;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use feresa_protocol::ThreadId;
use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives,
};
use windows_sys::Win32::System::SystemInformation::{
    GetSystemTimeAsFileTime, GlobalMemoryStatusEx, MEMORYSTATUSEX,
};
use windows_sys::Win32::System::Threading::GetSystemTimes;
use windows_sys::Win32::System::WindowsProgramming::DRIVE_FIXED;

use super::tree::{Tree, ticks};
use super::{LoadSource, Sample, Space, Use};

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

/// The CPU time of every process under a chat's agent, by its id and when it started.
struct Seen {
    at: Times,
    clock: u64,
    cpu: HashMap<(u32, u64), u64>,
}

/// What a chat's agent started, and the memory that holds.
struct Held {
    chat: ThreadId,
    processes: Vec<(u32, u64)>,
    ram: u64,
}

#[derive(Default)]
pub struct SystemLoad {
    last: Mutex<Option<Times>>,
    seen: Mutex<Option<Seen>>,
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

    fn uses(&self, agents: &[(ThreadId, Option<u32>)]) -> io::Result<HashMap<ThreadId, Use>> {
        let mut last = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        let before = match last.take() {
            Some(seen) if seen.at.at.elapsed() < STALE => seen,
            _ => {
                let (seen, _) = see(agents)?;
                std::thread::sleep(FIRST_GAP);
                seen
            }
        };
        let (now, held) = see(agents)?;
        let capacity = now.at.total.saturating_sub(before.at.total);
        let (_, ram_total) = memory()?;
        let share = |part: u64, whole: u64| (part as f32 * 100.0 / whole.max(1) as f32).min(100.0);
        // One that ran before but was not seen then belongs to a chat that has just begun to work:
        // its time so far says nothing about now.
        let used = |key: &(u32, u64)| match before.cpu.get(key) {
            Some(before) => now.cpu[key].saturating_sub(*before),
            None if key.1 >= before.clock => now.cpu[key],
            None => 0,
        };
        let uses = held
            .into_iter()
            .map(|held| {
                let used = held.processes.iter().map(used).sum();
                let cpu = share(used, capacity);
                let ram = share(held.ram, ram_total);
                (held.chat, Use { cpu, ram })
            })
            .collect();
        *last = Some(now);
        Ok(uses)
    }
}

fn see(agents: &[(ThreadId, Option<u32>)]) -> io::Result<(Seen, Vec<Held>)> {
    let mut clock = FILETIME::default();
    // SAFETY: the out pointer is live.
    unsafe { GetSystemTimeAsFileTime(&mut clock) };
    let at = system_times()?;
    let tree = Tree::read()?;
    let mut cpu = HashMap::new();
    let mut held = Vec::new();
    for (chat, agent) in agents {
        let processes = agent.map_or_else(Vec::new, |agent| tree.under(agent));
        cpu.extend(processes.iter().map(|p| ((p.id, p.started), p.cpu)));
        held.push(Held {
            chat: chat.clone(),
            ram: processes.iter().map(|process| process.memory()).sum(),
            processes: processes.iter().map(|p| (p.id, p.started)).collect(),
        });
    }
    let clock = ticks(clock);
    Ok((Seen { at, clock, cpu }, held))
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
    use super::super::tree::tests::{Agent, wait_until};
    use super::*;

    fn half_a_thread() -> f32 {
        50.0 / std::thread::available_parallelism().unwrap().get() as f32
    }

    #[test]
    fn a_busy_chat_is_told_apart_from_a_quiet_one() {
        let busy = Agent::run("cmd /d /c \"for /l %i in (0,0,1) do @rem\"");
        let quiet = Agent::run("ping -n 30 127.0.0.1");
        let chat = |name: &str| ThreadId(name.into());
        let agents = [
            (chat("busy"), Some(busy.id())),
            (chat("quiet"), Some(quiet.id())),
            (chat("no process"), None),
        ];
        let source = SystemLoad::default();
        wait_until("the loop the busy one started shows", || {
            let uses = source.uses(&agents).unwrap();
            assert_eq!(uses[&chat("no process")], Use::default());
            let quiet = uses[&chat("quiet")];
            assert!(quiet.cpu < half_a_thread() && quiet.ram < 5.0, "{quiet:?}");
            uses[&chat("busy")].cpu > half_a_thread() && quiet.ram > 0.0
        });
    }

    #[test]
    fn what_a_chats_commands_used_before_it_was_seen_does_not_count() {
        let agent = Agent::run(
            "cmd /d /c \"(for /l %i in (1,1,300000) do @set x=1) & ping -n 30 127.0.0.1\"",
        );
        let cpu = || -> u64 {
            let tree = Tree::read().unwrap();
            tree.under(agent.id())
                .iter()
                .map(|process| process.cpu)
                .sum()
        };
        let mut last = 0;
        wait_until("its loop has run", || {
            std::thread::sleep(FIRST_GAP);
            let before = std::mem::replace(&mut last, cpu());
            last > 0 && last == before
        });
        let source = SystemLoad::default();
        source.uses(&[]).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let chat = ThreadId("late".into());
        let uses = source.uses(&[(chat.clone(), Some(agent.id()))]).unwrap();
        assert!(uses[&chat].cpu < half_a_thread(), "{uses:?}");
    }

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
