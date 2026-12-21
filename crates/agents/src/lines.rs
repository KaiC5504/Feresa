//! Cutting stdout into lines when it arrives in pieces that ignore line ends, by the rules the
//! process reader has always used, so a line split across records joins as in a live read.

/// The longest stdout line delivered, not counting its terminator; a longer one is dropped.
pub const MAX_LINE: usize = 64 << 20;

#[derive(Debug)]
pub struct LineSplitter {
    max: usize,
    /// The unfinished line so far.
    pending: Vec<u8>,
    /// Inside a line already known to be over `max`, dropping it up to its end.
    skipping: bool,
}

impl Default for LineSplitter {
    fn default() -> LineSplitter {
        LineSplitter::with_max(MAX_LINE)
    }
}

impl LineSplitter {
    pub fn with_max(max: usize) -> LineSplitter {
        LineSplitter {
            max,
            pending: Vec::new(),
            skipping: false,
        }
    }

    /// The lines these bytes finish, without their `\n` or `\r\n`.
    pub fn push(&mut self, mut bytes: &[u8]) -> Vec<String> {
        // Room for a line of `max` bytes and a `\r\n` terminator.
        let limit = self.max + 2;
        let mut lines = Vec::new();
        while let Some(end) = bytes.iter().position(|&b| b == b'\n') {
            let head = &bytes[..end];
            bytes = &bytes[end + 1..];
            if std::mem::take(&mut self.skipping) || self.pending.len() + end + 1 > limit {
                self.pending.clear();
                dropped(self.max);
                continue;
            }
            let mut line = std::mem::take(&mut self.pending);
            line.extend_from_slice(head);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if line.len() > self.max {
                dropped(self.max);
                continue;
            }
            lines.push(text(line));
        }
        if !self.skipping {
            if self.pending.len() + bytes.len() >= limit {
                self.skipping = true;
                self.pending = Vec::new();
            } else {
                self.pending.extend_from_slice(bytes);
            }
        }
        lines
    }

    /// The last line, which the output ended without a terminator.
    pub fn finish(&mut self) -> Option<String> {
        let line = std::mem::take(&mut self.pending);
        if std::mem::take(&mut self.skipping) || line.len() > self.max {
            dropped(self.max);
            return None;
        }
        (!line.is_empty()).then(|| text(line))
    }
}

fn dropped(max: usize) {
    tracing::warn!(max, "dropped a stdout line over the length limit");
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::{Lines, Output};

    async fn read_whole(input: &[u8], max: usize) -> Vec<String> {
        let mut lines = Lines::new(input, max);
        let mut got = Vec::new();
        while let Output::Line(line) = lines.next().await {
            got.push(line);
        }
        got
    }

    fn split(input: &[u8], cuts: &[usize], max: usize) -> Vec<String> {
        let mut splitter = LineSplitter::with_max(max);
        let mut got = Vec::new();
        let mut from = 0;
        for &cut in cuts.iter().chain([&input.len()]) {
            got.extend(splitter.push(&input[from..cut]));
            from = cut;
        }
        got.extend(splitter.finish());
        got
    }

    /// A fixed sequence, so a failure can be run again.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }
    }

    #[tokio::test]
    async fn the_splitter_matches_the_process_reader_on_random_chunkings() {
        // Line ends, a stray `\r`, both halves of a two-byte character and a byte that is never
        // UTF-8, around lines both side of the limit.
        let alphabet: &[&[u8]] = &[b"a", b"b", b"\n", b"\r", b"\r\n", "é".as_bytes(), &[0xff]];
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        for round in 0..3000 {
            let max = 1 + rng.below(8);
            let mut input = Vec::new();
            for _ in 0..rng.below(60) {
                input.extend_from_slice(alphabet[rng.below(alphabet.len())]);
            }
            let mut cuts: Vec<usize> = (0..rng.below(12))
                .map(|_| rng.below(input.len() + 1))
                .collect();
            cuts.sort_unstable();
            let expected = read_whole(&input, max).await;
            assert_eq!(
                split(&input, &cuts, max),
                expected,
                "round {round}: {input:?} cut at {cuts:?}, max {max}"
            );
        }
    }

    #[tokio::test]
    async fn every_cut_of_the_reader_s_own_cases_gives_its_lines() {
        let input = b"abcd\nabcde\nab\r\nwxyz\r\nabcdefghijkl\r\n\nok\nabcde\r\nlast";
        let expected = read_whole(input, 4).await;
        assert_eq!(expected, ["abcd", "ab", "wxyz", "", "ok", "last"]);
        for cut in 0..=input.len() {
            assert_eq!(split(input, &[cut], 4), expected, "cut at {cut}");
        }
        // A character cut in half arrives whole.
        let word = "héllo wörld ✓\n".as_bytes();
        for cut in 0..=word.len() {
            assert_eq!(split(word, &[cut], 64), ["héllo wörld ✓"], "cut at {cut}");
        }
    }

    #[test]
    fn a_skipped_line_holds_no_memory() {
        let mut splitter = LineSplitter::with_max(4);
        for _ in 0..1000 {
            assert!(splitter.push(&[b'x'; 1000]).is_empty());
        }
        assert!(splitter.pending.len() <= 6);
        assert_eq!(splitter.push(b"\nok\n"), ["ok"]);
    }
}
