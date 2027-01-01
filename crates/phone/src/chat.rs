//! One chat's page as the phone holds it, and what the PC's events do to it.

use std::collections::HashSet;

use feresa_phone_protocol::{
    AskState, ChatPage, PcCard, PcCardState, ReadMark, Row, RowBody, Worked,
};
use tokio::sync::oneshot;

use crate::{PhoneError, state::Due};

/// How many items are asked for at a time.
pub const ITEMS: u32 = 60;
/// The most asked for at once when a chat is asked for again; the PC sends no more.
const MOST_ITEMS: u32 = 200;
const SAVED_ROWS: usize = 200;

pub struct Chat {
    pub page: Option<ChatPage>,
    pub open: bool,
    pub due: Due,
    /// Those waiting for the PC to send the page.
    pub waiters: Vec<oneshot::Sender<Result<(), PhoneError>>>,
    /// The page came from the PC since the chat was opened. One from disk may lack rows that its
    /// `first_item` counts.
    live: bool,
    /// How many items the page was asked for with, earlier ones included.
    items: u32,
    /// The owner came to the chat since the last page: what they had read is asked of the PC,
    /// which counts what it sends as read from then on.
    came: bool,
    /// The owner is at the chat's end.
    pub follows: bool,
}

impl Chat {
    pub fn new(saved: Option<ChatPage>) -> Self {
        Self {
            page: saved,
            open: false,
            due: Due::Done,
            waiters: Vec::new(),
            live: false,
            items: ITEMS,
            came: true,
            follows: true,
        }
    }

    /// The owner left the chat, so what they come back to is new by what is read then.
    pub fn leave(&mut self) {
        self.came = true;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.live = false;
        self.items = ITEMS;
        self.due = Due::Done;
        self.follows = true;
        self.waiters.clear();
        self.leave();
    }

    /// How many items to ask for, so that rows already read stay on the page.
    pub fn items(&self) -> u32 {
        self.items.min(MOST_ITEMS)
    }

    /// Where the page starts; `None` while the PC has not sent it.
    pub fn first_item(&self) -> Option<u32> {
        let page = self.page.as_ref().filter(|_| self.live)?;
        Some(page.first_item)
    }

    /// The PC's last rows. Earlier ones held here go: the PC would not tell of their changes.
    pub fn take_page(&mut self, mut page: ChatPage) {
        let read = self.page.as_mut().and_then(|page| page.read.take());
        if !std::mem::take(&mut self.came) && read.is_some() {
            page.read = read;
        }
        self.live = self.open;
        self.page = Some(page);
    }

    /// Rows from before item `before`; passed over when the page starts elsewhere by now.
    pub fn take_older(&mut self, before: u32, older: ChatPage) {
        if self.first_item() != Some(before) {
            return;
        }
        let Some(page) = &mut self.page else { return };
        let mut rows = older.rows;
        // A run of steps can lie on both sides of the cut.
        rows.retain(|row| page.rows.iter().all(|have| have.id != row.id));
        rows.append(&mut page.rows);
        page.rows = rows;
        page.first_item = older.first_item;
        self.items = self.items.saturating_add(ITEMS);
    }

    /// `false` when the page has no row `after`: it is out of step and must be asked for again.
    /// With `watched`, the owner sees what comes in.
    #[must_use]
    pub fn take_rows(&mut self, after: Option<&str>, rows: Vec<Row>, watched: bool) -> bool {
        let Some(page) = &mut self.page else {
            return false;
        };
        let keep = match after {
            None => 0,
            Some(id) => match page.rows.iter().rposition(|row| row.id == id) {
                Some(at) => at + 1,
                None => return false,
            },
        };
        if let Some(read) = page.read.as_mut().filter(|_| watched) {
            let had: HashSet<&str> = said(&page.rows[keep..]).collect();
            let came = said(&rows).filter(|id| !had.contains(id));
            read.after.extend(came.map(str::to_owned));
        }
        page.rows.truncate(keep);
        page.rows.extend(rows);
        true
    }

