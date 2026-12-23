//! A chat a phone has open: its items as they stand, and the rows the phone was last sent.

use feresa_phone_protocol::{About, ChatPage, Event, MAX_FRAME, Mark, Row, RowBody};
use feresa_protocol::{
    IssueDraft, Item, Project, ProjectId, Session, Thread, ThreadEvent, ThreadEventData,
    ThreadSnapshot, ThreadState, TodoEntry,
};

use super::about;
use super::pages::Opened;
use super::rows::{self, Place};

const PAGE_BYTES: usize = MAX_FRAME / 2;

pub(super) struct Chat {
    pub thread: Thread,
    pub place: Place,
    pub project_id: ProjectId,
    /// Being marked read.
    pub reading: bool,
    /// It turned unread again meanwhile.
    pub read_again: bool,
    /// The phone has yet to hear of something.
    pub changed: bool,
    state: ThreadState,
    first_item: u32,
    /// The last row of the older ones the phone has fetched since, which stays above these.
    above: Option<String>,
    sent: Vec<Row>,
    told: (String, Mark),
    /// The session's chats, this one included.
    chats: Vec<Thread>,
    /// The latest list of steps, which may be older than the items here.
    plan: Vec<TodoEntry>,
    told_about: About,
}

/// An event was missed, so what the phone sees can no longer be kept right.
pub(super) struct Missed;

pub(super) fn place_of(thread: &Thread, session: &Session, project: Option<&Project>) -> Place {
    Place {
        session_id: session.id.0.clone(),
        thread_id: thread.id.0.clone(),
        session_title: session.title.clone(),
        project: project
            .map(|project| project.name.clone())
            .unwrap_or_default(),
        runs: session.place.clone(),
        drafts: Vec::new(),
        issue_titles: Vec::new(),
    }
}

/// A page from the last of `items`, the first of which is the chat's item `first_item`, and the
/// ones it holds: as many as fit one frame.
pub(super) fn page(
    thread: &Thread,
    place: &Place,
    mut first_item: u32,
    mut items: Vec<Item>,
) -> (ChatPage, Vec<Item>) {
    let mut rows = rows::rows(&items, place);
    while items.len() > 1 && serde_json::to_vec(&rows).is_ok_and(|json| json.len() > PAGE_BYTES) {
        let left_out = items.len() / 2;
        items.drain(..left_out);
        first_item += left_out as u32;
        rows = rows::rows(&items, place);
    }
    let page = ChatPage {
        thread_id: place.thread_id.clone(),
        session_id: place.session_id.clone(),
        title: thread.title.clone(),
        project: place.project.clone(),
        mark: rows::mark(thread, &place.runs),
        first_item,
        rows,
        about: None,
    };
    (page, items)
}

impl Chat {
    pub fn new(opened: Opened) -> (Chat, ChatPage) {
        let Opened {
            snapshot,
            session,
            project,
            chats,
            plan,
            drafts,
            issue_titles,
        } = opened;
        let mut place = place_of(&snapshot.thread, &session, project.as_ref());
        place.drafts = drafts;
        place.issue_titles = issue_titles;
        let ThreadSnapshot {
            thread,
            seq,
            first_index,
            items,
            meta,
            ..
        } = snapshot;
        let (mut page, items) = page(&thread, &place, first_index, items);
        let mut chat = Chat {
            state: ThreadState {
                seq,
                items,
                status: thread.status,
                meta,
            },
            first_item: page.first_item,
            above: None,
            sent: page.rows.clone(),
            told: (page.title.clone(), page.mark),
            reading: false,
            read_again: false,
            changed: false,
            project_id: session.project_id.clone(),
            thread,
            place,
            chats,
            plan,
            told_about: About::default(),
        };
        chat.told_about = chat.about();
        page.about = Some(chat.told_about.clone());
        (chat, page)
    }

    pub fn apply(&mut self, data: &ThreadEventData) -> Result<(), Missed> {
        if data.seq <= self.state.seq {
            return Ok(());
        }
        if data.seq != self.state.seq + 1 {
            return Err(Missed);
        }
        // An item from before the ones the phone was sent would otherwise join at the end.
        if let ThreadEvent::Upsert { item } = &data.event
            && self.first_item > 0
            && self
                .state
                .items
                .first()
                .is_some_and(|first| item.at_ms < first.at_ms)
            && !self.state.items.iter().any(|known| known.id == item.id)
        {
            self.state.seq = data.seq;
            return Ok(());
        }
        // Text for such an item has nowhere to go either.
        let _ = self.state.apply(data.seq, &data.event);
        Ok(())
    }

    /// Whether this changes what is said of the session's chats.
    pub fn hear_of(&mut self, chat: &Thread) -> bool {
        if chat.session_id != self.thread.session_id {
            return false;
        }
        match self.chats.iter_mut().find(|known| known.id == chat.id) {
            Some(known) => *known = chat.clone(),
            None => self.chats.push(chat.clone()),
        }
        true
    }

