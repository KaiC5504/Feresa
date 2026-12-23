//! The fast downloader beside the browser's: neither is stopped until it is clear which is over first.

use std::time::{Duration, Instant};

use super::Fast;

/// Speeds measured over less say little.
pub const MEASURED_OVER: Duration = Duration::from_secs(1);
/// Both ask the same server and share one line, so a longer trial would cost the owner time.
const LONGEST: Duration = Duration::from_secs(5);
/// How much sooner the fast one has to be over, since the browser's bytes are thrown away for it.
const SOONER: f64 = 1.25;

pub struct Trial {
    pub fast: Box<dyn Fast>,
    begun: Instant,
    /// What the browser had by then, and its bytes a second without the other.
    had: u64,
    alone: f64,
    pub received: u64,
    /// The server turned one of its connections away.
    pub refused: bool,
}

#[derive(Debug, PartialEq)]
pub enum Verdict {
    Wait,
    Wins,
    Loses,
}

impl Trial {
    pub fn new(fast: Box<dyn Fast>, had: u64, alone: f64) -> Self {
        Self {
            fast,
            begun: Instant::now(),
            had,
            alone,
            received: 0,
            refused: false,
        }
    }

    /// `own` is what the browser has of the `total` now.
    pub fn verdict(&self, own: u64, total: u64) -> Verdict {
        let time = self.begun.elapsed();
        // The browser's own connection could be the next to be turned away, or made to wait.
        if self.refused {
            return Verdict::Loses;
        }
        if time < MEASURED_OVER {
            return Verdict::Wait;
        }
        let a_second = |bytes: u64| bytes as f64 / time.as_secs_f64();
        let (fast, beside) = (
            a_second(self.received),
            a_second(own.saturating_sub(self.had)),
        );
        let usual = self.alone.max(beside);
        let left = |received: u64| total.saturating_sub(received) as f64;
        // Both times multiplied by both speeds, either of which can be zero.
        if left(self.received) * usual * SOONER < left(own) * fast {
            Verdict::Wins
        } else if time >= LONGEST || beside < usual / 2.0 {
            Verdict::Loses
        } else {
            Verdict::Wait
        }
    }

    #[cfg(test)]
    pub fn has_run(&mut self, time: Duration) {
        self.begun = Instant::now().checked_sub(time).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Nothing;

    impl Fast for Nothing {
        fn pause(&self) {}
        fn cancel(&self) {}
        fn target(&self) -> std::path::PathBuf {
            std::path::PathBuf::new()
        }
    }

    const MB: u64 = 1_000_000;

    /// After `seconds` in which the browser went on from `had` to `own` and the fast one got to `fast`.
    fn after(seconds: u64, alone: u64, (had, own): (u64, u64), fast: u64) -> Verdict {
        let mut trial = Trial::new(Box::new(Nothing), had * MB, (alone * MB) as f64);
        trial.has_run(Duration::from_secs(seconds));
        trial.received = fast * MB;
        trial.verdict(own * MB, 100 * MB)
    }

    #[test]
    fn the_one_that_is_over_first_goes_on() {
        assert_eq!(after(0, 2, (2, 2), 50), Verdict::Wait, "too soon");
        assert_eq!(after(1, 2, (2, 4), 16), Verdict::Wins);
        assert_eq!(after(1, 2, (2, 4), 0), Verdict::Wait, "it may yet begin");
        assert_eq!(after(1, 2, (90, 92), 16), Verdict::Wait, "nearly over");
        assert_eq!(after(5, 2, (80, 90), 40), Verdict::Loses);
        assert_eq!(after(1, 2, (2, 2), 1), Verdict::Loses, "it is in the way");
        assert_eq!(after(1, 0, (0, 0), 1), Verdict::Wins, "the other is stuck");
        assert_eq!(after(5, 0, (0, 0), 0), Verdict::Loses);
    }

    #[test]
    fn a_line_they_share_stays_with_the_browser() {
        assert_eq!(after(1, 10, (10, 11), 9), Verdict::Loses);
    }

    #[test]
    fn a_server_that_turns_one_away_ends_it_at_once() {
        let mut trial = Trial::new(Box::new(Nothing), 0, 1.0);
        trial.received = 90 * MB;
        trial.refused = true;
        assert_eq!(trial.verdict(0, 100 * MB), Verdict::Loses);
    }
}