    fn row(&mut self, id: &str) -> Option<&mut RowBody> {
        let rows = self.page.iter_mut().flat_map(|page| &mut page.rows);
        rows.rev().find(|row| row.id == id).map(|row| &mut row.body)
    }

    /// `false` when the page has no such message.
    #[must_use]
    pub fn set_worked(&mut self, row_id: &str, now: Worked) -> bool {
        match self.row(row_id) {
            Some(RowBody::You { worked, .. }) => {
                *worked = Some(now);
                true
            }
            _ => false,
        }
    }

    /// The owner writes back, so they have read what is here.
    pub fn read_all(&mut self) {
        if let Some(page) = &mut self.page
            && let Some(read) = &mut page.read
        {
            let last = page.rows.iter().map(|row| row.at_ms).max();
            *read = ReadMark {
                to_ms: read.to_ms.max(last.unwrap_or_default()),
                after: Vec::new(),
            };
        }
    }

    /// `false` when the page has no such reply.
    #[must_use]
    pub fn append(&mut self, row_id: &str, more: &str) -> bool {
        match self.row(row_id) {
            Some(RowBody::Reply { text, .. }) => {
                text.push_str(more);
                true
            }
            _ => false,
        }
    }

    pub fn ask_state(&self, item_id: &str) -> Option<AskState> {
        let rows = self.page.iter().flat_map(|page| &page.rows);
        rows.rev().find_map(|row| match &row.body {
            RowBody::Ask { ask } if ask.item_id == item_id => Some(ask.state),
            RowBody::Card { card } if row.id == item_id && card.proposal.is_some() => {
                Some(match card.state {
                    PcCardState::Open => AskState::Pending,
                    PcCardState::Done => AskState::Allowed,
                    PcCardState::Closed => AskState::Denied,
                })
            }
            _ => None,
        })
    }

    /// Whether the page had the item.
    pub fn set_ask_state(&mut self, item_id: &str, state: AskState) -> bool {
        let rows = self.page.iter_mut().flat_map(|page| &mut page.rows);
        let mut found = false;
        for row in rows {
            match &mut row.body {
                RowBody::Ask { ask } if ask.item_id == item_id => ask.state = state,
                RowBody::Card { card } if row.id == item_id => close(card, state),
                _ => continue,
            }
            found = true;
        }
        found
    }

    pub fn to_save(&self) -> Option<ChatPage> {
        let page = self.page.as_ref()?;
        let from = page.rows.len().saturating_sub(SAVED_ROWS);
        Some(ChatPage {
            rows: page.rows[from..].to_vec(),
            thread_id: page.thread_id.clone(),
            session_id: page.session_id.clone(),
            title: page.title.clone(),
            project: page.project.clone(),
            mark: page.mark,
            first_item: page.first_item,
            about: page.about.clone(),
            read: None,
        })
    }
}

/// The replies that are finished.
fn said(rows: &[Row]) -> impl Iterator<Item = &str> {
    rows.iter().filter_map(|row| match row.body {
        RowBody::Reply {
            streaming: false, ..
        } => Some(row.id.as_str()),
        _ => None,
    })
}

/// A card decided on the phone, as the PC will show it. One that is closed has the PC's own words,
/// which can come before its answer does.
fn close(card: &mut PcCard, state: AskState) {
    if card.state != PcCardState::Open {
        return;
    }
    let Some(proposal) = &mut card.proposal else {
        return;
    };
    proposal.id = None;
    let (now, note) = match state {
        AskState::Pending => return,
        AskState::Allowed | AskState::AllowedForSession => (PcCardState::Done, "Approved"),
        AskState::Denied => (PcCardState::Closed, "Declined"),
        AskState::Expired => (PcCardState::Closed, "No longer needed"),
    };
    (card.state, card.note) = (now, note.into());
}

#[cfg(test)]
mod tests {
    use feresa_phone_protocol::{CardCommand, Mark, PcCardKind, Proposal};

    use super::*;

    fn reply(id: &str) -> Row {
        Row {
            id: id.into(),
            at_ms: 0,
            title: String::new(),
            body: RowBody::Reply {
                text: id.into(),
                streaming: true,
                turn: None,
            },
        }
    }