    /// Whether the chat shows this draft, or is about to.
    pub fn hear_of_draft(&mut self, draft: IssueDraft) -> bool {
        let known = self.place.drafts.iter_mut().find(|d| d.id == draft.id);
        match known {
            Some(known) => *known = draft,
            None if draft.thread_id.as_ref() == Some(&self.thread.id) => {
                self.place.drafts.push(draft);
            }
            None => return false,
        }
        true
    }

    fn about(&self) -> About {
        let plan = about::plan_in(&self.state.items).unwrap_or(&self.plan);
        about::about(
            &self.thread,
            &self.place,
            &self.state.meta,
            plan,
            &self.chats,
        )
    }

    /// Rows older than the ones here were sent, the last of them with this id.
    pub fn older_sent(&mut self, before: u32, last: Option<&Row>) {
        if before <= self.first_item && self.above.is_none() {
            self.above = last.map(|row| row.id.clone());
        }
    }

    /// What the phone has to hear for its rows, title and mark to be these.
    pub fn changes(&mut self) -> Vec<Event> {
        let thread_id = &self.place.thread_id;
        let now = rows::rows(&self.state.items, &self.place);
        let mut events = difference(thread_id, self.above.as_deref(), &self.sent, &now);
        self.sent = now;
        let told = (
            self.thread.title.clone(),
            rows::mark(&self.thread, &self.place.runs),
        );
        if told != self.told {
            events.push(Event::ChatMark {
                thread_id: thread_id.clone(),
                title: told.0.clone(),
                mark: told.1,
            });
            self.told = told;
        }
        let about = self.about();
        if about != self.told_about {
            events.push(Event::ChatAbout {
                thread_id: thread_id.clone(),
                about: about.clone(),
            });
            self.told_about = about;
        }
        events
    }
}

fn difference(thread_id: &str, above: Option<&str>, sent: &[Row], now: &[Row]) -> Vec<Event> {
    let mut events = Vec::new();
    let mut same = 0;
    for (was, is) in sent.iter().zip(now) {
        match more_text(was, is) {
            Some("") => {}
            Some(text) => events.push(Event::Append {
                thread_id: thread_id.to_owned(),
                row_id: is.id.clone(),
                text: text.to_owned(),
            }),
            None if was == is => {}
            None => break,
        }
        same += 1;
    }
    if same < sent.len().max(now.len()) {
        let after = match same {
            0 => above,
            n => Some(now[n - 1].id.as_str()),
        };
        events.push(Event::Rows {
            thread_id: thread_id.to_owned(),
            after: after.map(str::to_owned),
            rows: now[same..].to_vec(),
        });
    }
    events
}

/// The text a reply gained when that is all that changed. Its title is its first line, which
/// the phone never shows, so a title that grew along with the text counts for nothing.
fn more_text<'a>(was: &Row, is: &'a Row) -> Option<&'a str> {
    let (
        RowBody::Reply {
            text: before,
            streaming: streamed,
        },
        RowBody::Reply { text, streaming },
    ) = (&was.body, &is.body)
    else {
        return None;
    };
    if was.id != is.id || was.at_ms != is.at_ms || streamed != streaming {
        return None;
    }
    text.strip_prefix(before.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(id: &str, text: &str, streaming: bool) -> Row {
        Row {
            id: id.into(),
            at_ms: 1,
            title: text.into(),
            body: RowBody::Reply {
                text: text.into(),
                streaming,
            },
        }
    }

    fn rows(after: Option<&str>, rows: &[Row]) -> Event {
        Event::Rows {
            thread_id: "t".into(),
            after: after.map(str::to_owned),
            rows: rows.to_vec(),
        }
    }

    #[test]
    fn a_reply_that_grew_is_told_by_what_it_gained() {
        let (a, b) = (reply("a", "Hi", false), reply("b", "On", true));
        let more = reply("b", "One tw", true);
        let sent = [a.clone(), b];
        let append = Event::Append {
            thread_id: "t".into(),
            row_id: "b".into(),
            text: "e tw".into(),
        };
        assert_eq!(difference("t", None, &sent, &sent), []);
        assert_eq!(
            difference("t", None, &sent, &[a.clone(), more.clone()]),
            std::slice::from_ref(&append)
        );
        let next = reply("c", "Next", true);
        assert_eq!(
            difference("t", None, &sent, &[a.clone(), more, next.clone()]),
            [append, rows(Some("b"), &[next])]
        );
        // Its end is a change of its own.
        let done = reply("b", "On", false);
        assert_eq!(
            difference("t", None, &sent, &[a, done.clone()]),
            [rows(Some("a"), &[done])]
        );
    }

    #[test]
    fn rows_that_left_or_changed_replace_those_after_the_last_same_one() {
        let (a, b) = (reply("a", "Hi", false), reply("b", "Bye", false));
        let sent = [a.clone(), b.clone()];
        assert_eq!(difference("t", None, &sent, &[a]), [rows(Some("a"), &[])]);
        let other = reply("a", "Oh", false);
        assert_eq!(
            difference("t", Some("older"), &sent, &[other.clone(), b.clone()]),
            [rows(Some("older"), &[other, b])]
        );
    }
}
