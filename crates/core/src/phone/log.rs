//! What each phone logged, in files of JSON lines under a folder of its own. A file is named by
//! when it was begun, and the oldest go first.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use feresa_phone_protocol::{LOG_LINES, LOG_TEXT, LogLevel, LogLine, Reply};
use feresa_protocol::{PhoneLogEntry, PhoneLogLevel, PhoneLogPage, PhoneLogParams};

use super::answers::refused;
use super::{are_short, lock};
use crate::Core;
use crate::router::internal;
use crate::store::now_ms;

const FOLDER: &str = "phone-logs";
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const KEPT_MS: i64 = 30 * DAY_MS;
const KEPT_BYTES: u64 = 50 << 20;
const FILE_BYTES: u64 = 5 << 20;
/// Files a batch that comes again can have ended up in.
const RECENT_FILES: usize = 2;
const MOST_SHOWN: usize = 2000;

/// The last line kept of each run of the app, by phone. What a phone sends again starts with
/// lines that are already here.
#[derive(Default)]
pub(super) struct Logs(Mutex<HashMap<String, BTreeMap<String, u64>>>);

impl Logs {
    /// Keeps the lines that are new.
    fn keep(&self, dir: &Path, phone: &str, lines: Vec<LogLine>, now: i64) -> io::Result<()> {
        let mut known = lock(&self.0);
        let dir = dir.join(phone);
        if !known.contains_key(phone) {
            known.insert(phone.to_owned(), last_of_runs(&dir)?);
        }
        let mut last = known[phone].clone();
        let mut bytes = Vec::new();
        for line in lines {
            if last.get(&line.run).is_some_and(|seq| *seq >= line.seq) {
                continue;
            }
            serde_json::to_writer(&mut bytes, &line)?;
            bytes.push(b'\n');
            last.insert(line.run, line.seq);
        }
        if !bytes.is_empty() {
            // Some of it may have been written, which the files tell the next time.
            known.remove(phone);
            append(&dir, &bytes, now)?;
            known.insert(phone.to_owned(), last);
        }
        Ok(())
    }

    fn forget(&self, dir: &Path, phone: &str) -> io::Result<()> {
        let mut known = lock(&self.0);
        known.remove(phone);
        match fs::remove_dir_all(dir.join(phone)) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
            _ => Ok(()),
        }
    }
}

pub(super) fn is_brief(lines: &[LogLine]) -> bool {
    lines.len() <= LOG_LINES
        && lines.iter().all(|line| {
            line.text.len() <= LOG_TEXT && are_short([&line.run, &line.part, &line.version])
        })
}

/// Keeps what a phone sent, unless it was removed meanwhile.
pub(super) async fn take(core: Arc<Core>, phone: String, lines: Vec<LogLine>) -> Reply {
    let kept = tokio::task::spawn_blocking(move || {
        if core.phones.lock().paired(&phone).is_none() {
            return Ok(());
        }
        let dir = core.config.data_dir.join(FOLDER);
        core.phones.logs.keep(&dir, &phone, lines, now_ms())
    });
    match kept.await {
        Ok(Ok(())) => Reply::Done {},
        Ok(Err(err)) => refused(internal(err.into())),
        Err(err) => refused(internal(err.into())),
    }
}

pub(super) async fn forget(core: &Arc<Core>, phone: &str) -> anyhow::Result<()> {
    let (core, phone) = (core.clone(), phone.to_owned());
    let gone = move || {
        let dir = core.config.data_dir.join(FOLDER);
        core.phones.logs.forget(&dir, &phone)
    };
    Ok(tokio::task::spawn_blocking(gone).await??)
}

/// Drops what is too old, also of a phone that sends nothing any more.
pub(super) async fn clear_old(core: Arc<Core>) {
    let dir = core.config.data_dir.join(FOLDER);
    let cleared = tokio::task::spawn_blocking(move || {
        let phones = fs::read_dir(dir).into_iter().flatten().flatten();
        for phone in phones {
            if let Err(err) = prune(&phone.path(), now_ms()) {
                tracing::warn!("cannot clear a phone's old log: {err}");
            }
        }
    });
    let _ = cleared.await;
}

/// `phones` are ids and names. The newest lines that match, oldest first.
pub(crate) fn read(
    data_dir: &Path,
    phones: &[(String, String)],
    asked: &PhoneLogParams,
) -> io::Result<PhoneLogPage> {
    let most = (asked.limit as usize).clamp(1, MOST_SHOWN);
    let mut found = Vec::new();
    let mut more = false;
    for (id, name) in phones {
        let mut of_phone = 0;
        for (_, path) in files(&data_dir.join(FOLDER).join(id))?.into_iter().rev() {
            // Lines of one file can be older than ones before it only by what waited on the phone.
            if of_phone > most {
                more = true;
                break;
            }
            for line in lines_of(&path)? {
                if is_asked_for(&line, asked) {
                    of_phone += 1;
                    found.push(PhoneLogEntry {
                        phone: name.clone(),
                        at_ms: line.at_ms,
                        level: shown(line.level),
                        part: line.part,
                        version: line.version,
                        text: line.text,
                    });
                }
            }
        }
    }
    found.sort_by_key(|entry| entry.at_ms);
    more |= found.len() > most;
    let entries = found.split_off(found.len().saturating_sub(most));
    Ok(PhoneLogPage { entries, more })
}

