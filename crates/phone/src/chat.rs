//! One chat's page as the phone holds it, and what the PC's events do to it.

use feresa_phone_protocol::{AskState, ChatPage, Row, RowBody};
use tokio::sync::oneshot;

use crate::{PhoneError, state::Due};

/// How many items are asked for at a time.
pub const ITEMS: u32 = 60;
/// The most asked for at once when a chat is asked for again.
const MOST_ITEMS: u32 = 300;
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
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        self.live = false;
        self.items = ITEMS;
        self.due = Due::Done;
        self.waiters.clear();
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

    /// The PC's last rows. Rows before them stay when the two join up.
    pub fn take_page(&mut self, mut page: ChatPage) {
        let old = self.page.take().filter(|_| self.live);
        if let (Some(mut old), Some(first)) = (old, page.rows.first())
            && old.first_item < page.first_item
            && let Some(joint) = old.rows.iter().position(|row| row.id == first.id)
        {
            old.rows.truncate(joint);
            old.rows.append(&mut page.rows);
            page.rows = old.rows;
            page.first_item = old.first_item;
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
    #[must_use]
    pub fn take_rows(&mut self, after: Option<&str>, rows: Vec<Row>) -> bool {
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
        page.rows.truncate(keep);
        page.rows.extend(rows);
        true
    }

    /// `false` when the page has no such reply.
    #[must_use]
    pub fn append(&mut self, row_id: &str, more: &str) -> bool {
        let rows = self.page.iter_mut().flat_map(|page| &mut page.rows);
        match rows.rev().find(|row| row.id == row_id) {
            Some(Row {
                body: RowBody::Reply { text, .. },
                ..
            }) => {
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
            _ => None,
        })
    }

    /// Whether the page had the item.
    pub fn set_ask_state(&mut self, item_id: &str, state: AskState) -> bool {
        let rows = self.page.iter_mut().flat_map(|page| &mut page.rows);
        let mut found = false;
        for row in rows {
            if let RowBody::Ask { ask } = &mut row.body
                && ask.item_id == item_id
            {
                ask.state = state;
                found = true;
            }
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
        })
    }
}

#[cfg(test)]
mod tests {
    use feresa_phone_protocol::Mark;

    use super::*;

    fn reply(id: &str) -> Row {
        Row {
            id: id.into(),
            at_ms: 0,
            title: String::new(),
            body: RowBody::Reply {
                text: id.into(),
                streaming: true,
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

    #[test]
    fn rows_replace_what_follows_their_place_or_everything() {
        let mut chat = opened(0, &["a", "b", "c"]);
        assert!(chat.take_rows(Some("a"), vec![reply("x"), reply("y")]));
        assert_eq!(ids(&chat), ["a", "x", "y"]);
        assert!(chat.take_rows(Some("y"), vec![reply("z")]));
        assert_eq!(ids(&chat), ["a", "x", "y", "z"]);
        assert!(!chat.take_rows(Some("gone"), vec![reply("n")]));
        assert_eq!(ids(&chat), ["a", "x", "y", "z"]);
        assert!(chat.take_rows(None, vec![reply("only")]));
        assert_eq!(ids(&chat), ["only"]);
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
    fn earlier_rows_come_in_front_and_stay_when_the_chat_is_asked_for_again() {
        let mut chat = opened(120, &["c", "d"]);
        chat.take_older(120, page(60, &["a", "b", "c"]));
        assert_eq!(ids(&chat), ["a", "b", "c", "d"]);
        chat.take_older(120, page(60, &["late"]));
        assert_eq!((ids(&chat).len(), chat.first_item()), (4, Some(60)));
        assert_eq!(chat.items(), 2 * ITEMS);

        chat.take_page(page(90, &["b", "c", "d", "e"]));
        assert_eq!(ids(&chat), ["a", "b", "c", "d", "e"]);
        assert_eq!(chat.first_item(), Some(60));

        chat.take_page(page(300, &["far", "on"]));
        assert_eq!((ids(&chat).len(), chat.first_item()), (2, Some(300)));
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
