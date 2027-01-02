//! Requests, replies and events, each a big-endian `u32` length and that many bytes of JSON.

use std::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    About, Answer, Answered, AppInfo, ChangedFile, ChatPage, Command, Diff, FileInfo, HomeSession,
    LogLine, Look, Mark, NewSession, NotifyTrouble, OfferedFiles, OpenIssue, OtherDevice, PageAct,
    PcFolders, PushSetup, RewindCheck, Row, StartOptions, TermLine, TerminalPage, TerminalScreen,
    TerminalTab, WebPages, Worked,
};

/// The most one frame may hold.
pub const MAX_FRAME: usize = 4 << 20;

/// The first request is `Hello`. Those with nothing to say have braces all the same: without, an older
/// side could not read them once they gain a field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub enum Request {
    Hello {
        version: u32,
        app: AppInfo,
    },
    /// Answers `Home`, then `Event::Home` follows for as long as the connection lasts.
    WatchHome {},
    /// Marks the chat read, answers `Chat`, then its events follow until `CloseChat`.
    OpenChat {
        thread_id: String,
        /// How many of its last items to send.
        items: u32,
    },
    /// The rows of up to `items` items before item `before`; answers `Chat`.
    OlderRows {
        thread_id: String,
        before: u32,
        items: u32,
    },
    CloseChat {
        thread_id: String,
    },
    /// Answers `Answered` once the item has changed, and `Failure::Unavailable` when the agent has
    /// not taken the answer in time. The same `answer_id` again is the same answer: it is given
    /// once, and gets the first one's result.
    Answer {
        answer_id: String,
        thread_id: String,
        item_id: String,
        answer: Answer,
    },
    /// A part of a picture that goes along with a message sent after it on this connection, from
    /// byte `at` on; 0 starts it over. Answers `Done`.
    PicturePart {
        picture_id: String,
        at: u64,
        /// Base64.
        data: String,
    },
    /// Answers `Sent`. The same `send_id`, a UUID, again is the same message: the agent gets it once.
    Send {
        send_id: String,
        thread_id: String,
        text: String,
        #[serde(default)]
        pictures: Vec<SentPicture>,
        /// The names of those that `BringVideos` announced, and what `SentVideos` calls those of
        /// earlier messages.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        videos: Vec<String>,
    },
    /// Answers `StartOptions`.
    StartOptions {},
    /// The project's open issues that match, at most a page of them; answers `Issues`.
    Issues {
        project_id: String,
        /// Free text; may be empty.
        query: String,
    },
    /// Makes a session and sends its first message; answers `Sent` once the message is in the
    /// chat. When it fails the session it made goes again. The same `send_id`, a UUID, again is
    /// the same session.
    Start {
        send_id: String,
        session: Box<NewSession>,
        text: String,
        #[serde(default)]
        pictures: Vec<SentPicture>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        videos: Vec<String>,
    },
    /// Ends the agent's turn; answers `Done`, as those below do.
    Stop {
        thread_id: String,
    },
    /// Carries on a chat that failed.
    Retry {
        thread_id: String,
    },
    /// Gives the agent a queued message without waiting for its turn to end.
    SendNow {
        thread_id: String,
        item_id: String,
    },
    /// Has a held command read again after that failed.
    CheckHeld {
        thread_id: String,
        item_id: String,
    },
    SetModel {
        thread_id: String,
        model: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
    },
    SetMode {
        thread_id: String,
        mode: String,
    },
    /// What the chat's session changed; answers `Changes`.
    Changes {
        thread_id: String,
    },
    /// One changed file; answers `Diff`.
    Diff {
        thread_id: String,
        path: String,
    },
    /// A picture in a message of the chat, from byte `at` on; answers `Picture`.
    Picture {
        thread_id: String,
        picture_id: String,
        at: u64,
    },
    /// The icon of a project on Home, a square; answers `Picture`, whole.
    ProjectIcon {
        icon: String,
    },
    /// What taking the chat back to before one of the owner's messages would do; answers
    /// `RewindCheck`.
    RewindCheck {
        thread_id: String,
        item_id: String,
    },
    /// Takes the chat back to before that message; answers `Done`.
    Rewind {
        thread_id: String,
        item_id: String,
        /// The files go back too.
        files: bool,
        /// The `own` files the owner was told of; it fails when there is any other by then.
        #[serde(default)]
        losing: Vec<String>,
    },
    /// Answers `Done`.
    RewindUndo {
        thread_id: String,
    },
    /// What a session forked from a reply can start with; answers `ForkCheck`.
    ForkCheck {
        thread_id: String,
        item_id: String,
    },
    /// Makes a chat that goes on from a reply; answers `Forked`.
    Fork {
        thread_id: String,
        item_id: String,
        /// Into a session with a worktree of its own, not beside this chat.
        new_session: bool,
    },
    SetPush {
        push: PushSetup,
    },
    /// What the phone logged, oldest first and at most `LOG_LINES` of it; only ever sent on the
    /// PC's own network. Answers `Done` once it is kept.
    Log {
        lines: Vec<LogLine>,
    },
    /// The folders in one of the PC's, or in its Downloads; answers `Folders`.
    Folders {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    /// Announces files for a folder, or for Downloads; answers `Held`. The same `batch_id`, a
    /// UUID, again goes on with that batch, and another one lets go of it.
    BringFiles {
        batch_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder: Option<String>,
        files: Vec<FileInfo>,
    },
    /// Announces the videos of a message, which is sent once they are in place; answers `Held`.
    /// They are a batch like that of `BringFiles`, whose id is the `send_id`.
    BringVideos {
        send_id: String,
        thread_id: String,
        files: Vec<FileInfo>,
    },
    /// A part of an announced file, from byte `at` on, which is as much as the PC has of it.
    /// Answers `Done`, or `Failure::NotFound` when the batch has to be announced again.
    FilePart {
        batch_id: String,
        file: u32,
        at: u64,
        /// Base64.
        data: String,
    },
    /// Puts the files in their folder once all are whole; answers `Placed`, also when they
    /// are there already.
    PlaceFiles {
        batch_id: String,
    },
    /// The owner wants none of it any more, whichever side the files come from. Answers `Done`.
    DropFiles {
        batch_id: String,
    },
    /// Answers `Offered`, then `Event::Offered` follows for as long as the connection lasts.
    WatchFiles {},
    /// Answers `Devices`, then `Event::Devices` follows for as long as the connection lasts.
    WatchDevices {},
    /// Answers `Notify`, then `Event::Notify` follows for as long as the connection lasts.
    WatchNotify {},
    /// A part of an offered file, from byte `at` on; answers `FilePart`.
    FetchPart {
        batch_id: String,
        file: u32,
        at: u64,
    },
    /// The phone has all of what was offered, which it knew to be this many files. Answers `Done`.
    FilesFetched {
        batch_id: String,
        files: u32,
    },
    /// What the phone looks at now, in place of what it looked at before; nothing when absent.
    /// Answers `Done`, then the events of that thing follow, the first of them with all of it.
    Look {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Look>,
    },
    /// Opens a terminal in the chat's session, this large until it is shown on the PC; answers
    /// `Terminal`.
    StartTerminal {
        thread_id: String,
        cols: u16,
        rows: u16,
    },
    /// What the owner typed, keys as a terminal sends them. Taken in the order they were sent, and
    /// never sent again by itself. Answers `Done`.
    TerminalInput {
        thread_id: String,
        terminal_id: String,
        data: String,
    },
    /// Ends the terminal with all that runs in it. Answers `Done`.
    EndTerminal {
        thread_id: String,
        terminal_id: String,
    },
    /// Opens a page in the chat's session; answers `Page`.
    OpenPage {
        thread_id: String,
        url: String,
    },
    /// Taken in the order they were sent, and never sent again by itself. Answers `Done`.
    UsePage {
        thread_id: String,
        page_id: String,
        act: Box<PageAct>,
    },
    /// A part of a file for a page that asked for one, from byte `at` on; 0 starts it over. Its
    /// `file_id`, a UUID, goes into the answer once all parts are there. Answers `Done`.
    PageFilePart {
        file_id: String,
        /// For a file of a folder: the folders it lies in, from the one that is given on. All files
        /// of that one have the same `file_id`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        folders: Vec<String>,
        name: String,
        at: u64,
        /// Base64.
        data: String,
    },
    /// The picture with this number has come: the PC sends the next only then. Answers `Done`.
    PictureSeen {
        page_id: String,
        number: u64,
    },
    /// Deletes a session that is `safe_to_remove`, unless it would lose anything by now; answers
    /// `Deleted`, also when it is gone already.
    DeleteSession {
        session_id: String,
    },
    Unpair {},
}

