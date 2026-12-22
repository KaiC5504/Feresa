//! Whole files WebView2 does not finish. A virus scanner can hold up any of them for a while, and
//! WebView2 keeps a program Windows does not know until the owner decides, and says nothing.

use std::time::{Duration, Instant};

use super::{Downloads, Engine, Entry, Next, Shown, work};

const HELD_AFTER: Duration = Duration::from_secs(5);
/// A page that comes and goes for a scan would be a nuisance.
const PAGE_AFTER: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct Held {
    /// For one without a size: how much is there, and since when.
    still: Option<(Instant, u64)>,
    since: Option<Instant>,
    is_said: bool,
    /// WebView2's own question is open on its page.
    is_asking: bool,
    /// Its page was opened again for the question, and closing it again is the owner's choice.
    has_page: bool,
}

impl Downloads {
    pub fn look_for_held(&mut self, front: Option<&str>, is_open: impl Fn(&str) -> bool) {
        for (id, entry) in &mut self.all {
            let note = entry.read_total();
            self.next.extend(note);
            let is_whole = match &entry.engine {
                Engine::Browser(own, None) => {
                    entry.total == Some(own.received()) && !own.has_finished()
                }
                _ => false,
            };
            if !is_whole || entry.state != Shown::Running {
                let still = entry.stands_still();
                if still.is_some_and(|(since, _)| since.elapsed() >= HELD_AFTER) {
                    self.next.push(Next::LookWhetherWhole {
                        id: id.clone(),
                        work: entry.work.clone(),
                        path: entry.path.clone(),
                    });
                }
                entry.held = Held {
                    still,
                    ..Held::default()
                };
                continue;
            }
            let since = entry.held.since.get_or_insert_with(Instant::now).elapsed();
            if since < HELD_AFTER {
                continue;
            }
            if !std::mem::replace(&mut entry.held.is_said, true) {
                // The last bytes came too soon after the ones before to be told.
                entry.received = entry.total.unwrap_or_default();
                self.next.push(Next::Tell(entry.shown(id, None)));
                self.next
                    .push(Next::KeepWhole(entry.work.clone(), entry.path.clone()));
                let name = entry.name();
                self.next.push(Next::Say(format!(
                    "{name} is all here, but Windows holds it: it is still being checked, or \
                     Windows does not know it, and then its page asks whether to keep it."
                )));
            }
            let held = &mut entry.held;
            if !is_open(&entry.host) {
                held.is_asking = false;
                if since >= PAGE_AFTER && !held.has_page {
                    self.next.push(Next::OpenAgain {
                        host: entry.host.clone(),
                        beside: entry.page.clone(),
                    });
                }
                continue;
            }
            held.has_page = true;
            let in_front = front == Some(entry.host.as_str());
            if in_front && !held.is_asking {
                self.next.push(Next::AskAboutHeld(entry.host.clone()));
            }
            held.is_asking = in_front;
        }
    }

    /// WebView2 has closed the file, which has this many bytes: a server that is only slow would
    /// have kept it open.
    pub fn is_closed(&mut self, id: &str, size: u64) {
        if let Some(entry) = self.all.get_mut(id)
            && entry.total.is_none()
            && entry.state == Shown::Running
            && let Some((since, _)) = entry.stands_still().filter(|(_, it)| *it == size)
        {
            entry.total = Some(size);
            entry.held.since = Some(since);
            self.next.push(Next::NoteTotal(entry.work.clone(), size));
        }
    }

    /// The browser ended before the owner decided. True when this one was held.
    pub(super) fn leave_held(&mut self, id: &str) -> bool {
        let Some(entry) = self.all.get_mut(id).filter(|it| it.held.is_said) else {
            return false;
        };
        let why = work::still_whole(&entry.work, "the browser stopped");
        entry.engine = Engine::Over;
        entry.state = Shown::Failed;
        self.tell(id);
        self.say(id, &why);
        true
    }

    /// Lets the question come back when the owner turns to a held one whose page he closed.
    pub(super) fn ask_again(&mut self, id: &str) -> bool {
        let Some(entry) = self.all.get_mut(id) else {
            return false;
        };
        let is_held = entry.held.is_said && matches!(entry.engine, Engine::Browser(..));
        entry.held.has_page = false;
        entry.held.is_asking = false;
        is_held
    }
}