fn is_asked_for(line: &LogLine, asked: &PhoneLogParams) -> bool {
    let lower = asked.text.as_ref().map(|text| text.to_lowercase());
    asked.since_ms.is_none_or(|since| line.at_ms >= since)
        && asked.until_ms.is_none_or(|until| line.at_ms <= until)
        && asked.level.is_none_or(|level| shown(line.level) >= level)
        && asked.part.as_ref().is_none_or(|part| *part == line.part)
        && lower.is_none_or(|text| line.text.to_lowercase().contains(&text))
}

fn shown(level: LogLevel) -> PhoneLogLevel {
    match level {
        LogLevel::Info => PhoneLogLevel::Info,
        LogLevel::Warn => PhoneLogLevel::Warn,
        LogLevel::Error => PhoneLogLevel::Error,
    }
}

fn append(dir: &Path, bytes: &[u8], now: i64) -> io::Result<()> {
    let newest = files(dir)?.pop().filter(|(begun, path)| {
        let room = fs::metadata(path).is_ok_and(|file| file.len() < FILE_BYTES);
        room && (0..DAY_MS).contains(&(now - begun))
    });
    let path = match newest {
        Some((_, path)) => path,
        None => {
            fs::create_dir_all(dir)?;
            prune(dir, now)?;
            dir.join(format!("{now}.jsonl"))
        }
    };
    let mut file = File::options()
        .create(true)
        .append(true)
        .read(true)
        .open(path)?;
    // A line the core was stopped in the middle of must not take the next one with it.
    if file.seek(SeekFrom::End(0))? > 0 {
        file.seek(SeekFrom::End(-1))?;
        let mut last = [0];
        file.read_exact(&mut last)?;
        if last != *b"\n" {
            file.write_all(b"\n")?;
        }
    }
    file.write_all(bytes)
}

fn prune(dir: &Path, now: i64) -> io::Result<()> {
    let mut files = files(dir)?;
    let size = |path: &PathBuf| fs::metadata(path).map_or(0, |file| file.len());
    let mut bytes: u64 = files.iter().map(|(_, path)| size(path)).sum();
    files.reverse();
    while let Some((begun, path)) = files.last() {
        // It goes on for up to a day after it was begun.
        let is_old = now - begun > KEPT_MS + DAY_MS;
        let is_much = files.len() > 1 && bytes > KEPT_BYTES - FILE_BYTES;
        if !is_old && !is_much {
            break;
        }
        bytes -= size(path);
        fs::remove_file(path)?;
        files.pop();
    }
    Ok(())
}

/// Oldest first, each with when it was begun.
fn files(dir: &Path) -> io::Result<Vec<(i64, PathBuf)>> {
    let found = match fs::read_dir(dir) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        found => found?,
    };
    let mut files = Vec::new();
    for file in found {
        let path = file?.path();
        let begun = path
            .file_stem()
            .and_then(|name| name.to_str()?.parse().ok());
        files.extend(begun.map(|begun| (begun, path)));
    }
    files.sort();
    Ok(files)
}

/// A line that makes no sense is passed over.
fn lines_of(path: &Path) -> io::Result<Vec<LogLine>> {
    let mut lines = Vec::new();
    for line in BufReader::new(File::open(path)?).split(b'\n') {
        lines.extend(serde_json::from_slice(&line?).ok());
    }
    Ok(lines)
}

