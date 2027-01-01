//! What the chats of a session that moved here are told: a line in each for the owner, and for
//! Claude what is not where its conversation says it is.

use feresa_protocol::{Item, ItemBody, ItemId, NoticeKind, ThreadId, ThreadStatus};

use super::plan::Incoming;
use super::records::{Records, ThreadRecord};
use super::send::goes_on;
use super::wire::Prepare;
use super::work::Landed;
use crate::store::{new_id, now_ms};

/// The most names Claude is given of the folders that were not sent, and of anything else.
const MOST_FOLDERS: usize = 10;
const MOST_NAMES: usize = 40;

/// Adds to the chats what they are to say, and answers the note that goes ahead of the owner's
/// next message, for each chat that has one.
pub(super) fn tell(
    records: &mut Records,
    prepare: &Prepare,
    plan: &Incoming,
    landed: &Landed,
) -> Vec<(ThreadId, String)> {
    let chats: Vec<_> = records.threads.iter().map(|it| it.thread.clone()).collect();
    let chosen = goes_on(&chats, prepare.note.thread_id.as_ref());
    let note = note(prepare, plan, landed);
    let mut line = format!("Moved here from {}.", plan.device);
    if let Some(moved) = moved_branch(prepare, landed) {
        line = format!("{line} {moved}");
    }
    if !landed.left.is_empty() {
        let left = landed.left.join(", ");
        line = format!(
            "{line} The move could not delete {left}. If Git cannot commit in the session's folder, restart Feresa."
        );
    }
    let continue_with = prepare.note.continue_with.as_deref().map(str::trim);
    let continue_with = continue_with.filter(|text| !text.is_empty());

    let mut notes = Vec::new();
    for chat in &mut records.threads {
        let is_chosen = Some(&chat.thread.id) == chosen.as_ref();
        if !chat.items.is_empty() || is_chosen {
            add(
                chat,
                ItemBody::Notice {
                    kind: NoticeKind::Info,
                    text: line.clone(),
                    compacted: None,
                },
            );
        }
        chat.thread.unread |= is_chosen;
        if is_chosen && let Some(continue_with) = continue_with {
            go_on(chat, format!("{note}\n\n{continue_with}"));
        } else if chat.thread.agent_session_id.is_some() {
            notes.push((chat.thread.id.clone(), note.clone()));
        }
    }
    notes
}

fn add(chat: &mut ThreadRecord, body: ItemBody) {
    chat.items.push(Item {
        id: ItemId(new_id()),
        turn_id: None,
        parent_id: None,
        at_ms: now_ms(),
        body,
    });
    chat.seq += 1;
}

/// Queues the message, which is sent once the chat is loaded and what was cut off has carried on.
fn go_on(chat: &mut ThreadRecord, text: String) {
    if chat.thread.status == ThreadStatus::Failed {
        // As when the owner writes to it: that starts over from what waits for Retry.
        for item in &mut chat.items {
            if let ItemBody::UserMessage {
                queued,
                held_back,
                given,
                ..
            } = &mut item.body
            {
                (*queued, *held_back, *given) = (false, false, false);
            }
        }
        chat.thread.status = ThreadStatus::Idle;
        chat.cut_off = false;
    }
    add(
        chat,
        ItemBody::UserMessage {
            text,
            images: Vec::new(),
            mentions: Vec::new(),
            attachments: Vec::new(),
            queued: true,
            held_back: true,
            given: false,
            worked: None,
        },
    );
}

fn moved_branch(prepare: &Prepare, landed: &Landed) -> Option<String> {
    let before = &prepare.work.branch;
    (landed.branch != *before)
        .then(|| format!("Its branch is now {} (it was {before}).", landed.branch))
}

/// Plain labelled lines, since a chat shows a message's text as it is.
fn note(prepare: &Prepare, plan: &Incoming, landed: &Landed) -> String {
    let sent = &prepare.note;
    let folder = dunce::simplified(&landed.folder).display().to_string();
    let mut note = format!("Moved from {} to {}", plan.device, prepare.called);
    let mut list = |label: &str, value: String| {
        let value = value.replace(['\r', '\n'], " ");
        note.push_str(&format!("\n- {label}: {value}"));
    };
    list("Folder", now_and_before(&folder, &sent.old_folder));
    if landed.branch != prepare.work.branch {
        list(
            "Branch",
            now_and_before(&landed.branch, &prepare.work.branch),
        );
    }
    if let Some(latest) = &plan.latest {
        list("Default branch", latest.clone());
    }
    if !sent.stopped.is_empty() {
        list("Stopped by the move", names(&sent.stopped, MOST_NAMES));
    }
    let left_out: Vec<_> = sent.left_out.iter().chain(&plan.stayed).cloned().collect();
    if !left_out.is_empty() {
        list("Left out", names(&left_out, MOST_NAMES));
    }
    if !sent.folders.is_empty() {
        list(
            "Not sent, make again when needed",
            names(&sent.folders, MOST_FOLDERS),
        );
    }
    note
}

fn now_and_before(now: &str, before: &str) -> String {
    match now == before {
        true => now.to_owned(),
        false => format!("{now} (was {before})"),
    }
}

fn names(all: &[String], most: usize) -> String {
    let mut named = all[..all.len().min(most)].join(", ");
    if all.len() > most {
        named.push_str(&format!(" and {} more", all.len() - most));
    }
    named
}
