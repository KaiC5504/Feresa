//! When the PC counts as overloaded: past a limit for a while, and until well below it again, so
//! a load that hovers around the limit is one overload and not many.

use std::collections::BTreeSet;
use std::time::Duration;

use tokio::time::Instant;

use super::Sample;

pub(super) const HIGH: u8 = 95;
const OVER: u8 = 85;
/// Space left on a drive, in thousandths.
const LOW: u128 = 50;
const ENOUGH: u128 = 70;

/// Down to where a load that was at the limit `from` still counts as one: below it also on a small
/// PC, where one thread left free puts the limit under `OVER`.
pub(super) fn over(from: u8) -> u8 {
    OVER.min(from.saturating_sub(5))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct High {
    pub cpu: bool,
    pub ram: bool,
    /// The letters of the drives with little space left.
    pub low_drives: BTreeSet<String>,
}

#[derive(Debug, Default)]
struct Level {
    since: Option<Instant>,
    high: bool,
}

impl Level {
    fn take(&mut self, at: Instant, percent: u8, from: u8, hold: Duration) {
        if percent >= from {
            let since = *self.since.get_or_insert(at);
            self.high |= at.duration_since(since) >= hold;
        } else {
            self.since = None;
            self.high &= percent >= over(from);
        }
    }
}

#[derive(Debug)]
pub struct Limits {
    hold: Duration,
    cpu: Level,
    ram: Level,
    low_drives: BTreeSet<String>,
}

impl Limits {
    pub fn new(hold: Duration) -> Limits {
        Limits {
            hold,
            cpu: Level::default(),
            ram: Level::default(),
            low_drives: BTreeSet::new(),
        }
    }

    /// `cpu_from` is where the CPU is at its limit.
    pub fn take(&mut self, at: Instant, sample: &Sample, cpu_from: u8) {
        self.cpu.take(at, sample.cpu, cpu_from.min(HIGH), self.hold);
        self.ram.take(at, sample.ram(), HIGH, self.hold);
        let Some(drives) = &sample.drives else {
            return;
        };
        let before = std::mem::take(&mut self.low_drives);
        self.low_drives = drives
            .iter()
            .filter(|drive| {
                let limit = if before.contains(&drive.letter) {
                    ENOUGH
                } else {
                    LOW
                };
                u128::from(drive.free) * 1000 < u128::from(drive.total) * limit
            })
            .map(|drive| drive.letter.clone())
            .collect();
    }

    pub fn high(&self) -> High {
        High {
            cpu: self.cpu.high,
            ram: self.ram.high,
            low_drives: self.low_drives.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Space;
    use super::*;

    const HOLD: Duration = Duration::from_secs(30);

    fn cpu(percent: u8) -> Sample {
        Sample {
            cpu: percent,
            threads: 8,
            ram_used: 1,
            ram_total: 10,
            drives: None,
        }
    }

    /// Whether CPU is high after each `(second, percent)`.
    fn run(readings: &[(u64, u8)]) -> Vec<bool> {
        let start = Instant::now();
        let mut limits = Limits::new(HOLD);
        readings
            .iter()
            .map(|&(second, percent)| {
                limits.take(start + Duration::from_secs(second), &cpu(percent), HIGH);
                limits.high().cpu
            })
            .collect()
    }

    #[test]
    fn cpu_counts_as_high_only_after_thirty_seconds_at_the_limit() {
        assert_eq!(run(&[(0, 95), (29, 95), (30, 95)]), [false, false, true]);
    }

    #[test]
    fn one_reading_below_the_limit_starts_the_thirty_seconds_again() {
        assert_eq!(
            run(&[(0, 99), (28, 94), (30, 99), (59, 99), (60, 99)]),
            [false, false, false, false, true]
        );
    }

    #[test]
    fn high_lasts_until_well_below_the_limit() {
        assert_eq!(
            run(&[(0, 95), (30, 95), (32, 86), (34, 85), (36, 84), (38, 95)]),
            [false, true, true, true, false, false]
        );
    }

    #[test]
    fn a_low_limit_too_is_left_only_well_below_it() {
        let start = Instant::now();
        let mut limits = Limits::new(HOLD);
        let mut high = |second, percent| {
            limits.take(start + Duration::from_secs(second), &cpu(percent), 73);
            limits.high().cpu
        };
        assert!(!high(0, 73));
        assert!(high(30, 73));
        assert!(high(32, 68));
        assert!(!high(34, 67));
    }

    #[test]
    fn ram_is_judged_as_cpu_is_and_apart_from_it() {
        let start = Instant::now();
        let mut limits = Limits::new(HOLD);
        let full = Sample {
            ram_used: 96,
            ram_total: 100,
            ..cpu(10)
        };
        limits.take(start, &full, HIGH);
        limits.take(start + HOLD, &full, HIGH);
        let high = limits.high();
        assert_eq!((high.cpu, high.ram), (false, true));
    }

    #[test]
    fn a_drive_is_low_under_five_percent_and_until_above_seven() {
        let mut limits = Limits::new(HOLD);
        let mut low = |free: Option<u64>| {
            let drives = free.map(|free| {
                vec![Space {
                    letter: "D".into(),
                    free,
                    total: 1000,
                }]
            });
            let sample = Sample { drives, ..cpu(10) };
            limits.take(Instant::now(), &sample, HIGH);
            !limits.high().low_drives.is_empty()
        };
        assert!(!low(Some(50)));
        assert!(low(Some(49)));
        assert!(low(None), "drives are not read every time");
        assert!(low(Some(69)));
        assert!(!low(Some(71)));
        assert!(!low(Some(69)));
    }
}
