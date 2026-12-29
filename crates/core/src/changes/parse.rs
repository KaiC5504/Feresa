use feresa_protocol::{DiffLine, FileChange, FileDiff, Hunk, LineKind};

/// How much of one file's diff is kept.
#[derive(Clone, Copy)]
pub(super) struct Limit {
    pub lines: usize,
    /// Bytes of line text.
    pub bytes: usize,
}

/// Reads `git diff` output into one `FileDiff` per file, keeping each within `limit`;
/// `added` and `removed` count every line all the same. Expects the `a/` and `b/` prefixes.
pub(super) fn parse(text: &str, limit: Limit) -> Vec<FileDiff> {
    let mut files = Vec::new();
    let mut open: Option<Open> = None;
    for line in text.lines() {
        if let Some(file) = &mut open
            && file.in_hunk()
            && file.content(line, limit)
        {
            continue;
        }
        if let Some(names) = line.strip_prefix("diff --git ") {
            files.extend(open.take().map(Open::finish));
            let (old, new) = header_names(names);
            open = Some(Open::new(old, new));
            continue;
        }
        let Some(file) = &mut open else { continue };
        if line.starts_with("new file mode") {
            file.diff.change = FileChange::Added;
        } else if line.starts_with("deleted file mode") {
            file.diff.change = FileChange::Deleted;
        } else if let Some(name) = line.strip_prefix("rename from ") {
            file.diff.change = FileChange::Renamed;
            file.old = Some(unquote(name));
        } else if let Some(name) = line.strip_prefix("rename to ") {
            file.new = Some(unquote(name));
        } else if let Some(name) = line.strip_prefix("--- ") {
            if let Some(name) = side_name(name, "a/") {
                file.old = Some(name);
            }
        } else if let Some(name) = line.strip_prefix("+++ ") {
            if let Some(name) = side_name(name, "b/") {
                file.new = Some(name);
            }
        } else if let Some(header) = line.strip_prefix("@@ ") {
            file.start_hunk(header, limit);
        }
    }
    files.extend(open.map(Open::finish));
    files
}

pub(super) fn empty(change: FileChange) -> FileDiff {
    FileDiff {
        path: String::new(),
        old_path: None,
        change,
        added: 0,
        removed: 0,
        hunks: Vec::new(),
        truncated: false,
    }
}

struct Open {
    diff: FileDiff,
    old: Option<String>,
    new: Option<String>,
    kept: usize,
    kept_bytes: usize,
    old_left: u32,
    new_left: u32,
}

impl Open {
    fn new(old: Option<String>, new: Option<String>) -> Self {
        Open {
            diff: empty(FileChange::Modified),
            old,
            new,
            kept: 0,
            kept_bytes: 0,
            old_left: 0,
            new_left: 0,
        }
    }

    fn in_hunk(&self) -> bool {
        self.old_left > 0 || self.new_left > 0
    }

    fn start_hunk(&mut self, header: &str, limit: Limit) {
        let Some((old_start, old_lines, new_start, new_lines)) = hunk_header(header) else {
            return;
        };
        self.old_left = old_lines;
        self.new_left = new_lines;
        if self.diff.truncated || self.kept >= limit.lines {
            self.diff.truncated = true;
            return;
        }
        self.diff.hunks.push(Hunk {
            old_start,
            old_lines,
            new_start,
            new_lines,
            lines: Vec::new(),
        });
    }

