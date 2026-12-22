//! Which connection fetches which bytes.

/// No part is made smaller than this by halving one.
pub const SMALLEST: u64 = 512 * 1024;

/// Bytes from `place` to `end` are still to come.
#[derive(Clone, Debug, PartialEq)]
struct Part {
    start: u64,
    place: u64,
    end: u64,
    worker: Option<u64>,
}

impl Part {
    fn left(&self) -> u64 {
        self.end - self.place
    }
}

/// The parts of a file that are not whole yet, in the file's order.
#[derive(Debug)]
pub struct Plan {
    parts: Vec<Part>,
}

impl Plan {
    pub fn even(size: u64, connections: usize) -> Plan {
        let count = (size / SMALLEST).clamp(1, connections.max(1) as u64);
        let at = |n: u64| (u128::from(size) * u128::from(n) / u128::from(count)) as u64;
        Plan::of((0..count).map(|n| (at(n), at(n + 1))))
    }

    /// From what a side file says is left; `None` when that cannot be true for the size.
    pub fn from_left(left: &[(u64, u64)], size: u64) -> Option<Plan> {
        let mut after = 0;
        for &(place, end) in left {
            if place < after || end <= place || end > size {
                return None;
            }
            after = end;
        }
        Some(Plan::of(left.iter().copied()))
    }

    fn of(left: impl Iterator<Item = (u64, u64)>) -> Plan {
        let parts = left
            .map(|(place, end)| Part {
                start: place,
                place,
                end,
                worker: None,
            })
            .collect();
        Plan { parts }
    }

    pub fn left(&self) -> Vec<(u64, u64)> {
        self.parts
            .iter()
            .filter(|part| part.left() > 0)
            .map(|part| (part.place, part.end))
            .collect()
    }

    pub fn bytes_left(&self) -> u64 {
        self.parts.iter().map(Part::left).sum()
    }

    /// Where a new worker starts: a part nobody has, or half of the part with the most left.
    pub fn take(&mut self, worker: u64) -> Option<u64> {
        let free = |part: &&mut Part| part.worker.is_none() && part.left() > 0;
        if let Some(part) = self.parts.iter_mut().find(free) {
            part.worker = Some(worker);
            return Some(part.place);
        }
        let (at, largest) = self
            .parts
            .iter_mut()
            .enumerate()
            .max_by_key(|(_, part)| part.left())?;
        let half = largest.left() / 2;
        if half < SMALLEST {
            return None;
        }
        let end = largest.end;
        largest.end -= half;
        let start = largest.end;
        let part = Part {
            start,
            place: start,
            end,
            worker: Some(worker),
        };
        self.parts.insert(at + 1, part);
        Some(start)
    }

    /// How much the worker may still read. At the end of its part it goes on into the next one if
    /// that has received nothing: its connection is already there. `None` when it has no part left.
    pub fn room(&mut self, worker: u64) -> Option<u64> {
        let at = self.at(worker)?;
        if self.parts[at].left() == 0 {
            let end = self.parts[at].end;
            let next = self.parts.get(at + 1);
            if next.is_none_or(|next| next.start != end || next.place != next.start) {
                self.parts.remove(at);
                return None;
            }
            self.parts[at].end = self.parts.remove(at + 1).end;
        }
        Some(self.parts[at].left())
    }

    pub fn wrote(&mut self, worker: u64, bytes: u64) {
        if let Some(at) = self.at(worker) {
            self.parts[at].place += bytes;
        }
    }

    pub fn release(&mut self, worker: u64) {
        if let Some(at) = self.at(worker) {
            self.parts[at].worker = None;
        }
    }

    fn at(&self, worker: u64) -> Option<usize> {
        self.parts
            .iter()
            .position(|part| part.worker == Some(worker))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1024 * 1024;

    #[test]
    fn a_finished_connection_takes_half_of_the_largest_part() {
        let mut plan = Plan::even(40 * MB, 4);
        let places: Vec<_> = (0..4).map(|worker| plan.take(worker).unwrap()).collect();
        assert_eq!(places, [0, 10 * MB, 20 * MB, 30 * MB]);
        for (worker, bytes) in [(0, 10), (1, 5), (2, 2), (3, 4)] {
            plan.wrote(worker, bytes * MB);
        }
        // The next part has received something, so the first worker is done.
        assert_eq!(plan.room(0), None);
        assert_eq!(plan.take(0), Some(26 * MB));
        assert_eq!(plan.room(2), Some(4 * MB));
        assert_eq!(plan.room(0), Some(4 * MB));
        assert_eq!(
            plan.left(),
            [
                (15 * MB, 20 * MB),
                (22 * MB, 26 * MB),
                (26 * MB, 30 * MB),
                (34 * MB, 40 * MB)
            ]
        );
        assert_eq!(plan.bytes_left(), 19 * MB);
    }

    #[test]
    fn halving_stops_at_the_smallest_part() {
        let mut plan = Plan::even(MB, 1);
        assert_eq!(plan.take(0), Some(0));
        assert_eq!(plan.take(1), Some(MB / 2));
        assert_eq!(plan.take(2), None);
        assert_eq!(Plan::even(MB, 8).left().len(), 2);
        assert_eq!(Plan::even(10, 8).left(), [(0, 10)]);
    }

    #[test]
    fn a_part_goes_on_into_a_next_one_that_received_nothing() {
        let mut plan = Plan::even(4 * MB, 4);
        for worker in 0..3 {
            plan.take(worker);
        }
        plan.wrote(0, MB);
        assert_eq!(plan.room(0), Some(MB));
        assert_eq!(plan.room(1), None, "its part is the first worker's now");
        plan.wrote(1, 100);
        plan.wrote(2, 100);
        plan.wrote(0, MB);
        assert_eq!(plan.room(0), None);
        assert_eq!(plan.left(), [(2 * MB + 100, 3 * MB), (3 * MB, 4 * MB)]);
    }

    #[test]
    fn a_released_part_is_taken_first_and_from_its_place() {
        let mut plan = Plan::even(40 * MB, 2);
        plan.take(0);
        plan.take(1);
        plan.wrote(1, 19 * MB);
        plan.release(1);
        assert_eq!(plan.take(2), Some(39 * MB));
    }

    #[test]
    fn only_a_possible_list_of_what_is_left_is_believed() {
        assert_eq!(
            Plan::from_left(&[(5, 10), (10, 20)], 20).unwrap().left(),
            [(5, 10), (10, 20)]
        );
        assert_eq!(Plan::from_left(&[], 20).unwrap().bytes_left(), 0);
        for wrong in [&[(5, 10), (9, 20)][..], &[(10, 5)], &[(5, 21)], &[(5, 5)]] {
            assert!(Plan::from_left(wrong, 20).is_none());
        }
    }
}
