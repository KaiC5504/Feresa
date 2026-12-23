//! How many connections a download has, and when the next one may be asked for.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use ureq::Agent;

/// How often in a row a server may answer with an error before it is believed.
pub const MOST_ERRORS: u32 = 3;

const SOONEST: Duration = Duration::from_millis(250);
const LATEST: Duration = Duration::from_secs(10);
/// For a server that is too busy and does not say for how long.
const BUSY: Duration = Duration::from_secs(1);

const STEADY_SAMPLES: usize = 5;
/// How far a sample may be from their mean for the speed to count as steady.
const STEADY_WITHIN: f64 = 0.2;
/// The gain in speed that more connections have to bring, as a share of the gain in connections.
const WORTH_IT: f64 = 0.8;

/// How long to wait before asking again: longer the longer it has gone wrong.
pub fn backoff(since: Instant) -> Duration {
    (since.elapsed() / 2).clamp(SOONEST, LATEST)
}

/// The connections at work and how many there may be.
pub struct Crew {
    pub workers: HashMap<u64, Agent>,
    allowed: usize,
    more: usize,
    most: usize,
    growth: Growth,
    /// The most that were open at once, which the server is known to allow.
    proven: usize,
    /// It refused one of the `proven`, as it does when it has not noticed yet that another closed.
    forgiven: bool,
    quiet_until: Instant,
    trouble_since: Option<Instant>,
    errors: u32,
}

impl Crew {
    pub fn new(start: usize, more: usize, most: usize) -> Crew {
        Crew {
            workers: HashMap::new(),
            allowed: start,
            more,
            most,
            growth: Growth::default(),
            proven: 0,
            forgiven: false,
            quiet_until: Instant::now(),
            trouble_since: None,
            errors: 0,
        }
    }

    pub fn wants_another(&self) -> bool {
        self.workers.len() < self.allowed && Instant::now() >= self.quiet_until
    }

    pub fn opened(&mut self, worker: u64, open: usize) {
        if self.workers.contains_key(&worker) {
            self.proven = self.proven.max(open);
            self.forgiven = false;
            self.trouble_since = None;
            self.errors = 0;
        }
    }

    pub fn refused(&mut self, wait: Option<Duration>) {
        self.growth.stop();
        if self.allowed > self.proven.max(1) {
            self.allowed -= 1;
        } else if !self.forgiven {
            self.forgiven = true;
        } else {
            self.allowed = self.allowed.saturating_sub(1).max(1);
            self.proven = self.allowed;
        }
        self.quiet(wait.unwrap_or(BUSY).max(SOONEST));
    }

    pub fn lost(&mut self) {
        let since = *self.trouble_since.get_or_insert_with(Instant::now);
        self.quiet(backoff(since));
    }

    /// True when the server means it.
    pub fn answered_with_error(&mut self, status: u16) -> bool {
        self.errors += 1;
        if self.workers.is_empty() && self.errors >= MOST_ERRORS && (400..500).contains(&status) {
            return true;
        }
        self.refused(Some(SOONEST));
        self.lost();
        false
    }

    /// For the whole file in place of a part; true when no part comes any more.
    pub fn sent_no_part(&mut self) -> bool {
        self.errors += 1;
        self.refused(None);
        self.workers.is_empty() && self.errors >= MOST_ERRORS
    }

    fn quiet(&mut self, time: Duration) {
        self.quiet_until = self.quiet_until.max(Instant::now() + time);
    }

    pub fn sampled(&mut self, bytes_per_second: f64, open: usize) {
        if open == self.allowed && self.growth.sample(bytes_per_second, open) {
            self.allowed = (self.allowed + self.more).min(self.most);
        }
    }
}

/// Watches the speed and says when more connections are worth trying.
#[derive(Default)]
struct Growth {
    connections: usize,
    samples: Vec<f64>,
    before: Option<(usize, f64)>,
    over: bool,
}

impl Growth {
    /// Takes one sample; true when connections should be added.
    fn sample(&mut self, speed: f64, connections: usize) -> bool {
        if self.over {
            return false;
        }
        if connections != self.connections {
            // Part of this sample is from before the change.
            self.connections = connections;
            self.samples.clear();
            return false;
        }
        if self.samples.len() == STEADY_SAMPLES {
            self.samples.remove(0);
        }
        self.samples.push(speed);
        let speed = self.samples.iter().sum::<f64>() / self.samples.len() as f64;
        let steady = self
            .samples
            .iter()
            .all(|sample| (sample - speed).abs() <= speed * STEADY_WITHIN);
        if self.samples.len() < STEADY_SAMPLES || speed == 0.0 || !steady {
            return false;
        }
        if let Some((fewer, slower)) = self.before {
            let more_connections = connections as f64 / fewer as f64 - 1.0;
            let more_speed = speed / slower - 1.0;
            if more_speed < WORTH_IT * more_connections {
                self.over = true;
                return false;
            }
        }
        self.before = Some((connections, speed));
        self.samples.clear();
        true
    }

    fn stop(&mut self) {
        self.over = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_lower_the_count_to_what_the_server_allows() {
        let mut crew = Crew::new(8, 4, 32);
        crew.workers.insert(0, Agent::new_with_defaults());
        crew.opened(0, 2);
        for _ in 0..6 {
            crew.refused(None);
        }
        assert_eq!(crew.allowed, 2);
        crew.refused(None);
        assert_eq!(crew.allowed, 2, "it can have counted one that just closed");
        crew.opened(0, 2);
        crew.refused(None);
        crew.refused(None);
        assert_eq!(crew.allowed, 1);
        crew.refused(None);
        crew.refused(None);
        assert_eq!(crew.allowed, 1);
    }

    /// How many connections it ends with, given the speed that a number of them has.
    fn settles_at(speed: impl Fn(usize) -> u64) -> usize {
        let mut growth = Growth::default();
        let mut connections = 8;
        for _ in 0..100 {
            if growth.sample(speed(connections) as f64, connections) && connections < 32 {
                connections += 4;
            }
        }
        connections
    }

    #[test]
    fn more_connections_are_tried_until_they_bring_too_little() {
        assert_eq!(settles_at(|connections| connections as u64 * 1000), 32);
        assert_eq!(settles_at(|_| 8000), 12);
        assert_eq!(
            settles_at(|connections| connections.min(16) as u64 * 1000),
            20
        );
        // From 8 to 12 is half as many again: 41 % more speed is enough, 39 % is not.
        assert_eq!(
            settles_at(|connections| if connections == 8 { 1000 } else { 1410 }),
            16
        );
        assert_eq!(
            settles_at(|connections| if connections == 8 { 1000 } else { 1390 }),
            12
        );
        assert_eq!(settles_at(|_| 0), 8);
    }

    #[test]
    fn an_unsteady_speed_adds_no_connections() {
        let mut growth = Growth::default();
        for second in 0..50 {
            assert!(!growth.sample(if second % 2 == 0 { 500.0 } else { 1000.0 }, 8));
        }
    }
}
