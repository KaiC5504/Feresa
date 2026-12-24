//! Claude Code's own copy of a conversation, cut off before one of the owner's messages. It only
//! ever adds lines to one, also after compacting, so what it knew before a message is what stands
//! above that message's line.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde_json::Value;

use crate::moves::conversations;

/// One of the owner's messages, as it can be found in the conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Prompt {
    /// The id it was given to the agent with, which its line then has.
    pub uuid: Option<String>,
    pub text: String,
    /// How many of the owner's messages with the same text came after it.
    pub same_after: usize,
    /// The agent never started on it, so it has no line.
    pub unheard: bool,
    /// The ids of the owner's messages after it.
    pub later: Vec<String>,
}

#[derive(Debug)]
pub(crate) enum Cut {
    /// The id of the new conversation.
    Made(String),
    /// Nothing was said before the message.
    Empty,
    /// The conversation, or the message in it, is not there.
    NotFound,
}

/// Copies the conversation up to `before`, or all of it, under a new id, to where Claude Code looks
/// for it when it works in `cwd`; without one, beside the first. Blocks.
pub(crate) fn cut(
    projects_dir: &Path,
    id: &str,
    before: Option<&Prompt>,
    cwd: Option<&Path>,
) -> anyhow::Result<Cut> {
    let Some(found) = conversations::find(projects_dir, id) else {
        return Ok(Cut::NotFound);
    };
    let text = std::fs::read_to_string(&found.transcript)
        .with_context(|| format!("reading {}", found.transcript.display()))?;
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let end = match before {
        Some(prompt) => match find(&lines, prompt) {
            Some(at) => at,
            None if prompt.unheard => {
                let mut later = prompt.later.iter();
                let next = later.find_map(|uuid| line_of(&lines, uuid));
                next.unwrap_or(lines.len())
            }
            None => return Ok(Cut::NotFound),
        },
        None => lines.len(),
    };
    let kept = &lines[..end];
    if !kept.iter().any(|line| is_said(line)) {
        return Ok(Cut::Empty);
    }
    let new = uuid::Uuid::now_v7().to_string();
    let folder = match cwd {
        Some(cwd) => projects_dir.join(conversations::folder_name(cwd)),
        None => {
            let folder = found.transcript.parent().map(PathBuf::from);
            folder.context("a conversation outside any folder")?
        }
    };
    std::fs::create_dir_all(&folder).with_context(|| format!("making {}", folder.display()))?;
    let path = folder.join(format!("{new}.jsonl"));
    // Only the fields: inside a string the quotes around it are escaped. What a message says of
    // files kept under the old id stays true, as those stay.
    let of = |field: &str, id: &str| format!("\"{field}\":\"{id}\"");
    let mut copy = kept.concat();
    for field in ["sessionId", "session_id"] {
        copy = copy.replace(&of(field, id), &of(field, &new));
    }
    if !copy.ends_with('\n') {
        copy.push('\n');
    }
    let mut file =
        std::fs::File::create_new(&path).with_context(|| format!("making {}", path.display()))?;
    file.write_all(copy.as_bytes())
        .with_context(|| format!("writing {}", path.display()))?;
    Ok(Cut::Made(new))
}

fn read(line: &str) -> Option<Value> {
    serde_json::from_str(line).ok()
}

fn is_said(line: &str) -> bool {
    read(line).is_some_and(|line| {
        matches!(line["type"].as_str(), Some("user" | "assistant")) && line["isMeta"] != true
    })
}

fn line_of(lines: &[&str], uuid: &str) -> Option<usize> {
    lines.iter().position(|line| {
        // Parsing a long conversation takes far longer than looking through it.
        line.contains(uuid)
            && read(line).is_some_and(|line| {
                line["uuid"] == uuid || line["attachment"]["source_uuid"] == uuid
            })
    })
}

fn find(lines: &[&str], prompt: &Prompt) -> Option<usize> {
    let by_id = prompt.uuid.as_ref().and_then(|uuid| line_of(lines, uuid));
    if by_id.is_some() || prompt.unheard {
        return by_id;
    }
    let same = lines.iter().enumerate().rev().filter(|(_, line)| {
        line.contains("\"user\"") && read(line).is_some_and(|line| asks(&line, &prompt.text))
    });
    same.map(|(at, _)| at).nth(prompt.same_after)
}

