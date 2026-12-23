//! Whose the keyboard is. WebView2 tells late which page got it or lost it, so what was asked and
//! clicked decides.

use std::time::{Duration, Instant};

/// A page has the keyboard within this time of a click in it or of being given it.
const MOVES_WITHIN: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct Keyboard {
    /// The page it belongs to, also while another program is in front.
    page: Option<String>,
    given: Option<(String, Instant)>,
    pressed: Option<(String, Instant)>,
    /// Feresa has come to the front, by a click in its window or not.
    came_back: Option<bool>,
}

impl Keyboard {
    pub fn page(&self) -> Option<&str> {
        self.page.as_deref()
    }

    /// The interface decided.
    pub fn is_for(&mut self, page: Option<String>) {
        self.page = page;
        self.given = None;
        self.pressed = None;
    }

    /// WebView2 was told to move it to its page.
    pub fn is_given(&mut self) {
        self.given = self.page.clone().map(|page| (page, Instant::now()));
    }

    pub fn is_pressed(&mut self, page: &str) {
        self.pressed = Some((page.into(), Instant::now()));
    }

    /// Feresa's window came to the front, or left it.
    pub fn window_is(&mut self, in_front: bool, by_click: bool) {
        self.came_back = in_front.then_some(by_click);
    }

    /// Whether its page gets it back, asked when the interface has it: once for each return, and not
    /// when a click on the way in chose already.
    pub fn returns(&mut self) -> bool {
        self.came_back.take() == Some(false) && self.page.is_some()
    }

    /// False for a page that took it by itself, which would catch what the owner types elsewhere.
    pub fn is_taken(&mut self, page: &str, clicked: bool) -> bool {
        let lately = |at: &Option<(String, Instant)>| {
            at.as_ref()
                .is_some_and(|(whose, at)| whose == page && at.elapsed() < MOVES_WITHIN)
        };
        let may =
            clicked || self.page() == Some(page) || lately(&self.given) || lately(&self.pressed);
        if may {
            self.page = Some(page.into());
        }
        may
    }

    pub fn is_lost(&mut self, page: &str, feresa_in_front: bool) {
        if feresa_in_front && self.page() == Some(page) {
            self.page = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn given_to(page: &str) -> Keyboard {
        let mut keyboard = Keyboard::default();
        keyboard.is_for(Some(page.into()));
        keyboard.is_given();
        keyboard
    }

    #[test]
    fn a_page_that_takes_it_by_itself_has_to_give_it_back() {
        let mut keyboard = Keyboard::default();
        assert!(!keyboard.is_taken("a", false));
        assert_eq!(keyboard.page(), None);

        keyboard.is_pressed("a");
        assert!(!keyboard.is_taken("b", false));
        assert!(keyboard.is_taken("a", false));
        assert_eq!(keyboard.page(), Some("a"));
    }

    #[test]
    fn a_late_word_of_an_earlier_loss_takes_nothing_from_the_page() {
        let mut keyboard = given_to("a");
        keyboard.is_for(None);
        keyboard.is_for(Some("a".into()));
        keyboard.is_given();
        keyboard.is_lost("a", true);
        assert!(keyboard.is_taken("a", false));
        assert_eq!(keyboard.page(), Some("a"));
    }

    #[test]
    fn a_page_gets_it_back_once_when_feresa_returns_without_a_click() {
        let mut keyboard = given_to("a");
        keyboard.window_is(false, false);
        keyboard.is_lost("a", false);
        keyboard.window_is(true, false);
        assert!(keyboard.returns());
        assert!(!keyboard.returns());

        keyboard.window_is(false, false);
        keyboard.window_is(true, true);
        assert!(!keyboard.returns());
    }

    #[test]
    fn a_tap_in_the_address_box_is_not_a_return() {
        let mut keyboard = given_to("a");
        assert!(!keyboard.returns());
        keyboard.is_lost("a", true);
        assert_eq!(keyboard.page(), None);
    }
}