/// A picture whose parts were sent before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentPicture {
    pub picture_id: String,
    pub media_type: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reply", content = "data", rename_all = "snake_case")]
#[expect(clippy::large_enum_variant, reason = "one is made, sent and gone")]
pub enum Reply {
    Welcome {
        version: u32,
        pc_name: String,
        core_version: String,
        #[serde(default)]
        laptop: bool,
    },
    Home {
        sessions: Vec<HomeSession>,
    },
    Chat {
        page: ChatPage,
    },
    Answered(Answered),
    /// The message is in the chat, as the item with its `send_id`.
    Sent {},
    StartOptions(StartOptions),
    Issues {
        issues: Vec<OpenIssue>,
    },
    Changes {
        files: Vec<ChangedFile>,
    },
    Diff {
        diff: Diff,
    },
    Picture {
        /// How long the whole picture is.
        size: u64,
        /// Base64.
        data: String,
    },
    RewindCheck(RewindCheck),
    ForkCheck {
        /// The new session's files can be as they were at the reply; otherwise they are as of
        /// the branch's last commit.
        files: bool,
    },
    Forked {
        thread_id: String,
    },
    Folders(PcFolders),
    Held {
        /// The whole path of the folder they go into.
        folder: String,
        /// How much of each file the PC has already.
        bytes: Vec<u64>,
    },
    Placed {
        /// How many of them are in the folder.
        placed: u32,
        /// What else the owner should know, in whole sentences.
        notes: Vec<String>,
    },
    Offered {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        files: Option<OfferedFiles>,
    },
    FilePart {
        /// Base64.
        data: String,
    },
    Devices {
        devices: Vec<OtherDevice>,
    },
    /// Why the PC cannot notify this phone now; absent when it can.
    Notify {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trouble: Option<NotifyTrouble>,
    },
    Terminal {
        terminal_id: String,
    },
    Page {
        page_id: String,
    },
    Deleted {
        /// What of it stays on the PC, in whole sentences.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    Done {},
    Failed {
        code: Failure,
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    /// The chat or item is gone.
    NotFound,
    /// This side is older than what was asked; the message says which to update.
    Unsupported,
    /// Trying again soon may work, such as while the core updates.
    Unavailable,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum Event {
    /// Sessions that changed or are new, and the ids of those that left.
    Home {
        changed: Vec<HomeSession>,
        #[serde(default)]
        removed: Vec<String>,
    },
    /// Replaces every row after `after`, or all of them.
    Rows {
        thread_id: String,
        #[serde(default)]
        after: Option<String>,
        rows: Vec<Row>,
    },
    /// More text at the end of a reply that streams.
    Append {
        thread_id: String,
        row_id: String,
        text: String,
    },
    /// How long the agent worked on the message with this row, the only thing of it that changed.
    Worked {
        thread_id: String,
        row_id: String,
        worked: Worked,
    },
    ChatMark {
        thread_id: String,
        title: String,
        mark: Mark,
    },
    ChatGone {
        thread_id: String,
    },
    /// Replaces what the chat's page said of it.
    ChatAbout {
        thread_id: String,
        about: About,
    },
    /// What the PC has for the phone now, in place of what it offered before.
    Offered {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        files: Option<OfferedFiles>,
    },
    /// Every other device that takes this phone now, in place of those told before.
    Devices {
        devices: Vec<OtherDevice>,
    },
    /// Why the PC cannot notify this phone now, in place of what it said before.
    Notify {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trouble: Option<NotifyTrouble>,
    },
    /// The session's terminals, oldest first.
    Terminals {
        thread_id: String,
        terminals: Vec<TerminalTab>,
    },
    /// All of the terminal that is looked at.
    Terminal {
        thread_id: String,
        page: TerminalPage,
    },
    /// For `TerminalPage::take_commands`.
    Commands {
        terminal_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<u64>,
        commands: Vec<Command>,
        /// The folder the shell is in from now on; absent when it is still the same.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder: Option<String>,
    },
    /// For `TerminalPage::take_lines`.
    CommandLines {
        terminal_id: String,
        number: u64,
        from: u32,
        lines: Vec<TermLine>,
    },
    TerminalScreen {
        terminal_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        screen: Option<TerminalScreen>,
    },
    WebPages {
        thread_id: String,
        pages: WebPages,
    },
    /// How the page that is looked at looks now.
    PagePicture {
        page_id: String,
        number: u64,
        /// In points.
        width: f32,
        height: f32,
        /// A JPEG, in base64.
        data: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestFrame {
    pub id: u64,
    pub request: Request,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PcFrame {
    Reply { id: u64, body: Reply },
    Event { body: Event },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadFrame(pub String);

impl fmt::Display for BadFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BadFrame {}

/// `message` with its length in front, ready to be written.
pub fn encode<T: Serialize>(message: &T) -> Result<Vec<u8>, BadFrame> {
    let mut bytes = vec![0; 4];
    serde_json::to_writer(&mut bytes, message).map_err(|err| BadFrame(err.to_string()))?;
    let length = length_of(bytes.len() - 4)?;
    bytes[..4].copy_from_slice(&length.to_be_bytes());
    Ok(bytes)
}

/// How many bytes follow the length just read.
pub fn body_length(length: [u8; 4]) -> Result<usize, BadFrame> {
    let length = u32::from_be_bytes(length) as usize;
    length_of(length).map(|_| length)
}

fn length_of(length: usize) -> Result<u32, BadFrame> {
    if length > MAX_FRAME {
        return Err(BadFrame(format!("a frame of {length} bytes is too long")));
    }
    Ok(length as u32)
}

pub fn decode<T: DeserializeOwned>(body: &[u8]) -> Result<T, BadFrame> {
    serde_json::from_slice(body).map_err(|err| BadFrame(err.to_string()))
}

/// The request's id, and the request unless this side does not know it.
pub fn decode_request(body: &[u8]) -> Result<(u64, Option<Request>), BadFrame> {
    let value: Value = decode(body)?;
    let id = value
        .get("id")
        .and_then(Value::as_u64)
        .ok_or_else(|| BadFrame("a request has no id".into()))?;
    let request = value.get("request").cloned().unwrap_or_default();
    Ok((id, serde_json::from_value(request).ok()))
}

/// What the PC sent; `None` for an event this side does not know. A reply it does not know
/// fails its request instead of leaving it to wait.
pub fn decode_pc(body: &[u8]) -> Result<Option<PcFrame>, BadFrame> {
    let value: Value = decode(body)?;
    let id = value.get("id").and_then(Value::as_u64);
    match (serde_json::from_value(value), id) {
        (Ok(frame), _) => Ok(Some(frame)),
        (Err(_), Some(id)) => Ok(Some(PcFrame::Reply {
            id,
            body: Reply::Failed {
                code: Failure::Unsupported,
                message: "Update Feresa on your iPhone.".into(),
            },
        })),
        (Err(_), None) => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{
        AskKind, HeldCheck, HeldVerdict, NoticeKind, NotifyLeave, PairCode, RowBody, StepState,
    };

    #[test]
    fn a_frame_survives_the_wire_and_a_huge_one_is_refused() {
        let frame = RequestFrame {
            id: 7,
            request: Request::WatchHome {},
        };
        let bytes = encode(&frame).unwrap();
        let length = body_length(bytes[..4].try_into().unwrap()).unwrap();
        assert_eq!(length, bytes.len() - 4);
        assert_eq!(
            decode_request(&bytes[4..]).unwrap(),
            (7, Some(Request::WatchHome {}))
        );
        assert!(body_length([0xff; 4]).is_err());
    }

    #[test]
    fn a_page_can_ask_what_this_side_does_not_know() {
        let tab = json!({ "id": "a", "ask": { "id": "1", "what": { "kind": "sound", "now": 3 } } });
        let tab: crate::PageTab = serde_json::from_value(tab).unwrap();
        assert_eq!(tab.ask.unwrap().what, crate::PageAskKind::Unknown);
    }

    #[test]
    fn an_unknown_request_keeps_its_id() {
        let body = json!({ "id": 9, "request": { "method": "play_music", "params": {} } });
        let body = serde_json::to_vec(&body).unwrap();
        assert_eq!(decode_request(&body).unwrap(), (9, None));
    }

    #[test]
    fn an_unknown_event_is_passed_over_and_an_unknown_reply_fails_its_request() {
        let event = json!({ "body": { "event": "confetti", "data": {} } });
        assert_eq!(
            decode_pc(&serde_json::to_vec(&event).unwrap()).unwrap(),
            None
        );
        let reply = json!({ "id": 3, "body": { "reply": "confetti", "data": {} } });
        let decoded = decode_pc(&serde_json::to_vec(&reply).unwrap()).unwrap();
        assert!(matches!(
            decoded,
            Some(PcFrame::Reply {
                id: 3,
                body: Reply::Failed {
                    code: Failure::Unsupported,
                    ..
                }
            })
        ));
    }

    #[test]
    fn replies_and_events_are_told_apart() {
        for frame in [
            PcFrame::Reply {
                id: 1,
                body: Reply::Done {},
            },
            PcFrame::Event {
                body: Event::ChatGone {
                    thread_id: "t".into(),
                },
            },
        ] {
            let bytes = encode(&frame).unwrap();
            assert_eq!(decode_pc(&bytes[4..]).unwrap(), Some(frame));
        }
    }

    #[test]
    fn an_unknown_row_keeps_its_title() {
        let row = json!({
            "id": "r", "at_ms": 1, "title": "Drafted an issue", "new_field": true,
            "body": { "type": "issue_draft", "number": 4 },
        });
        let row: Row = serde_json::from_value(row).unwrap();
        assert_eq!(
            (row.title.as_str(), row.body),
            ("Drafted an issue", RowBody::Unknown)
        );
    }

    #[test]
    fn a_held_command_of_another_age_is_read() {
        let read = |kind: Value| serde_json::from_value::<AskKind>(kind).unwrap();
        let plain = json!({
            "type": "permission", "title": "Run it", "detail": "ls", "command": true,
            "can_allow_for_session": false,
        });
        let AskKind::Permission { held, .. } = read(plain.clone()) else {
            panic!("it is a permission");
        };
        assert_eq!(held, None);
        // Nor does an older phone find anything new in a permission that nobody held.
        assert_eq!(serde_json::to_value(read(plain.clone())).unwrap(), plain);

        let check = |check: Value| {
            let mut kind = plain.clone();
            kind["held"] = json!({ "why": "It hides what it runs.", "check": check });
            match read(kind) {
                AskKind::Permission {
                    held: Some(held), ..
                } => held.check,
                other => panic!("not held: {other:?}"),
            }
        };
        let said = |verdict| HeldCheck::Said {
            verdict,
            why: "W".into(),
        };
        for (told, read) in [
            (json!({ "type": "reading" }), HeldCheck::Reading),
            (
                json!({ "type": "said", "verdict": "looks_fine", "why": "W" }),
                said(HeldVerdict::LooksFine),
            ),
            (
                json!({ "type": "said", "verdict": "dont_allow", "why": "W" }),
                said(HeldVerdict::DontAllow),
            ),
            (
                json!({ "type": "said", "verdict": "ask_mum", "why": "W" }),
                said(HeldVerdict::NotSure),
            ),
            (
                json!({ "type": "failed", "problem": "W" }),
                HeldCheck::Failed {
                    problem: "W".into(),
                },
            ),
            (json!({ "type": "asleep", "until": 4 }), HeldCheck::Unknown),
        ] {
            assert_eq!(check(told), read);
        }
    }

    #[test]
    fn a_card_of_another_age_is_read() {
        let read = |card: Value| serde_json::from_value::<crate::PcCard>(card).unwrap();
        let older = read(json!({ "kind": "draft_issue", "label": "Draft issue", "title": "T" }));
        assert_eq!(older.state, crate::PcCardState::Open);
        assert_eq!(older.proposal, None);
        let newer = read(json!({
            "kind": "after_all", "label": "", "title": "", "state": "paused",
            "proposal": { "new": { "command": "echo", "shell": "bash" }, "more": 1 },
        }));
        assert_eq!(newer.kind, crate::PcCardKind::Other);
        assert_eq!(newer.state, crate::PcCardState::Closed);
        assert_eq!(newer.proposal.unwrap().new.command, "echo");
    }

    #[test]
    fn rows_and_a_page_of_another_age_are_read() {
        let row = |body: Value| {
            let row = json!({ "id": "r", "at_ms": 1, "title": "", "body": body });
            serde_json::from_value::<Row>(row).unwrap().body
        };
        let you = row(json!({ "type": "you", "text": "Go" }));
        assert!(matches!(you, RowBody::You { worked: None, .. }));
        let reply = row(json!({ "type": "reply", "text": "Hi" }));
        assert!(matches!(reply, RowBody::Reply { turn: None, .. }));
        let notice = json!({ "type": "notice", "text": "", "kind": "later", "error": true });
        assert!(matches!(
            row(notice),
            RowBody::Notice {
                kind: NoticeKind::Other,
                error: true,
                compacted: None,
                ..
            }
        ));
        let steps = json!({ "type": "steps", "steps": [{ "title": "a", "state": "later" }] });
        let RowBody::Steps { steps } = row(steps) else {
            panic!("it is a run of steps");
        };
        assert_eq!((steps[0].state, steps[0].thought), (StepState::Done, false));
        let page = json!({
            "thread_id": "t", "session_id": "s", "title": "", "project": "", "mark": "idle",
            "first_item": 0, "rows": [], "about": { "can_stop": true },
        });
        let page: ChatPage = serde_json::from_value(page).unwrap();
        assert_eq!(page.read, None);
        let about = page.about.unwrap();
        assert!(about.can_stop && !about.can_rewind && about.rewound.is_none());
    }

    #[test]
    fn a_push_setup_of_another_age_is_read() {
        let read = |setup: Value| serde_json::from_value::<PushSetup>(setup).unwrap();
        let old = json!({
            "device_token": "ab", "start_token": null, "card": null, "cards_allowed": true,
            "notify": true, "sound": false, "show_card": true,
        });
        let setup = read(old.clone());
        assert_eq!((setup.leave, setup.notify), (None, true));
        // Nor does an older PC find anything new in one that says nothing of it.
        assert_eq!(serde_json::to_value(&setup).unwrap(), old);
        for (word, leave) in [
            ("allowed", NotifyLeave::Allowed),
            ("denied", NotifyLeave::Denied),
            ("not_asked", NotifyLeave::NotAsked),
            ("quietly", NotifyLeave::Unknown),
        ] {
            assert_eq!(read(json!({ "leave": word })).leave, Some(leave));
        }
    }

    #[test]
    fn a_trouble_of_a_newer_pc_is_still_one() {
        let event = |data: Value| {
            let event = json!({ "body": { "event": "notify", "data": data } });
            match decode_pc(&serde_json::to_vec(&event).unwrap()).unwrap() {
                Some(PcFrame::Event {
                    body: Event::Notify { trouble },
                }) => trouble,
                other => panic!("not read: {other:?}"),
            }
        };
        assert_eq!(event(json!({})), None);
        let no_key = event(json!({ "trouble": "no_key" }));
        assert_eq!(no_key, Some(NotifyTrouble::NoKey));
        let newer = event(json!({ "trouble": "moon_in_the_way" }));
        assert_eq!(newer, Some(NotifyTrouble::Unknown));
    }

    #[test]
    fn a_pair_code_survives_its_text() {
        let code = PairCode {
            pc: "key".into(),
            relay: Some("https://relay.example/".into()),
            addrs: vec!["192.0.2.1:4000".into()],
            secret: "one-time".into(),
        };
        assert_eq!(PairCode::parse(&code.to_text()), Ok(code));
        for other in ["", "https://example.com", "feresa:!!", "feresa:e30"] {
            assert!(PairCode::parse(other).is_err(), "{other}");
        }
    }
}