    fn page(first_item: u32, ids: &[&str]) -> ChatPage {
        ChatPage {
            thread_id: "t".into(),
            session_id: "s".into(),
            title: String::new(),
            project: String::new(),
            mark: Mark::Idle,
            first_item,
            rows: ids.iter().map(|id| reply(id)).collect(),
            about: None,
            read: None,
        }
    }

    fn opened(first_item: u32, ids: &[&str]) -> Chat {
        let mut chat = Chat::new(None);
        chat.open = true;
        chat.take_page(page(first_item, ids));
        chat
    }

    fn ids(chat: &Chat) -> Vec<&str> {
        let page = chat.page.as_ref().unwrap();
        page.rows.iter().map(|row| row.id.as_str()).collect()
    }

    fn open_card(id: &str) -> Row {
        Row {
            id: id.into(),
            at_ms: 1,
            title: String::new(),
            body: RowBody::Card {
                card: PcCard {
                    kind: PcCardKind::Other,
                    label: String::new(),
                    title: String::new(),
                    text: String::new(),
                    lines: Vec::new(),
                    note: String::new(),
                    state: PcCardState::Open,
                    proposal: Some(Proposal {
                        id: Some(format!("a-{id}")),
                        why: String::new(),
                        now: None,
                        new: CardCommand {
                            label: String::new(),
                            command: "echo".into(),
                        },
                    }),
                },
            },
        }
    }

    #[test]
    fn a_card_decided_here_closes_before_the_pc_says_so() {
        let mut chat = Chat::new(None);
        chat.take_page(read_to(1, vec![open_card("one"), open_card("two")]));
        assert_eq!(chat.ask_state("one"), Some(AskState::Pending));
        assert!(chat.set_ask_state("one", AskState::Allowed));
        assert!(chat.set_ask_state("two", AskState::Denied));
        assert_eq!(chat.ask_state("one"), Some(AskState::Allowed));
        assert_eq!(chat.ask_state("two"), Some(AskState::Denied));
        for row in &chat.page.unwrap().rows {
            let RowBody::Card { card } = &row.body else {
                panic!("it is a card");
            };
            assert_eq!(card.proposal.as_ref().unwrap().id, None);
        }
    }

    #[test]
    fn the_pcs_own_words_on_a_card_stay_when_its_answer_comes_after_them() {
        let mut row = open_card("one");
        let RowBody::Card { card } = &mut row.body else {
            panic!("it is a card");
        };
        (card.state, card.note) = (PcCardState::Done, "Runs after every merge".into());
        let mut chat = Chat::new(None);
        chat.take_page(read_to(1, vec![row.clone()]));
        assert!(chat.set_ask_state("one", AskState::Allowed));
        assert_eq!(chat.page.unwrap().rows, [row]);
    }

    #[test]
    fn rows_replace_what_follows_their_place_or_everything() {
        let mut chat = opened(0, &["a", "b", "c"]);
        assert!(chat.take_rows(Some("a"), vec![reply("x"), reply("y")], true));
        assert_eq!(ids(&chat), ["a", "x", "y"]);
        assert!(chat.take_rows(Some("y"), vec![reply("z")], true));
        assert_eq!(ids(&chat), ["a", "x", "y", "z"]);
        assert!(!chat.take_rows(Some("gone"), vec![reply("n")], true));
        assert_eq!(ids(&chat), ["a", "x", "y", "z"]);
        assert!(chat.take_rows(None, vec![reply("only")], true));
        assert_eq!(ids(&chat), ["only"]);
    }

    fn answer(id: &str, at_ms: i64) -> Row {
        let body = RowBody::Reply {
            text: id.into(),
            streaming: false,
            turn: None,
        };
        Row {
            at_ms,
            body,
            ..reply(id)
        }
    }

    fn read_to(to_ms: i64, rows: Vec<Row>) -> ChatPage {
        ChatPage {
            rows,
            read: Some(ReadMark {
                to_ms,
                after: Vec::new(),
            }),
            ..page(0, &[])
        }
    }

