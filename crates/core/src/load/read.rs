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
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::GetSystemTimes;
use windows_sys::Win32::System::WindowsProgramming::DRIVE_FIXED;

use super::tree::{Key, Tree, clock, ticks};
use super::{LoadSource, Sample, Space, Use, Working, at_pc};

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

/// CPU time so far.
struct Seen {
    at: Times,
    clock: u64,
    /// What each chat's job counts, by its agent.
    jobs: HashMap<Key, u64>,
    /// The processes no job counts.
    others: HashMap<Key, u64>,
}

/// What a chat runs, and the memory that holds.
struct Held {
    chat: ThreadId,
    agent: Option<Key>,
    others: Vec<Key>,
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

    fn somebody_there(&self) -> bool {
        at_pc::somebody_there()
    }

    fn uses(&self, chats: &[Working]) -> io::Result<HashMap<ThreadId, Use>> {
        let mut last = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        let before = match last.take() {
            Some(seen) if seen.at.at.elapsed() < STALE => seen,
            _ => {
                let (seen, _) = see(chats)?;
                std::thread::sleep(FIRST_GAP);
                seen
            }
        };
        let (now, held) = see(chats)?;
        let before_clock = before.clock;
        let capacity = now.at.total.saturating_sub(before.at.total);
        let (_, ram_total) = memory()?;
        let share = |part: u64, whole: u64| (part as f32 * 100.0 / whole.max(1) as f32).min(100.0);
        // One that ran before but was not seen then belongs to a chat that has just begun to work:
        // its time so far says nothing about now.
        let since = |now: u64, before: Option<&u64>, key: &Key| match before {
            Some(before) => now.saturating_sub(*before),
            None if key.1 >= before_clock => now,
            None => 0,
        };
        let uses = held
            .into_iter()
            .map(|held| {
                let job = held.agent.and_then(|agent| {
                    let total = *now.jobs.get(&agent)?;
                    Some(since(total, before.jobs.get(&agent), &agent))
                });
                let others = held.others.iter();
                let others: u64 = others
                    .map(|key| since(now.others[key], before.others.get(key), key))
                    .sum();
                let cpu = share(job.unwrap_or(0) + others, capacity);
                let ram = share(held.ram, ram_total);
                (held.chat, Use { cpu, ram })
            })
            .collect();
        *last = Some(now);
        Ok(uses)
    }
}

fn see(chats: &[Working]) -> io::Result<(Seen, Vec<Held>)> {
    let (clock, at) = (clock(), system_times()?);
    let tree = Tree::read()?;
    let (mut jobs, mut others) = (HashMap::new(), HashMap::new());
    let mut held = Vec::new();
    for (chat, family) in chats {
        let agent = family.as_ref().map(|family| family.agent());
        let members = family.as_ref().map_or_else(Vec::new, |f| f.members(&tree));
        if let Some(total) = family.as_ref().and_then(|family| family.cpu()) {
            jobs.extend(agent.map(|agent| (agent, total)));
        }
        let uncounted = || {
            members
                .iter()
                .filter(|(_, counted)| !counted)
                .map(|(p, _)| p)
        };
        others.extend(uncounted().map(|process| (process.key(), process.cpu)));
        held.push(Held {
            chat: chat.clone(),
            agent,
            others: uncounted().map(|process| process.key()).collect(),
            ram: members.iter().map(|(process, _)| process.memory()).sum(),
        });
    }
    let seen = Seen {
        at,
        clock,
        jobs,
        others,
    };
    Ok((seen, held))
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

/// Time so far of all the PC's threads together, idle or not, as a process's CPU time is given.
pub(crate) fn cpu_time() -> Option<u64> {
    system_times().ok().map(|times| times.total)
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
    use std::sync::Arc;

    use windows_sys::Win32::System::Threading::IDLE_PRIORITY_CLASS;

    use super::super::Family;
    use super::super::tree::tests::{Agent, HELD, WAIT, wait_until};
    use super::*;

    fn half_a_thread() -> f32 {
        50.0 / std::thread::available_parallelism().unwrap().get() as f32
    }

    fn family(agent: &Agent) -> Option<Arc<Family>> {
        Family::of(agent.id()).map(Arc::new)
    }

    #[test]
    fn a_busy_chat_is_told_apart_from_a_quiet_one() {
        let busy = Agent::run("cmd /d /c \"for /l %i in (0,0,1) do @rem\"");
        // Starting a program takes CPU time too, on a busy machine well into the first readings.
        let quiet = Agent::run(&format!("(for /l %i in (1,1,300000) do @set x=1) & {WAIT}"));
        let chat = |name: &str| ThreadId(name.into());
        let chats = [
            (chat("busy"), family(&busy)),
            (chat("quiet"), family(&quiet)),
            (chat("no process"), None),
        ];
        let source = SystemLoad::default();
        wait_until("one reading shows only the busy one busy", || {
            let uses = source.uses(&chats).unwrap();
            assert_eq!(uses[&chat("no process")], Use::default());
            let quiet = uses[&chat("quiet")];
            assert!(quiet.ram < 5.0, "{quiet:?}");
            let is_quiet = quiet.cpu < half_a_thread() && quiet.ram > 0.0;
            // On a busy machine the loop gets only a part of a thread.
            let busy = uses[&chat("busy")];
            is_quiet && busy.cpu > half_a_thread() / 5.0 && busy.cpu > quiet.cpu * 5.0
        });
    }

    #[test]
    fn commands_that_end_between_two_readings_count() {
        // The last command's own priority tells it from the others.
        let mut agent = Agent::run(&format!(
            "{HELD} & cmd /d /c \"for /l %i in (1,1,150000) do @set x=1\" & start /b /wait /low {WAIT}"
        ));
        let family = family(&agent);
        let members = || {
            let tree = Tree::read().unwrap();
            family.as_ref().unwrap().members(&tree)
        };
        // With the console host.
        wait_until("the first command runs", || members().len() == 2);
        let source = SystemLoad::default();
        let chat = ThreadId("a".into());
        let chats = [(chat.clone(), family.clone())];
        source.uses(&chats).unwrap();
        agent.go_on();
        wait_until("the loop has ended", || {
            let left = members();
            left.len() == 2
                && left
                    .iter()
                    .any(|(p, _)| p.priority() == IDLE_PRIORITY_CLASS)
        });
        // On a busy machine the loop can outlast `STALE`, and the first reading would not be used.
        source.seen.lock().unwrap().as_mut().unwrap().at.at = Instant::now();
        assert!(source.uses(&chats).unwrap()[&chat].cpu > 0.0);
    }

    #[test]
    fn what_a_chats_commands_used_before_it_was_seen_does_not_count() {
        let agent = Agent::run(&format!(
            "cmd /d /c \"(for /l %i in (1,1,300000) do @set x=1) & {WAIT}\""
        ));
        let early = family(&agent);
        // The console host and the shell that looped, then what it starts after the loop.
        wait_until("its loop has run", || {
            let members = early.as_ref().unwrap().members(&Tree::read().unwrap());
            members.len() == 3
        });
        // Once with a job that counted the loop, once with one made after it.
        for family in [early, family(&agent)] {
            let source = SystemLoad::default();
            source.uses(&[]).unwrap();
            feresa_testing::pause_blocking(Duration::from_millis(20), "some time to measure over");
            let chat = ThreadId("late".into());
            let uses = source.uses(&[(chat.clone(), family)]).unwrap();
            assert!(uses[&chat].cpu < half_a_thread(), "{uses:?}");
        }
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