impl Entry {
    fn stands_still(&self) -> Option<(Instant, u64)> {
        let Engine::Browser(own, None) = &self.engine else {
            return None;
        };
        let received = own.received();
        if self.total.is_some() || self.state != Shown::Running || received == 0 {
            return None;
        }
        let same = self.held.still.filter(|(_, before)| *before == received);
        Some(same.unwrap_or((Instant::now(), received)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{SIZE, begun};
    use super::*;

    fn look(
        downloads: &mut Downloads,
        waited: Duration,
        front: Option<&str>,
        is_open: bool,
    ) -> Vec<Next> {
        let before = Instant::now().checked_sub(waited).unwrap();
        for entry in downloads.all.values_mut() {
            if let Some(since) = &mut entry.held.since {
                *since = before;
            }
            if let Some((since, _)) = &mut entry.held.still {
                *since = before;
            }
        }
        downloads.look_for_held(front, |_| is_open);
        downloads.take_next()
    }

    #[test]
    fn a_held_file_is_asked_about_on_its_page() {
        let (mut downloads, heard) = begun();
        downloads.take_next();
        let mut look = |waited, front, is_open| look(&mut downloads, waited, front, is_open);
        let asks = [Next::AskAboutHeld("p".into())];
        assert_eq!(look(HELD_AFTER, Some("p"), true), [], "not whole yet");
        heard.received.set(SIZE);
        assert_eq!(look(HELD_AFTER, Some("p"), true), [], "just whole");
        let first = look(HELD_AFTER, Some("p"), true);
        let [Next::Tell(told), Next::KeepWhole(..), Next::Say(_), asked] = &first[..] else {
            panic!("{first:?}");
        };
        assert_eq!((told.received, asked), (SIZE, &asks[0]));
        assert_eq!(look(HELD_AFTER, Some("p"), true), []);
        assert_eq!(look(HELD_AFTER, Some("q"), true), []);
        assert_eq!(look(HELD_AFTER, Some("p"), true), asks, "back at the page");
    }

    #[test]
    fn one_without_its_page_gets_it_back_once_and_is_never_cancelled() {
        const LONG: Duration = Duration::from_secs(3600);
        let (mut downloads, heard) = begun();
        downloads.take_next();
        heard.received.set(SIZE);
        look(&mut downloads, HELD_AFTER, None, false);
        let said = look(&mut downloads, HELD_AFTER, None, false);
        assert_eq!(said.len(), 3, "no page yet, for a scan can end by then");
        let again = [Next::OpenAgain {
            host: "p".into(),
            beside: "p".into(),
        }];
        assert_eq!(look(&mut downloads, PAGE_AFTER, None, false), again);
        assert_eq!(look(&mut downloads, PAGE_AFTER, None, true), []);
        assert_eq!(look(&mut downloads, LONG, None, false), [], "he closed it");
        assert_eq!(downloads.state("d"), Some(Shown::Running));
        assert_eq!(heard.take(), [""; 0]);
        assert!(downloads.pause("d").is_err());
        assert_eq!(look(&mut downloads, LONG, None, false), again);
    }

    #[test]
    fn a_size_that_is_told_late_counts() {
        let (mut downloads, heard) = begun();
        downloads.all.get_mut("d").unwrap().total = None;
        downloads.take_next();
        heard.received.set(SIZE);
        heard.total.set(None);
        assert_eq!(look(&mut downloads, HELD_AFTER, None, true), []);
        heard.total.set(Some(SIZE));
        let next = look(&mut downloads, HELD_AFTER, None, true);
        assert!(matches!(next[..], [Next::NoteTotal(_, SIZE)]));
        assert_eq!(look(&mut downloads, HELD_AFTER, None, true).len(), 3);
    }

    #[test]
    fn one_whose_size_is_never_told_is_whole_once_its_file_is_closed() {
        let (mut downloads, heard) = begun();
        downloads.all.get_mut("d").unwrap().total = None;
        downloads.take_next();
        heard.total.set(None);
        let look = |downloads: &mut Downloads, received| {
            heard.received.set(received);
            look(downloads, HELD_AFTER, None, true)
        };
        assert_eq!(look(&mut downloads, 0), []);
        assert_eq!(look(&mut downloads, 5), []);
        assert_eq!(look(&mut downloads, 9), [], "it grew");
        let next = look(&mut downloads, 9);
        assert!(matches!(next[..], [Next::LookWhetherWhole { .. }]));
        downloads.is_closed("d", 8);
        assert_eq!(downloads.take_next(), [], "not all of it is written");
        downloads.is_closed("d", 9);
        assert!(matches!(downloads.take_next()[..], [Next::NoteTotal(_, 9)]));
        assert_eq!(look(&mut downloads, 9).len(), 3, "told, kept and said");
    }

    #[test]
    fn a_held_file_is_not_cleared_when_the_browser_ends() {
        let (mut downloads, heard) = begun();
        heard.received.set(SIZE);
        look(&mut downloads, HELD_AFTER, None, true);
        look(&mut downloads, HELD_AFTER, None, true);
        downloads.browser_died();
        let next = downloads.take_next();
        assert!(matches!(&next[..], [Next::Tell(it), Next::Say(_)] if it.state == Shown::Failed));
    }
}
