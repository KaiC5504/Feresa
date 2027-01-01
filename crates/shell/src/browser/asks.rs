//! What pages ask the owner for: the camera and its like, or to start another program. An ask that
//! ends in any other way than his answer is a no.

use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use url::Url;

use crate::links;

/// A page can ask in a loop.
const MOST_OPEN: usize = 5;
/// The most Windows passes on to a program.
const LONGEST_ADDRESS: usize = 2048;
/// A script can load its page again and ask again without end.
const NO_LASTS: Duration = Duration::from_secs(10 * 60);
const LOCAL: &str = "file://";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Camera,
    Microphone,
    Location,
    Notifications,
    Clipboard,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct SitePermission {
    pub permission: Permission,
    pub allowed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Wish {
    Permission {
        permission: Permission,
    },
    Program {
        scheme: String,
    },
    /// One the owner did not pick just now, or that the page wants to change.
    File {
        path: String,
        folder: bool,
        writes: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PageAsk {
    pub id: u64,
    pub page: String,
    pub site: String,
    #[serde(flatten)]
    pub wish: Wish,
}

/// Who waits for the owner's answer. Dropping one without it is a no.
pub trait Waits {
    fn is(self, allow: bool);
}

#[derive(Serialize, Deserialize)]
pub struct Asks<W> {
    last: u64,
    open: Vec<(PageAsk, Vec<W>)>,
    refused: Vec<Refused>,
}

impl<W> Default for Asks<W> {
    fn default() -> Self {
        Self {
            last: 0,
            open: Vec::new(),
            refused: Vec::new(),
        }
    }
}

/// For the code an update puts in the place of this. `T` stands for who waits.
pub type Kept<T> = Asks<T>;

/// The owner's no, for every page of the site.
#[derive(Clone, Serialize, Deserialize)]
struct Refused {
    /// Only for this page, as local files are not one site.
    page: Option<String>,
    site: String,
    wish: Wish,
    at: SystemTime,
}

impl Refused {
    fn is_for(&self, page: &str, site: &str, wish: &Wish) -> bool {
        let of_page = self.page.as_deref().is_none_or(|of| of == page);
        of_page && self.site == site && self.wish == *wish
    }
}

impl<W: Waits> Asks<W> {
    pub fn keep<T>(&self, of: impl Fn(&W) -> T) -> Kept<T> {
        let open = self.open.iter();
        Asks {
            last: self.last,
            open: open
                .map(|(ask, all)| (ask.clone(), all.iter().map(&of).collect()))
                .collect(),
            refused: self.refused.clone(),
        }
    }

    pub fn from_kept<T>(kept: Kept<T>, waits: impl Fn(T) -> W) -> Self {
        let open = kept.open.into_iter();
        Self {
            last: kept.last,
            open: open
                .map(|(ask, all)| (ask, all.into_iter().map(&waits).collect()))
                .collect(),
            refused: kept.refused,
        }
    }

    /// The ask to show, unless the owner is asked this already or a script asks again after his no.
    pub fn add(
        &mut self,
        page: &str,
        site: String,
        wish: Wish,
        by_owner: bool,
        answer: W,
    ) -> Option<PageAsk> {
        let of_page = |ask: &PageAsk| ask.page == page;
        let same = |ask: &PageAsk| of_page(ask) && ask.site == site && ask.wish == wish;
        if let Some((ask, answers)) = self.open.iter_mut().find(|(ask, _)| same(ask)) {
            // One yes starts one program.
            if !matches!(ask.wish, Wish::Program { .. }) && answers.len() < MOST_OPEN {
                answers.push(answer);
            }
            return None;
        }
        self.refused
            .retain(|no| no.at.elapsed().is_ok_and(|since| since < NO_LASTS));
        let mut refused = self.refused.iter();
        let is_refused = !by_owner && refused.any(|no| no.is_for(page, &site, &wish));
        if is_refused || self.open.iter().filter(|(ask, _)| of_page(ask)).count() >= MOST_OPEN {
            return None;
        }
        self.last += 1;
        let ask = PageAsk {
            id: self.last,
            page: page.into(),
            site,
            wish,
        };
        self.open.push((ask.clone(), vec![answer]));
        Some(ask)
    }

    pub fn answer(&mut self, id: u64, allow: bool) {
        let Some(at) = self.open.iter().position(|(ask, _)| ask.id == id) else {
            return;
        };
        let (ask, answers) = self.open.remove(at);
        let PageAsk {
            page, site, wish, ..
        } = ask;
        self.refused.retain(|no| !no.is_for(&page, &site, &wish));
        if !allow {
            self.refused.push(Refused {
                page: (site == LOCAL).then_some(page),
                site,
                wish,
                at: SystemTime::now(),
            });
        }
        for answer in answers {
            answer.is(allow);
        }
    }

    /// The page shows another document, or none: the asks that ended with it.
    pub fn end(&mut self, page: &str) -> Vec<u64> {
        let ended = self.open.extract_if(.., |(ask, _)| ask.page == page);
        ended.map(|(ask, _)| ask.id).collect()
    }
}

/// The site an address belongs to, as the interface names it. What has none may ask for nothing.
pub fn site(address: &str) -> Option<String> {
    let url = Url::parse(address).ok()?;
    match url.scheme() {
        "http" | "https" => Some(url.origin().ascii_serialization()),
        "file" => Some(LOCAL.into()),
        _ => None,
    }
}

/// The one a decision is kept for. Another way to write the same site is one to the browser too.
pub fn web_site(address: &str) -> Result<String, String> {
    site(address)
        .filter(|site| site.starts_with("http"))
        .ok_or_else(|| format!("{address} is not a site."))
}

/// These show in a page, or reach into Windows itself; no link has a use for them.
const NEVER_PROGRAMS: [&str; 32] = [
    "about",
    "afp",
    "blob",
    "chrome",
    "data",
    "devtools",
    "disk",
    "disks",
    "edge",
    "file",
    "filesystem",
    "ftp",
    "hcp",
    "http",
    "https",
    "ie.http",
    "javascript",
    "ldap",
    "mk",
    "ms-help",
    "ms-msdt",
    "nntp",
    "res",
    "search",
    "search-ms",
    "shell",
    "vbscript",
    "view-source",
    "vnd.ms.radio",
    "ws",
    "wss",
    "mhtml",
];

/// An address that only another program can open: its scheme, and the address as that program may
/// get it. The error is for the owner.
pub fn program(address: &str) -> Result<(String, String), String> {
    const REFUSED: &str = "Feresa does not open this kind of link.";
    let url = Url::parse(address).map_err(|_| REFUSED)?;
    let scheme = url.scheme();
    // Windows reads one letter as a drive.
    if scheme.len() < 2 || NEVER_PROGRAMS.contains(&scheme) {
        return Err(REFUSED.into());
    }
    if scheme == "mailto" {
        links::outside_link(url.as_str())?;
    }
    let passed = escaped(url.as_str());
    if passed.len() > LONGEST_ADDRESS {
        return Err("This link is too long to open.".into());
    }
    Ok((scheme.into(), passed))
}

/// The program gets the address inside its command line, where a quote or a space starts another
/// argument.
fn escaped(address: &str) -> String {
    let mut passed = String::new();
    for byte in address.bytes() {
        if byte.is_ascii_alphanumeric() || b"!#$&'()*+,-./:;=?@[]_~%".contains(&byte) {
            passed.push(byte.into());
        } else {
            passed.push_str(&format!("%{byte:02X}"));
        }
    }
    passed
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    const CAMERA: Wish = Wish::Permission {
        permission: Permission::Camera,
    };

    fn mail() -> Wish {
        Wish::Program {
            scheme: "mailto".into(),
        }
    }

    /// What the browser is told: no as soon as the answer is dropped.
    struct Told(Rc<RefCell<Vec<bool>>>, bool);

    impl Waits for Told {
        fn is(mut self, allow: bool) {
            self.1 = allow;
        }
    }

    impl Drop for Told {
        fn drop(&mut self) {
            self.0.borrow_mut().push(self.1);
        }
    }

    #[derive(Default)]
    struct Asked {
        asks: Asks<Told>,
        told: Rc<RefCell<Vec<bool>>>,
    }

    impl Asked {
        fn add(&mut self, page: &str, wish: Wish, by_owner: bool) -> Option<PageAsk> {
            let answer = Told(self.told.clone(), false);
            let site = "https://a.com".to_string();
            self.asks.add(page, site, wish, by_owner, answer)
        }
    }

    #[test]
    fn an_unanswered_ask_is_a_no_when_its_page_goes_elsewhere() {
        let mut asked = Asked::default();
        let one = asked.add("p", CAMERA, true).unwrap();
        let other = asked.add("q", CAMERA, true).unwrap();
        assert_eq!(asked.asks.end("p"), [one.id]);
        assert_eq!(*asked.told.borrow(), [false]);
        asked.asks.answer(one.id, true);
        assert_eq!(*asked.told.borrow(), [false], "too late");
        asked.asks.answer(other.id, true);
        asked.asks.answer(other.id, false);
        assert_eq!(*asked.told.borrow(), [false, true], "answered once");
    }

    #[test]
    fn the_same_ask_shows_once_and_its_answer_is_for_all() {
        let mut asked = Asked::default();
        let ask = asked.add("p", CAMERA, false).unwrap();
        assert_eq!(asked.add("p", CAMERA, false), None);
        asked.asks.answer(ask.id, true);
        assert_eq!(*asked.told.borrow(), [true, true]);
    }

    #[test]
    fn a_no_to_reading_a_file_is_none_to_another_or_to_changing_it() {
        let file = |path: &str, writes| Wish::File {
            path: path.into(),
            folder: false,
            writes,
        };
        let mut asked = Asked::default();
        let ask = asked.add("p", file("a.txt", false), false).unwrap();
        assert_eq!(asked.add("p", file("a.txt", false), false), None);
        asked.asks.answer(ask.id, false);
        assert_eq!(*asked.told.borrow(), [false, false]);
        assert_eq!(asked.add("p", file("a.txt", false), false), None);
        assert!(asked.add("p", file("a.txt", true), false).is_some());
        assert!(asked.add("p", file("b.txt", false), false).is_some());
    }

    #[test]
    fn one_yes_never_starts_a_program_twice() {
        let mut asked = Asked::default();
        let ask = asked.add("p", mail(), true).unwrap();
        assert_eq!(asked.add("p", mail(), true), None);
        asked.asks.answer(ask.id, true);
        assert_eq!(*asked.told.borrow(), [false, true]);
    }

    #[test]
    fn after_a_no_only_the_owner_brings_it_back() {
        let mut asked = Asked::default();
        let ask = asked.add("p", mail(), false).unwrap();
        asked.asks.answer(ask.id, false);
        assert_eq!(asked.add("p", mail(), false), None);
        assert!(asked.add("p", CAMERA, false).is_some(), "something else");
        assert!(asked.add("p", mail(), true).is_some(), "a click");
        asked.asks.end("p");
        assert_eq!(asked.add("p", mail(), false), None, "loaded anew");
        assert_eq!(asked.add("q", mail(), false), None, "another page of it");
        for no in &mut asked.asks.refused {
            no.at = SystemTime::now() - NO_LASTS;
        }
        assert!(asked.add("p", mail(), false).is_some(), "long ago");
        assert!(!asked.told.borrow().contains(&true));
    }

    #[test]
    fn a_no_to_one_local_page_is_not_for_another() {
        let mut asks = Asks::<Told>::default();
        let add = |asks: &mut Asks<Told>, page: &str| {
            let nobody = Told(Rc::default(), false);
            asks.add(page, LOCAL.into(), mail(), false, nobody)
        };
        let ask = add(&mut asks, "p").unwrap();
        asks.answer(ask.id, false);
        asks.end("p");
        assert_eq!(add(&mut asks, "p"), None);
        assert!(add(&mut asks, "q").is_some());
    }

    #[test]
    fn what_is_open_and_refused_goes_on_in_the_next_ones() {
        let mut asked = Asked::default();
        let no = asked.add("p", mail(), false).unwrap();
        asked.asks.answer(no.id, false);
        let program = Wish::Program {
            scheme: "zoom".into(),
        };
        let open = asked.add("p", program, false).unwrap();
        asked.told.borrow_mut().clear();

        let kept = asked.asks.keep(|_| 7u32);
        let kept = serde_json::to_string(&kept).unwrap();
        let kept: Kept<u32> = serde_json::from_str(&kept).unwrap();
        let told = asked.told.clone();
        asked.asks = Asks::from_kept(kept, |ticket| {
            assert_eq!(ticket, 7);
            Told(told.clone(), false)
        });
        asked.told.borrow_mut().clear();

        assert_eq!(asked.add("p", mail(), false), None, "still refused");
        asked.asks.answer(open.id, true);
        assert!(asked.told.borrow().contains(&true));
        let next = asked.add("q", mail(), true).unwrap();
        assert!(next.id > open.id);
    }

    #[test]
    fn a_page_can_have_only_so_many_open() {
        let mut asked = Asked::default();
        let mut add = |page: &str, n: usize| {
            let scheme = format!("scheme{n}");
            asked.add(page, Wish::Program { scheme }, true).is_some()
        };
        assert!((0..MOST_OPEN).all(|n| add("p", n)));
        assert!(!add("p", MOST_OPEN));
        assert!(add("q", 0));
    }

    #[test]
    fn an_ask_is_told_as_the_interface_reads_it() {
        let told = |wish| {
            let (id, page, site) = (7, "p".into(), "https://a.com".into());
            serde_json::to_value(PageAsk {
                id,
                page,
                site,
                wish,
            })
            .unwrap()
        };
        assert_eq!(
            told(CAMERA),
            serde_json::json!({ "id": 7, "page": "p", "kind": "permission",
                "site": "https://a.com", "permission": "camera" })
        );
        assert_eq!(
            told(mail()),
            serde_json::json!({ "id": 7, "page": "p", "kind": "program",
                "site": "https://a.com", "scheme": "mailto" })
        );
        let file = Wish::File {
            path: r"D:\a.txt".into(),
            folder: false,
            writes: true,
        };
        assert_eq!(
            told(file),
            serde_json::json!({ "id": 7, "page": "p", "kind": "file", "site": "https://a.com",
                "path": r"D:\a.txt", "folder": false, "writes": true })
        );
    }

    #[test]
    fn an_ask_names_the_origin_and_nothing_else() {
        for (address, named) in [
            ("https://a.com/", Some("https://a.com")),
            ("http://a.com:8080/b?c#d", Some("http://a.com:8080")),
            ("https://user:pass@b.com/", Some("https://b.com")),
            ("https://äpfel.de/", Some("https://xn--pfel-koa.de")),
            ("file:///", Some("file://")),
            ("file:///C:/a.html", Some("file://")),
            ("", None),
            ("null", None),
            ("data:text/html,x", None),
            ("about:srcdoc", None),
            // The browser opens this one.
            ("http://xn--a.example/", None),
        ] {
            assert_eq!(site(address).as_deref(), named, "{address}");
        }
    }

    #[test]
    fn web_schemes_never_ask_for_a_program() {
        for address in [
            "https://a.com/",
            "HTTP://a.com/",
            "file:///C:/x.exe",
            "about:blank",
            "blob:https://a.com/x",
            "data:text/html,x",
            "javascript:alert(1)",
            "wss://a.com/",
            "ftp://a.com/",
            "view-source:https://a.com/",
            "shell:startup",
            "search-ms:query=x",
            r"C:\x.exe",
            "c:x",
            "x.exe",
            "",
            "zoom://xn--a.example:x/",
        ] {
            assert!(program(address).is_err(), "{address}");
        }
        let (scheme, address) = program("VSCode://file/x y").unwrap();
        assert_eq!(
            (scheme.as_str(), address.as_str()),
            ("vscode", "vscode://file/x%20y")
        );
    }

    #[test]
    fn an_address_cannot_become_a_second_argument() {
        for address in [
            "zoom:x\" --run \"C:\\x.exe",
            "zoom:x\t\n--run `$(y)` |&^<>{}é",
            "\u{1} zoom:x y ",
        ] {
            let (_, passed) = program(address).unwrap();
            let breaks = |c: char| c.is_whitespace() || c.is_control() || "\"\\`|<>^{}".contains(c);
            assert!(passed.is_ascii() && !passed.contains(breaks), "{passed}");
        }
        let long = format!("zoom:{}", "é".repeat(LONGEST_ADDRESS / 6));
        assert!(program(&long).is_err());
    }

    #[test]
    fn an_email_link_brings_no_file_along() {
        assert!(program("mailto:a@b.com?subject=x").is_ok());
        assert!(program("mailto:a@b.com?attach=C:/x.txt").is_err());
    }
}