    fn new(chat: &Chat) -> Vec<&str> {
        let page = chat.page.as_ref().unwrap();
        let read = page.read.as_ref().unwrap();
        let rows = page.rows.iter();
        rows.filter(|row| row.at_ms > read.to_ms && !read.after.contains(&row.id))
            .map(|row| row.id.as_str())
            .collect()
    }

    #[test]
    fn what_was_unread_as_the_owner_came_stays_new_until_they_leave_or_write_back() {
        let mut chat = Chat::new(None);
        chat.open = true;
        chat.take_page(read_to(1, vec![answer("a", 1), answer("b", 2)]));
        assert_eq!(new(&chat), ["b"]);

        // The PC counts it as read by the time the link is back; an answer that came meanwhile is new too.
        let rows = vec![answer("a", 1), answer("b", 2), answer("c", 3)];
        chat.take_page(read_to(2, rows.clone()));
        assert_eq!(new(&chat), ["b", "c"]);

        // Seen as they come in, or not; one sent again with them stays as it was.
        assert!(chat.take_rows(Some("b"), vec![answer("c", 3), answer("d", 4)], true));
        assert_eq!(new(&chat), ["b", "c"]);
        assert!(chat.take_rows(Some("d"), vec![answer("e", 5)], false));
        assert_eq!(new(&chat), ["b", "c", "e"]);

        chat.read_all();
        assert_eq!(new(&chat), [""; 0]);
        assert!(chat.take_rows(Some("e"), vec![answer("f", 6)], false));
        assert_eq!(new(&chat), ["f"]);

        chat.leave();
        chat.take_page(read_to(2, rows));
        assert_eq!(new(&chat), ["c"]);
    }

    #[test]
    fn a_page_of_an_older_pc_has_nothing_new() {
        let mut chat = opened(0, &["a"]);
        assert!(chat.take_rows(Some("a"), vec![answer("b", 2)], false));
        chat.read_all();
        assert_eq!(chat.page.as_ref().unwrap().read, None);
        // It was updated since.
        chat.take_page(read_to(1, vec![answer("b", 2)]));
        assert_eq!(new(&chat), ["b"]);
    }

    #[test]
    fn more_text_goes_to_its_own_reply() {
        let mut chat = opened(0, &["a", "b"]);
        assert!(chat.append("a", "!"));
        assert!(!chat.append("gone", "!"));
        let rows = &chat.page.as_ref().unwrap().rows;
        assert!(matches!(&rows[0].body, RowBody::Reply { text, .. } if text == "a!"));
        assert!(matches!(&rows[1].body, RowBody::Reply { text, .. } if text == "b"));
    }

    #[test]
    fn earlier_rows_come_in_front_until_the_chat_is_asked_for_again() {
        let mut chat = opened(120, &["c", "d"]);
        chat.take_older(120, page(60, &["a", "b", "c"]));
        assert_eq!(ids(&chat), ["a", "b", "c", "d"]);
        chat.take_older(120, page(60, &["late"]));
        assert_eq!((ids(&chat).len(), chat.first_item()), (4, Some(60)));
        assert_eq!(chat.items(), 2 * ITEMS);

        chat.take_page(page(90, &["b", "c", "d", "e"]));
        assert_eq!(ids(&chat), ["b", "c", "d", "e"]);
        assert_eq!(chat.first_item(), Some(90));
    }

    #[test]
    fn a_saved_page_gives_way_to_the_pcs() {
        let mut chat = Chat::new(Some(page(0, &["a", "b"])));
        chat.open = true;
        assert_eq!(chat.first_item(), None);
        chat.take_page(page(60, &["b", "c"]));
        assert_eq!((ids(&chat).len(), chat.first_item()), (2, Some(60)));
    }

    #[test]
    fn only_the_last_rows_are_saved() {
        let many: Vec<String> = (0..SAVED_ROWS + 5).map(|n| n.to_string()).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let saved = opened(0, &many).to_save().unwrap();
        assert_eq!(
            (saved.rows.len(), saved.rows[0].id.as_str()),
            (SAVED_ROWS, "5")
        );
    }
}
