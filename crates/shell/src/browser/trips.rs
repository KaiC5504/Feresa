//! The ways that led a page and its frames to their addresses, for a download that comes of one.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use url::Url;

use super::cookies::is_same_site;

/// Enough to know the one that became a download, among those of its frames.
const MOST: usize = 32;

/// The way of a navigation, of the page or a frame. The browser also goes to addresses that nobody
/// else can read, which are None.
#[derive(Serialize, Deserialize)]
struct Trip {
    id: u64,
    first: Option<Url>,
    last: Option<Url>,
    /// Asking again would send its form again.
    posted: bool,
    is_frames: bool,
}

/// How a download was asked for.
#[derive(Debug, Default, PartialEq)]
pub struct Way {
    /// Where it can be asked for again, the best first.
    pub addresses: Vec<Url>,
    /// The page itself went there, and no frame in it.
    pub is_top: bool,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Trips {
    all: VecDeque<Trip>,
    /// A form that was sent is no longer among them.
    lost_form: bool,
    /// The document has or had a frame of another site, which can start things in its place.
    has_guests: bool,
}

impl Trips {
    pub fn new_document(&mut self) {
        self.has_guests = false;
    }

    pub fn has_guest(&mut self) {
        self.has_guests = true;
    }

    /// The address the page `shown`, when it is certain that no other site in it started something.
    pub fn sender(&self, shown: String) -> Option<String> {
        (!self.has_guests && shown.starts_with("http")).then_some(shown)
    }

    /// Told of every navigation, and again for each address it is sent on to. `shown` is the
    /// page's own address meanwhile.
    pub fn went(&mut self, id: u64, address: &str, posted: bool, is_frames: bool, shown: &str) {
        let url = Url::parse(address).ok();
        if is_frames && !address.starts_with("about:") {
            let own = Url::parse(shown).ok();
            let both = own.as_ref().zip(url.as_ref());
            self.has_guests |= !both.is_some_and(|(own, url)| is_same_site(own, url));
        }
        let url = url.as_ref().map(whole);
        if let Some(trip) = self.all.iter_mut().find(|trip| trip.id == id) {
            trip.last = url;
            trip.posted |= posted;
            return;
        }
        if self.all.len() == MOST {
            let harmless = self.all.iter().position(|trip| !trip.posted);
            self.lost_form |= harmless.is_none();
            self.all.remove(harmless.unwrap_or(0));
        }
        self.all.push_back(Trip {
            id,
            first: url.clone(),
            last: url,
            posted,
            is_frames,
        });
    }

    /// How a download that ended up at `address` was asked for. The first address comes first: the
    /// last can be signed for a short time. None when a form may have led there.
    pub fn way_to(&self, address: &str) -> Way {
        let Ok(mut url) = Url::parse(address) else {
            return Way::default();
        };
        url.set_fragment(None);
        let url = Some(url);
        let there = || self.all.iter().filter(|trip| trip.last == url);
        let last = there().next_back();
        let is_top = last.is_some_and(|trip| !trip.is_frames);
        let addresses = match last {
            _ if there().any(|trip| trip.posted) => [None, None],
            None if self.lost_form => [None, None],
            Some(trip) if trip.first != url => [trip.first.clone(), url],
            _ => [url, None],
        };
        let mut addresses: Vec<Url> = addresses.into_iter().flatten().collect();
        addresses.retain(|url| matches!(url.scheme(), "http" | "https"));
        Way { addresses, is_top }
    }
}

/// The address of the whole document, without the part of it.
pub fn whole(address: &Url) -> Url {
    let mut whole = address.clone();
    whole.set_fragment(None);
    whole
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addresses(trips: &Trips, last: &str) -> Vec<String> {
        let all = trips.way_to(last).addresses.into_iter();
        all.map(String::from).collect()
    }

    #[test]
    fn a_download_is_asked_for_where_its_link_led_and_never_with_a_form() {
        let mut trips = Trips::default();
        trips.went(1, "https://a.com/get#x", false, false, "");
        trips.went(1, "https://cdn.com/f?signed", false, false, "");
        trips.went(2, "https://a.com/form", true, false, "");
        trips.went(2, "https://a.com/made.zip", false, false, "");
        assert_eq!(
            addresses(&trips, "https://cdn.com/f?signed"),
            ["https://a.com/get", "https://cdn.com/f?signed"]
        );
        assert_eq!(addresses(&trips, "https://a.com/made.zip"), [""; 0]);
        let unknown = "https://a.com/other";
        assert_eq!(addresses(&trips, unknown), [unknown]);
        assert_eq!(addresses(&trips, "blob:https://a.com/x"), [""; 0]);
        for id in 3..100 {
            trips.went(id, "https://a.com/", false, true, "");
        }
        assert_eq!(trips.all.len(), MOST);
        assert_eq!(addresses(&trips, "https://a.com/made.zip"), [""; 0]);
        trips.went(100, "https://a.com/made.zip", false, false, "");
        assert_eq!(addresses(&trips, "https://a.com/made.zip"), [""; 0]);
        for id in 101..200 {
            trips.went(id, "https://a.com/sent", true, true, "");
        }
        assert_eq!(addresses(&trips, unknown), [""; 0], "a form went missing");
        assert_eq!(addresses(&trips, "https://a.com/"), [""; 0]);
    }

    #[test]
    fn a_form_counts_also_at_an_address_only_the_browser_can_read() {
        let mut trips = Trips::default();
        trips.went(1, "http://xn--a.example/form", true, false, "");
        trips.went(1, "https://a.com/made.zip", false, false, "");
        assert_eq!(addresses(&trips, "https://a.com/made.zip"), [""; 0]);
        trips.went(2, "http://xn--a.example/get", false, false, "");
        trips.went(2, "https://a.com/plain.zip", false, false, "");
        let plain = "https://a.com/plain.zip";
        assert_eq!(addresses(&trips, plain), [plain]);
        assert_eq!(trips.way_to("http://xn--a.example/get"), Way::default());
        trips.went(3, "http://xn--a.example/frame", false, true, "");
        assert!(trips.has_guests);
    }

    #[test]
    fn who_sent_a_download_is_known_only_without_frames_of_others() {
        let shown = "https://a.com/";
        let mut trips = Trips::default();
        trips.went(1, "about:srcdoc", false, true, shown);
        trips.went(2, "https://a.com/frame", false, true, shown);
        assert_eq!(trips.sender(shown.into()).as_deref(), Some(shown));
        assert_eq!(trips.sender("file:///D:/a.html".into()), None);
        trips.went(3, "https://b.com/", false, false, shown);
        assert!(!trips.has_guests && trips.way_to("https://b.com/").is_top);
        trips.went(4, "https://b.com/frame", false, true, shown);
        assert!(!trips.way_to("https://b.com/frame").is_top);
        assert_eq!(trips.sender(shown.into()), None);
        trips.new_document();
        assert_eq!(trips.sender(shown.into()).as_deref(), Some(shown));
    }
}