/// Whether the line is the owner saying `text`, alone or after a note of Feresa's.
fn asks(line: &Value, text: &str) -> bool {
    if line["type"] != "user" || line["isMeta"] == true || line["isSidechain"] == true {
        return false;
    }
    let content = &line["message"]["content"];
    let said = match content {
        Value::String(said) => said.clone(),
        Value::Array(blocks) => {
            let texts = blocks.iter().filter_map(|block| block["text"].as_str());
            texts.collect::<Vec<_>>().join("\n")
        }
        _ => return false,
    };
    let said = said.replace("\r\n", "\n");
    let text = text.replace("\r\n", "\n");
    let text = text.trim();
    if let Some(command) = text.strip_prefix('/') {
        let name = command.split_whitespace().next().unwrap_or_default();
        if said.contains(&format!("<command-name>/{name}</command-name>")) {
            return true;
        }
    }
    let said = said.trim();
    !text.is_empty() && (said == text || said.ends_with(&format!("\n\n{text}")))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const OLD: &str = "0b6f2f3e-3f1c-4c36-9a53-111111111111";

    fn conversation(dir: &Path, lines: &[Value]) {
        let folder = dir.join("C--app");
        std::fs::create_dir_all(&folder).unwrap();
        let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        std::fs::write(folder.join(format!("{OLD}.jsonl")), text).unwrap();
    }

    fn said(role: &str, uuid: &str, text: &str) -> Value {
        json!({"type": role, "uuid": uuid, "sessionId": OLD, "message": {"role": role, "content": text}})
    }

    fn prompt(uuid: Option<&str>, text: &str, same_after: usize) -> Prompt {
        Prompt {
            uuid: uuid.map(str::to_owned),
            text: text.into(),
            same_after,
            unheard: false,
            later: Vec::new(),
        }
    }

    fn made(dir: &Path, cut: Cut, folder: &str) -> Vec<Value> {
        let Cut::Made(id) = cut else {
            panic!("{cut:?}")
        };
        let text = std::fs::read_to_string(dir.join(folder).join(format!("{id}.jsonl"))).unwrap();
        assert!(
            !text.contains(&format!("\"sessionId\":\"{OLD}\"")),
            "{text}"
        );
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn lines() -> Vec<Value> {
        vec![
            json!({"type": "mode", "sessionId": OLD}),
            said("user", "u1", "Go on"),
            said("assistant", "a1", &format!("See tool-results of {OLD}")),
            said("user", "u2", "A note.\n\nGo on"),
            json!({"type": "user", "uuid": "r", "sessionId": OLD, "message": {"content": [{"type": "tool_result", "content": "Go on"}]}}),
            said("assistant", "a2", "Two"),
            said("user", "u3", "<command-name>/compact</command-name>"),
            said("assistant", "a3", "Three"),
        ]
    }

    #[test]
    fn a_conversation_ends_before_the_message_found_by_its_id() {
        let dir = tempfile::tempdir().unwrap();
        conversation(dir.path(), &lines());
        let before = cut(dir.path(), OLD, Some(&prompt(Some("u2"), "other", 0)), None).unwrap();
        let kept = made(dir.path(), before, "C--app");
        assert_eq!(kept.len(), 3);
        assert!(
            kept[2]["message"]["content"]
                .as_str()
                .unwrap()
                .ends_with(OLD)
        );
        let there = Path::new(r"C:\new place");
        let whole = cut(dir.path(), OLD, None, Some(there)).unwrap();
        assert_eq!(made(dir.path(), whole, "C--new-place").len(), 8);
        assert!(matches!(
            cut(dir.path(), OLD, Some(&prompt(Some("u1"), "", 0)), None).unwrap(),
            Cut::Empty
        ));
    }

    #[test]
    fn a_message_without_an_id_is_found_by_its_words_from_the_end() {
        let dir = tempfile::tempdir().unwrap();
        conversation(dir.path(), &lines());
        let kept = |prompt: Prompt| match cut(dir.path(), OLD, Some(&prompt), None).unwrap() {
            cut @ Cut::Made(_) => Some(made(dir.path(), cut, "C--app").len()),
            Cut::Empty => Some(0),
            Cut::NotFound => None,
        };
        assert_eq!(kept(prompt(None, "Go on", 0)), Some(3));
        assert_eq!(kept(prompt(None, "Go on", 1)), Some(0));
        assert_eq!(kept(prompt(None, "Go on", 2)), None);
        assert_eq!(kept(prompt(Some("lost"), "/compact now", 0)), Some(6));
        assert_eq!(kept(prompt(Some("lost"), "Never said", 0)), None);
        let gone = "0b6f2f3e-3f1c-4c36-9a53-222222222222";
        assert!(matches!(
            cut(dir.path(), gone, None, None).unwrap(),
            Cut::NotFound
        ));
    }

    #[test]
    fn a_message_the_agent_never_got_is_cut_at_the_next_one_it_did() {
        let dir = tempfile::tempdir().unwrap();
        conversation(dir.path(), &lines());
        let unheard = |later: &[&str]| Prompt {
            unheard: true,
            later: later.iter().map(|id| id.to_string()).collect(),
            ..prompt(Some("lost"), "Go on", 0)
        };
        let kept = |prompt: Prompt| {
            let cut = cut(dir.path(), OLD, Some(&prompt), None).unwrap();
            made(dir.path(), cut, "C--app").len()
        };
        assert_eq!(kept(unheard(&["lost too", "u3"])), 6);
        assert_eq!(kept(unheard(&[])), 8);
    }
}