    /// Takes one line of the hunk in progress; `false` when the line is not hunk content.
    fn content(&mut self, line: &str, limit: Limit) -> bool {
        let (kind, text) = match line.as_bytes().first() {
            Some(b'+') => (LineKind::Add, &line[1..]),
            Some(b'-') => (LineKind::Del, &line[1..]),
            Some(b' ') => (LineKind::Context, &line[1..]),
            // `diff.suppressBlankEmpty` writes an empty context line without its space.
            None => (LineKind::Context, ""),
            Some(b'\\') => return true,
            Some(_) => {
                self.old_left = 0;
                self.new_left = 0;
                return false;
            }
        };
        match kind {
            LineKind::Add => {
                self.diff.added += 1;
                self.new_left = self.new_left.saturating_sub(1);
            }
            LineKind::Del => {
                self.diff.removed += 1;
                self.old_left = self.old_left.saturating_sub(1);
            }
            LineKind::Context => {
                self.old_left = self.old_left.saturating_sub(1);
                self.new_left = self.new_left.saturating_sub(1);
            }
        }
        if self.diff.truncated
            || self.kept >= limit.lines
            || self.kept_bytes + text.len() > limit.bytes
        {
            self.diff.truncated = true;
        } else if let Some(hunk) = self.diff.hunks.last_mut() {
            hunk.lines.push(DiffLine {
                kind,
                text: text.to_owned(),
            });
            self.kept += 1;
            self.kept_bytes += text.len();
        }
        true
    }

    fn finish(self) -> FileDiff {
        let Open {
            mut diff, old, new, ..
        } = self;
        diff.path = match diff.change {
            FileChange::Deleted => old.clone().or(new),
            _ => new.or(old.clone()),
        }
        .unwrap_or_default();
        if diff.change == FileChange::Renamed {
            diff.old_path = old;
        }
        diff
    }
}

/// The two names after `diff --git`. Unquoted names are split where both halves agree, which
/// holds for every file that is not renamed; a rename names its paths again further down.
fn header_names(names: &str) -> (Option<String>, Option<String>) {
    if names.starts_with('"') {
        let (old, rest) = quoted(names);
        let rest = rest.trim_start();
        let new = if rest.starts_with('"') {
            quoted(rest).0
        } else {
            rest.to_owned()
        };
        return (
            old.strip_prefix("a/").map(str::to_owned),
            new.strip_prefix("b/").map(str::to_owned),
        );
    }
    let splits: Vec<usize> = names.match_indices(" b/").map(|(i, _)| i).collect();
    let split = splits
        .iter()
        .copied()
        .find(|&i| names.get(2..i) == names.get(i + 3..))
        .or(splits.first().copied());
    match split {
        Some(i) if names.starts_with("a/") => (
            Some(names[2..i].to_owned()),
            Some(names[i + 3..].to_owned()),
        ),
        _ => (None, None),
    }
}

/// The name on a `---` or `+++` line, `None` for `/dev/null`. Git ends a name holding a space
/// with a tab there.
fn side_name(name: &str, prefix: &str) -> Option<String> {
    let name = name.strip_suffix('\t').unwrap_or(name);
    if name == "/dev/null" {
        return None;
    }
    unquote(name).strip_prefix(prefix).map(str::to_owned)
}

fn hunk_header(header: &str) -> Option<(u32, u32, u32, u32)> {
    let mut parts = header.split(' ');
    let old = parts.next()?.strip_prefix('-')?;
    let new = parts.next()?.strip_prefix('+')?;
    let range = |range: &str| -> Option<(u32, u32)> {
        match range.split_once(',') {
            Some((start, lines)) => Some((start.parse().ok()?, lines.parse().ok()?)),
            None => Some((range.parse().ok()?, 1)),
        }
    };
    let (old_start, old_lines) = range(old)?;
    let (new_start, new_lines) = range(new)?;
    Some((old_start, old_lines, new_start, new_lines))
}

fn unquote(name: &str) -> String {
    if name.starts_with('"') {
        quoted(name).0
    } else {
        name.to_owned()
    }
}

