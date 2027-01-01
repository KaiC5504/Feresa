//! Carrying Claude Code's conversations: each chat's `<id>.jsonl` and the `<id>` folder beside
//! it, which Claude Code looks for in a folder named after the one it works in.

use std::path::{Path, PathBuf};

use anyhow::Context;
pub use feresa_agents::claude::folder_name;
use feresa_agents::claude::is_conversation_id;

use super::carried::{self, FilesUndo, Install, Limits, Replaces, is_real_folder};
use super::records::Cleared;
use super::videos::Renamed;
use crate::phone::videos::{in_json, reference};

const NAME: &str = "conversations";
const TRANSCRIPT: &str = ".jsonl";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationFiles {
    pub transcript: PathBuf,
    /// What its subagents and tools wrote, when there is any.
    pub side: Option<PathBuf>,
}

/// A conversation in whichever project folder has it: the last written one, when a session that
/// moved back left an older copy in another. Links are not followed.
pub fn find(projects_dir: &Path, id: &str) -> Option<ConversationFiles> {
    if !is_conversation_id(id) {
        return None;
    }
    let name = format!("{id}{TRANSCRIPT}");
    let transcript = std::fs::read_dir(projects_dir)
        .ok()?
        .flatten()
        .map(|project| project.path().join(&name))
        .filter_map(|file| {
            let about = file
                .symlink_metadata()
                .ok()
                .filter(|about| about.is_file())?;
            Some((about.modified().ok()?, file))
        })
        .max()?
        .1;
    let side = transcript.with_extension("");
    Some(ConversationFiles {
        side: is_real_folder(&side).then_some(side),
        transcript,
    })
}

/// Packs the conversations with these ids into a folder. One that is not there is left out: its
/// chat starts a new one. Blocks.
pub fn pack(projects_dir: &Path, ids: &[String], into: &Path) -> anyhow::Result<()> {
    let mut files = Vec::new();
    for id in ids {
        let Some(found) = find(projects_dir, id) else {
            continue;
        };
        files.push((format!("{id}{TRANSCRIPT}"), found.transcript));
        if let Some(side) = found.side {
            files_in(&side, id, &mut files)?;
        }
    }
    let left_out = carried::pack(&files, None, &Limits::NONE, into, NAME)?.left_out;
    anyhow::ensure!(
        left_out.is_empty(),
        "part of a conversation cannot be sent: {}",
        left_out.join(", ")
    );
    Ok(())
}

/// Every file below a folder, links aside, with its path under `name`.
pub(super) fn files_in(
    folder: &Path,
    name: &str,
    into: &mut Vec<(String, PathBuf)>,
) -> anyhow::Result<()> {
    let entries =
        std::fs::read_dir(folder).with_context(|| format!("reading {}", folder.display()))?;
    for entry in entries {
        let entry = entry?;
        let kind = entry.file_type()?;
        let own = entry.file_name();
        let own = own.to_str().context("a file's name is not valid text")?;
        let name = format!("{name}/{own}");
        if kind.is_dir() {
            files_in(&entry.path(), &name, into)?;
        } else if kind.is_file() {
            into.push((name, entry.path()));
        }
    }
    Ok(())
}

/// The ids of the packed conversations.
pub fn packed(from: &Path) -> anyhow::Result<Vec<String>> {
    Ok(carried::packed(from, NAME)?
        .iter()
        .filter_map(|path| path.strip_suffix(TRANSCRIPT))
        .filter(|id| is_conversation_id(id))
        .map(str::to_owned)
        .collect())
}

/// Puts packed conversations where Claude Code looks for them when it works in `cwd`. Only those
/// of the records' chats may land, and what they replace is kept under `aside`. `record` gets
/// the way back before the first change. Blocks.
///
/// Claude Code can write to a conversation it only opens, so after starting it to prove that
/// they resume, take `FilesUndo::as_they_are_now` as the way back.
pub fn install(
    from: &Path,
    projects_dir: &Path,
    cwd: &Path,
    records: &Cleared,
    aside: &Path,
    record: impl FnOnce(&FilesUndo) -> anyhow::Result<()>,
) -> anyhow::Result<FilesUndo> {
    let install = Install {
        from,
        name: NAME,
        root: projects_dir,
        under: &folder_name(cwd),
        aside,
        replaces: Replaces::Anything,
        keeps_unless_continued: true,
    };
    let belongs = |path: &str, _| {
        let id = match path.split_once('/') {
            Some((id, _)) => Some(id),
            None => path.strip_suffix(TRANSCRIPT),
        };
        let mut chats = records.threads.iter();
        anyhow::ensure!(
            id.is_some() && chats.any(|record| record.thread.agent_session_id.as_deref() == id),
            "{path:?} does not belong to this session"
        );
        Ok(())
    };
    carried::install(&install, belongs, record)
}

/// Has the conversations of these chats, which work in `cwd`, name videos as the chats now do, so
/// that the agent finds them and a rewind finds the message. What the agent said itself stays as
/// it was: its thinking is signed. Blocks.
pub fn rename(
    projects_dir: &Path,
    cwd: &Path,
    records: &Cleared,
    renamed: &[Renamed],
) -> anyhow::Result<()> {
    let folder = projects_dir.join(folder_name(cwd));
    for record in &records.threads {
        let theirs = renamed.iter().filter(|it| it.thread == record.thread.id);
        // The references first, as the quotes around a path come and go with its spaces. The
        // path alone is what a summary of the conversation has.
        let theirs: Vec<_> = theirs
            .flat_map(|Renamed { from, to, .. }| {
                let references = (reference(from), reference(to));
                [references, (from.clone(), to.clone())]
            })
            .map(|(from, to)| Ok((in_json(&from)?, in_json(&to)?)))
            .collect::<anyhow::Result<_>>()?;
        let Some(id) = &record.thread.agent_session_id else {
            continue;
        };
        let file = folder.join(format!("{id}{TRANSCRIPT}"));
        if theirs.is_empty() || !file.is_file() {
            continue;
        }
        let text = std::fs::read_to_string(&file)
            .with_context(|| format!("reading {}", file.display()))?;
        let mut now = String::with_capacity(text.len());
        for line in text.split_inclusive('\n') {
            let names_one = theirs.iter().any(|(from, _)| line.contains(from));
            if !names_one || is_the_agents(line) {
                now.push_str(line);
                continue;
            }
            let replaced = theirs
                .iter()
                .fold(line.to_owned(), |line, (from, to)| line.replace(from, to));
            now.push_str(&replaced);
        }
        if now != text {
            std::fs::write(&file, now).with_context(|| format!("writing {}", file.display()))?;
        }
    }
    Ok(())
}

fn is_the_agents(line: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(line).is_ok_and(|line| line["type"] == "assistant")
}
