//! How far along a compaction looks. Claude Code reports no progress, so it is estimated as the
//! window does, `apps/desktop/src/chat/compacting.ts`.

use feresa_phone_protocol::{Compacted, Compacting};

/// Before any compaction on the PC: a fixed part, and 30 s per million tokens.
const BASE_MS: f64 = 12_000.0;
const MS_PER_TOKEN: f64 = 0.03;
/// Before any compaction on the PC, the end size is taken as 30 % of the start.
const END_RATIO: f64 = 0.3;
/// A compaction that did not shrink the context must not make the next count stand still or rise.
const MAX_END_RATIO: f64 = 0.95;
/// With no start count there is no size to go by.
const UNKNOWN_MS: f64 = 30_000.0;
/// Only Claude Code's own word that it is done fills the bar.
const CAP: f64 = 0.95;
const EASE: f64 = 2.6;

#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct CompactProgress {
    pub fraction: f64,
    /// Falling toward the estimated end size.
    pub tokens: Option<u64>,
}

#[uniffi::export]
pub fn compact_progress(compacting: Compacting, elapsed_ms: i64) -> CompactProgress {
    let measured = compacting.last.filter(|last| last.before > 0);
    let speed = measured.and_then(|last| Some(last.ms? as f64 / usual_ms(last.before)));
    let from = compacting.from_tokens;
    let expected = from.map_or(UNKNOWN_MS, usual_ms) * speed.unwrap_or(1.0);
    let elapsed = elapsed_ms.max(0) as f64;
    let fraction = 1.0 - (-EASE * elapsed / expected.clamp(3_000.0, 600_000.0)).exp();
    let fraction = fraction.min(CAP);
    let ratio = measured.map_or(END_RATIO, |last| last.after as f64 / last.before as f64);
    let gone = (1.0 - ratio.min(MAX_END_RATIO)) * fraction;
    CompactProgress {
        fraction,
        tokens: from.map(|from| (from as f64 * (1.0 - gone)) as u64),
    }
}

fn usual_ms(tokens: u64) -> f64 {
    BASE_MS + tokens as f64 * MS_PER_TOKEN
}

/// "Compacted 522k → 35k tokens · 14s"
#[uniffi::export]
pub fn compacted_words(compacted: Compacted) -> String {
    let (before, after) = (compacted.before, compacted.after);
    let took = compacted.ms.map(|ms| format!(" · {}", clock(ms)));
    format!(
        "Compacted {} → {} tokens{}",
        short_tokens(before),
        short_tokens(after),
        took.unwrap_or_default()
    )
}

/// "522k", "1.2M", or the number itself below a thousand; always rounded down.
#[uniffi::export]
pub fn short_tokens(tokens: u64) -> String {
    match tokens {
        0..1_000 => tokens.to_string(),
        1_000..1_000_000 => format!("{}k", tokens / 1_000),
        _ => format!("{}.{}M", tokens / 1_000_000, tokens / 100_000 % 10),
    }
}

/// "10s", then "1m 3s" from a minute on and "2h 5m" from an hour on.
#[uniffi::export]
pub fn clock(ms: u64) -> String {
    let seconds = ms / 1000;
    let minutes = seconds / 60;
    match (minutes / 60, minutes) {
        (0, 0) => format!("{seconds}s"),
        (0, _) => format!("{minutes}m {}s", seconds % 60),
        (hours, _) => format!("{hours}h {}m", minutes % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_sizes_are_told_as_on_the_pc() {
        let times = [0, 59_999, 63_000, 3_600_000, 7_500_000].map(clock);
        assert_eq!(times, ["0s", "59s", "1m 3s", "1h 0m", "2h 5m"]);
        let sizes = [999, 1_000, 522_999, 1_290_000].map(short_tokens);
        assert_eq!(sizes, ["999", "1k", "522k", "1.2M"]);
        let mut done = Compacted {
            before: 522_400,
            after: 35_100,
            ms: Some(14_200),
        };
        assert_eq!(compacted_words(done), "Compacted 522k → 35k tokens · 14s");
        done.ms = None;
        assert_eq!(compacted_words(done), "Compacted 522k → 35k tokens");
    }

    #[test]
    fn the_count_falls_toward_the_end_but_never_gets_there() {
        let mut compacting = Compacting {
            started_ms: 0,
            from_tokens: Some(100_000),
            last: None,
        };
        let start = compact_progress(compacting, -5);
        assert_eq!((start.fraction, start.tokens), (0.0, Some(100_000)));
        let half = compact_progress(compacting, 7_500);
        assert!((0.7..0.75).contains(&half.fraction), "{half:?}");
        let long = compact_progress(compacting, 10_000_000);
        assert_eq!((long.fraction, long.tokens), (0.95, Some(33_500)));
        // One that took twice as long as usual, and left half.
        compacting.last = Some(Compacted {
            before: 100_000,
            after: 50_000,
            ms: Some(30_000),
        });
        let slow = compact_progress(compacting, 15_000);
        assert!((slow.fraction - half.fraction).abs() < 1e-9);
        assert_eq!(
            compact_progress(compacting, 10_000_000).tokens,
            Some(52_500)
        );
        compacting.from_tokens = None;
        assert_eq!(compact_progress(compacting, 1_000).tokens, None);
    }
}