/// Reads a name git wrote in C-style quotes, returning it and the text after the closing quote.
fn quoted(text: &str) -> (String, &str) {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 1;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => return (String::from_utf8_lossy(&out).into_owned(), &text[i + 1..]),
            b'\\' if i + 1 < bytes.len() => {
                let escaped = bytes[i + 1];
                i += 2;
                let byte = match escaped {
                    b'a' => 0x07,
                    b'b' => 0x08,
                    b't' => b'\t',
                    b'n' => b'\n',
                    b'v' => 0x0b,
                    b'f' => 0x0c,
                    b'r' => b'\r',
                    b'0'..=b'7' => {
                        let mut value = u32::from(escaped - b'0');
                        for _ in 0..2 {
                            if let Some(digit @ b'0'..=b'7') = bytes.get(i) {
                                value = value * 8 + u32::from(digit - b'0');
                                i += 1;
                            }
                        }
                        value as u8
                    }
                    other => other,
                };
                out.push(byte);
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    (String::from_utf8_lossy(&out).into_owned(), "")
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Limit = Limit {
        lines: 5000,
        bytes: 1 << 20,
    };

    fn lines(diff: &FileDiff) -> Vec<(LineKind, &str)> {
        diff.hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .map(|line| (line.kind, line.text.as_str()))
            .collect()
    }

    fn one(text: &str) -> FileDiff {
        let mut files = parse(text, LIMIT);
        assert_eq!(files.len(), 1, "{files:?}");
        files.remove(0)
    }

    #[test]
    fn an_added_file() {
        let diff = one("diff --git a/sp ace/f g.txt b/sp ace/f g.txt\n\
             new file mode 100644\n\
             index 0000000..45b983b\n\
             --- /dev/null\n\
             +++ b/sp ace/f g.txt\t\n\
             @@ -0,0 +1,2 @@\n\
             +hi\n\
             +there\n");
        assert_eq!(diff.path, "sp ace/f g.txt");
        assert_eq!(diff.old_path, None);
        assert_eq!(
            (diff.change, diff.added, diff.removed),
            (FileChange::Added, 2, 0)
        );
        assert_eq!(
            diff.hunks[0],
            Hunk {
                old_start: 0,
                old_lines: 0,
                new_start: 1,
                new_lines: 2,
                lines: vec![
                    DiffLine {
                        kind: LineKind::Add,
                        text: "hi".into()
                    },
                    DiffLine {
                        kind: LineKind::Add,
                        text: "there".into()
                    },
                ],
            }
        );
    }

    #[test]
    fn a_deleted_file() {
        let diff = one("diff --git a/gone.txt b/gone.txt\n\
             deleted file mode 100644\n\
             index 587be6b..0000000\n\
             --- a/gone.txt\n\
             +++ /dev/null\n\
             @@ -1 +0,0 @@\n\
             -x\n");
        assert_eq!(diff.path, "gone.txt");
        assert_eq!(
            (diff.change, diff.added, diff.removed),
            (FileChange::Deleted, 0, 1)
        );
        assert_eq!(lines(&diff), [(LineKind::Del, "x")]);
        assert_eq!((diff.hunks[0].old_start, diff.hunks[0].old_lines), (1, 1));
    }

    #[test]
    fn a_renamed_file_with_changes() {
        let diff = one("diff --git a/one.txt b/dir/two.txt\n\
             similarity index 87%\n\
             rename from one.txt\n\
             rename to dir/two.txt\n\
             index f9d9a01..71ac1b5 100644\n\
             --- a/one.txt\n\
             +++ b/dir/two.txt\n\
             @@ -5,3 +5,4 @@ d\n \
             e\n \
             f\n\
             -g\n\
             +G\n\
             +h\n");
        assert_eq!(diff.path, "dir/two.txt");
        assert_eq!(diff.old_path.as_deref(), Some("one.txt"));
        assert_eq!(
            (diff.change, diff.added, diff.removed),
            (FileChange::Renamed, 2, 1)
        );
        assert_eq!(
            lines(&diff),
            [
                (LineKind::Context, "e"),
                (LineKind::Context, "f"),
                (LineKind::Del, "g"),
                (LineKind::Add, "G"),
                (LineKind::Add, "h"),
            ]
        );
    }

    #[test]
    fn a_pure_rename_names_both_paths() {
        let diff = one("diff --git a/old name.txt b/new name.txt\n\
             similarity index 100%\n\
             rename from old name.txt\n\
             rename to new name.txt\n");
        assert_eq!(diff.path, "new name.txt");
        assert_eq!(diff.old_path.as_deref(), Some("old name.txt"));
        assert!(diff.hunks.is_empty());
    }

    #[test]
    fn a_binary_file_has_no_hunks() {
        let files = parse(
            "diff --git a/b.bin b/b.bin\n\
             index 3e3315e..9a1b2c3 100644\n\
             Binary files a/b.bin and b/b.bin differ\n\
             diff --git a/b c.bin b/b c.bin\n\
             new file mode 100644\n\
             index 0000000..3e3315e\n\
             Binary files /dev/null and b/b c.bin differ\n",
            LIMIT,
        );
        assert_eq!(files.len(), 2);
        assert_eq!(
            (files[0].path.as_str(), files[0].change),
            ("b.bin", FileChange::Modified)
        );
        assert_eq!(
            (files[1].path.as_str(), files[1].change),
            ("b c.bin", FileChange::Added)
        );
        assert!(
            files
                .iter()
                .all(|file| file.hunks.is_empty() && file.added == 0)
        );
    }

    #[test]
    fn no_newline_at_end_of_file_is_not_a_line() {
        let diff = one("diff --git a/nn.txt b/nn.txt\n\
             index 4d5de69..8e1f0a2 100644\n\
             --- a/nn.txt\n\
             +++ b/nn.txt\n\
             @@ -1 +1,2 @@\n\
             -no newline\n\
             \\ No newline at end of file\n\
             +no newline\n\
             +now\n\
             \\ No newline at end of file\n");
        assert_eq!((diff.added, diff.removed), (2, 1));
        assert_eq!(
            lines(&diff),
            [
                (LineKind::Del, "no newline"),
                (LineKind::Add, "no newline"),
                (LineKind::Add, "now"),
            ]
        );
    }

    #[test]
    fn lines_that_look_like_headers_inside_a_hunk_are_content() {
        let files = parse(
            "diff --git a/a.md b/a.md\n\
             --- a/a.md\n\
             +++ b/a.md\n\
             @@ -1,2 +1,2 @@\n\
             ---- a/x\n\
             ++++ b/x\n \
             \n\
             diff --git a/b.md b/b.md\n\
             --- a/b.md\n\
             +++ b/b.md\n\
             @@ -1 +1 @@\n\
             -1\n\
             +2\n",
            LIMIT,
        );
        assert_eq!(files.len(), 2);
        assert_eq!(
            lines(&files[0]),
            [
                (LineKind::Del, "--- a/x"),
                (LineKind::Add, "+++ b/x"),
                (LineKind::Context, ""),
            ]
        );
        assert_eq!(files[1].path, "b.md");
    }

    #[test]
    fn quoted_names_are_read() {
        let diff = one(
            "diff --git \"a/tab\\there \\303\\251.txt\" \"b/tab\\there \\303\\251.txt\"\n\
             new file mode 100644\n\
             --- /dev/null\n\
             +++ \"b/tab\\there \\303\\251.txt\"\n\
             @@ -0,0 +1 @@\n\
             +x\n",
        );
        assert_eq!(diff.path, "tab\there é.txt");
    }

    #[test]
    fn lines_past_the_limit_are_counted_but_not_kept() {
        let mut text = String::from(
            "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -0,0 +1,3 @@\n+1\n+2\n+3\n",
        );
        text.push_str("@@ -10 +11 @@\n-4\n+5\n");
        let mut files = parse(&text, Limit { lines: 2, ..LIMIT });
        let diff = files.remove(0);
        assert!(diff.truncated);
        assert_eq!((diff.added, diff.removed), (4, 1));
        assert_eq!(diff.hunks.len(), 1);
        assert_eq!(lines(&diff), [(LineKind::Add, "1"), (LineKind::Add, "2")]);
    }

    #[test]
    fn text_past_the_byte_limit_is_counted_but_not_kept() {
        let text = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -0,0 +1,3 @@\n+abc\n+defgh\n+i\n";
        let mut files = parse(
            text,
            Limit {
                lines: 10,
                bytes: 6,
            },
        );
        let diff = files.remove(0);
        assert!(diff.truncated);
        assert_eq!(diff.added, 3);
        assert_eq!(lines(&diff), [(LineKind::Add, "abc")]);
    }
}