fn last_of_runs(dir: &Path) -> io::Result<BTreeMap<String, u64>> {
    let mut last = BTreeMap::new();
    for (_, path) in files(dir)?.iter().rev().take(RECENT_FILES) {
        for line in lines_of(path)? {
            let seq = last.entry(line.run).or_insert(line.seq);
            *seq = line.seq.max(*seq);
        }
    }
    Ok(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn line(run: &str, seq: u64) -> LogLine {
        LogLine {
            run: run.into(),
            seq,
            at_ms: NOW + seq as i64,
            level: LogLevel::Info,
            part: "chat".into(),
            version: "1".into(),
            text: format!("{run} {seq}"),
        }
    }

    fn texts(dir: &Path, asked: &PhoneLogParams) -> Vec<String> {
        // `read` takes the data folder, `keep` the logs' own.
        let phones = [("p".to_owned(), "Phone".to_owned())];
        let page = read(dir, &phones, asked).unwrap();
        page.entries.into_iter().map(|entry| entry.text).collect()
    }

    fn all() -> PhoneLogParams {
        PhoneLogParams {
            limit: 100,
            ..PhoneLogParams::default()
        }
    }

    #[test]
    fn a_batch_sent_again_is_kept_once_also_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let logs_dir = dir.path().join(FOLDER);
        let batch = || vec![line("a", 1), line("a", 2), line("b", 1)];
        let logs = Logs::default();
        logs.keep(&logs_dir, "p", batch(), NOW).unwrap();
        logs.keep(&logs_dir, "p", batch(), NOW).unwrap();
        let mut longer = batch();
        longer.push(line("c", 3));
        Logs::default().keep(&logs_dir, "p", longer, NOW).unwrap();
        let mut kept = texts(dir.path(), &all());
        kept.sort();
        assert_eq!(kept, ["a 1", "a 2", "b 1", "c 3"]);
    }

    #[test]
    fn a_line_cut_off_halfway_harms_no_other() {
        let dir = tempfile::tempdir().unwrap();
        let logs_dir = dir.path().join(FOLDER);
        Logs::default()
            .keep(&logs_dir, "p", vec![line("a", 1), line("a", 2)], NOW)
            .unwrap();
        let (_, path) = files(&logs_dir.join("p")).unwrap().remove(0);
        let file = File::options().write(true).open(&path).unwrap();
        file.set_len(file.metadata().unwrap().len() - 5).unwrap();
        drop(file);
        Logs::default()
            .keep(&logs_dir, "p", vec![line("a", 2)], NOW)
            .unwrap();
        assert_eq!(texts(dir.path(), &all()), ["a 1", "a 2"]);
    }

    #[test]
    fn what_is_too_old_or_too_much_goes() {
        let dir = tempfile::tempdir().unwrap();
        let logs_dir = dir.path().join(FOLDER);
        let (old, logs) = (NOW - KEPT_MS - 4 * DAY_MS, Logs::default());
        logs.keep(&logs_dir, "p", vec![line("a", 1)], old).unwrap();
        logs.keep(&logs_dir, "p", vec![line("a", 2)], NOW - 2 * DAY_MS)
            .unwrap();
        assert_eq!(texts(dir.path(), &all()), ["a 2"]);

        let phone = logs_dir.join("p");
        for n in 1..=12 {
            let file =
                File::create(phone.join(format!("{}.jsonl", NOW - DAY_MS - 100 + n))).unwrap();
            file.set_len(FILE_BYTES).unwrap();
        }
        prune(&phone, NOW).unwrap();
        let left = files(&phone).unwrap();
        assert_eq!(left.len(), 9);
        assert_eq!(left.last().unwrap().0, NOW - DAY_MS - 100 + 12);

        prune(&phone, NOW + 2 * KEPT_MS).unwrap();
        assert!(files(&phone).unwrap().is_empty());
    }

    #[test]
    fn a_log_is_read_by_time_level_part_and_words() {
        let dir = tempfile::tempdir().unwrap();
        let mut lines: Vec<LogLine> = (1..=5).map(|n| line("a", n)).collect();
        lines[1].level = LogLevel::Warn;
        lines[2].level = LogLevel::Error;
        lines[3].part = "link".into();
        Logs::default()
            .keep(&dir.path().join(FOLDER), "p", lines, NOW)
            .unwrap();
        let ask = |asked: PhoneLogParams| {
            texts(
                dir.path(),
                &PhoneLogParams {
                    limit: 100,
                    ..asked
                },
            )
        };
        let none = PhoneLogParams::default;
        assert_eq!(
            ask(PhoneLogParams {
                level: Some(PhoneLogLevel::Warn),
                ..none()
            }),
            ["a 2", "a 3"]
        );
        assert_eq!(
            ask(PhoneLogParams {
                part: Some("link".into()),
                ..none()
            }),
            ["a 4"]
        );
        assert_eq!(
            ask(PhoneLogParams {
                text: Some("A 5".into()),
                ..none()
            }),
            ["a 5"]
        );
        let (since_ms, until_ms) = (Some(NOW + 2), Some(NOW + 3));
        assert_eq!(
            ask(PhoneLogParams {
                since_ms,
                until_ms,
                ..none()
            }),
            ["a 2", "a 3"]
        );

        let phones = [("p".to_owned(), "Phone".to_owned())];
        let page = read(dir.path(), &phones, &PhoneLogParams { limit: 2, ..none() }).unwrap();
        assert!(page.more && page.entries[0].text == "a 4" && page.entries.len() == 2);
    }

    #[test]
    fn a_forgotten_phone_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let logs = Logs::default();
        logs.forget(dir.path(), "p").unwrap();
        logs.keep(dir.path(), "p", vec![line("a", 1)], NOW).unwrap();
        assert!(dir.path().join("p").exists());
        logs.forget(dir.path(), "p").unwrap();
        assert!(!dir.path().join("p").exists());
    }
}
