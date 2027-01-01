//! What pages may open and ask for, and what is remembered of them.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use feresa_shell::browser::address;
use feresa_shell::browser::ads::Ads;
use feresa_shell::browser::asks::{self, Asks, Kept, Permission, Waits, Wish};
use feresa_shell::browser::changes::{self, Files};
use feresa_shell::browser::keys;
use feresa_shell::browser::permissions::Decided;
use feresa_shell::browser::trips::Trips;
use feresa_shell::browser::watch;
use feresa_shell::browser::zoom::{self, Zooms};
use feresa_shell::lock;
use napi::Result;
use napi_derive::napi;
use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use crate::{aside, read, refused, value};

/// The address without a name and a password in it.
#[napi]
pub fn address_told(url: String) -> String {
    address::told(url)
}

/// The address as it opens, if it may be a page.
#[napi]
pub fn address_of_page(written: String) -> Option<String> {
    address::of_page(&written).map(Into::into)
}

/// What the owner is told the page is called.
#[napi]
pub fn address_name(url: String) -> String {
    address::site_name(&url)
}

/// Whether a new window can show it, and no other program is meant.
#[napi]
pub fn shows_in_a_window(url: String) -> bool {
    address::shows_in_a_window(&url)
}

/// Whether something of a page can be saved, with the frame, link and picture that are concerned.
#[napi]
pub fn may_save(page: String, concerned: Vec<String>) -> bool {
    address::may_save(&page, &concerned)
}

/// The site an address asks for, a local file's too.
#[napi]
pub fn site_of(address: String) -> Option<String> {
    asks::site(&address)
}

/// What another program's address starts, or why it may not.
#[napi]
pub fn outside_program(address: String) -> Result<Value> {
    let (scheme, address) = asks::program(&address).map_err(refused)?;
    value(json!({ "scheme": scheme, "address": address }))
}

/// Whether the key at this place is Feresa's own while a page has the keyboard.
#[napi]
pub fn is_feresas_key(code: String, ctrl: bool, shift: bool, alt: bool) -> bool {
    keys::is_feresas(&code, ctrl, shift, alt)
}

#[napi]
pub fn is_same_site(one: String, other: String) -> bool {
    zoom::site(&one) == zoom::site(&other)
}

/// Whether the strictest cookies of one page's site go along from the other.
#[napi]
pub fn are_one_site(one: String, other: String) -> bool {
    address::are_one_site(&one, &other)
}

/// Asks a frame what an update would take from it.
#[napi]
pub fn watch_script() -> &'static str {
    watch::LOOK
}

/// The files the local page in one tab was made from.
#[napi]
pub struct PageFiles {
    files: Arc<Mutex<Files>>,
}

#[napi]
impl PageFiles {
    /// `kept`: of the page's one before.
    #[napi(constructor)]
    pub fn new(kept: Option<Value>) -> Result<Self> {
        let files = kept.map(read).transpose()?.unwrap_or_default();
        let files = Arc::new(Mutex::new(files));
        Ok(Self { files })
    }

    #[napi]
    pub fn keep(&self) -> Result<Value> {
        value(&*lock(&self.files))
    }

    /// Whether the page may read the file, which is then watched. `servers`: those whose path the
    /// owner typed there.
    #[napi]
    pub async fn may_read(&self, address: String, servers: Vec<String>) -> Result<bool> {
        let files = self.files.clone();
        aside(move || {
            let Ok(url) = Url::parse(&address) else {
                return false;
            };
            // The parser drops the name `localhost`, which to the engine is a server like any other.
            if !address.starts_with("file:///") {
                return servers.iter().any(|server| address::is_on(server, &url));
            }
            if !address::stays_on_this_pc(&url) {
                return false;
            }
            let Ok(path) = url.to_file_path() else {
                return false;
            };
            let stamp = changes::stamp(&path);
            lock(&files).read(path, stamp);
            true
        })
        .await
    }

    #[napi]
    pub fn leave(&self) {
        lock(&self.files).leave();
    }

    #[napi]
    pub fn arrive(&self) {
        lock(&self.files).arrive();
    }

    #[napi]
    pub fn stay(&self) {
        lock(&self.files).stay();
    }

    #[napi(getter)]
    pub fn is_empty(&self) -> bool {
        lock(&self.files).is_empty()
    }

    /// Whether one changed and stood still between two looks.
    #[napi]
    pub async fn have_changed(&self) -> Result<bool> {
        let files = self.files.clone();
        aside(move || {
            let paths = lock(&files).paths();
            let stamps = paths.iter().map(|path| changes::stamp(path));
            let found: Vec<_> = paths.iter().cloned().zip(stamps).collect();
            lock(&files).have_changed(&found)
        })
        .await
    }

    /// The page is about to show them. False when it did already.
    #[napi]
    pub fn take_changes(&self) -> bool {
        lock(&self.files).take_changes()
    }
}

/// Whether the file is on this computer, with every link on its way.
#[napi]
pub async fn stays_here(url: String) -> Result<bool> {
    aside(move || Url::parse(&url).is_ok_and(|url| address::stays_on_this_pc(&url))).await
}

/// The ways a page and its frames went, for the downloads that come of them.
#[napi]
pub struct PageTrips {
    trips: Trips,
}

#[napi]
impl PageTrips {
    /// `kept`: of the page's one before.
    #[napi(constructor)]
    pub fn new(kept: Option<Value>) -> Result<Self> {
        let trips = kept.map(read).transpose()?.unwrap_or_default();
        Ok(Self { trips })
    }

    #[napi]
    pub fn keep(&self) -> Result<Value> {
        value(&self.trips)
    }

    #[napi]
    pub fn new_document(&mut self) {
        self.trips.new_document();
    }

    #[napi]
    pub fn has_guest(&mut self) {
        self.trips.has_guest();
    }

    /// `shown`: the page's own address meanwhile.
    #[napi]
    pub fn went(&mut self, id: i64, address: String, posted: bool, is_frames: bool, shown: String) {
        self.trips
            .went(id as u64, &address, posted, is_frames, &shown);
    }

    #[napi]
    pub fn sender(&self, shown: String) -> Option<String> {
        self.trips.sender(shown)
    }

    #[napi]
    pub fn way_to(&self, address: String) -> Result<Value> {
        let way = self.trips.way_to(&address);
        let addresses: Vec<String> = way.addresses.into_iter().map(Into::into).collect();
        value(json!({ "addresses": addresses, "isTop": way.is_top }))
    }
}

/// Each site's zoom, in the file of the browser's folder.
#[napi]
pub struct SiteZooms {
    zooms: Zooms,
    file: PathBuf,
}

#[napi]
impl SiteZooms {
    #[napi(constructor)]
    pub fn new(folder: String) -> Self {
        let file = Path::new(&folder).join("zoom.json");
        let mut zooms = Zooms::default();
        zooms.fill(Zooms::read(&file));
        Self { zooms, file }
    }

    #[napi]
    pub fn of(&self, address: String) -> f64 {
        self.zooms.of(&address)
    }

    /// The next larger or smaller step for the site, which is set to it.
    #[napi]
    pub fn step(&mut self, address: String, larger: bool) {
        let zoom = zoom::step(self.zooms.of(&address), larger);
        self.zooms.set(&address, zoom);
    }

    #[napi]
    pub fn reset(&mut self, address: String) {
        self.zooms.set(&address, 1.0);
    }

    /// Writes what is new.
    #[napi]
    pub fn save(&mut self) -> Result<()> {
        let Some(text) = self.zooms.take_changes() else {
            return Ok(());
        };
        zoom::write(&self.file, &text).map_err(|err| refused(err.to_string()))
    }
}

/// What the owner decided for each site.
#[napi]
pub struct SitePermissions {
    decided: Decided,
}

#[napi]
impl SitePermissions {
    #[napi(constructor)]
    pub fn new(folder: String) -> Self {
        let decided = Decided::read(Path::new(&folder));
        Self { decided }
    }

    #[napi]
    pub fn of(&self, site: String) -> Result<Value> {
        value(self.decided.of(&asks::web_site(&site).map_err(refused)?))
    }

    #[napi]
    pub fn is_allowed(&self, site: String, permission: Value) -> Result<Option<bool>> {
        Ok(self.decided.is_allowed(&site, read(permission)?))
    }

    /// Null lets the site ask again.
    #[napi]
    pub fn set(&mut self, site: String, permission: Value, allowed: Option<bool>) -> Result<()> {
        let site = asks::web_site(&site).map_err(refused)?;
        let kept = self.decided.set(&site, read(permission)?, allowed);
        kept.map_err(|_| refused("The choice could not be kept."))
    }
}

/// What of a site is an ad.
#[napi]
pub struct AdBlock {
    ads: Arc<Ads>,
}

#[napi]
impl AdBlock {
    #[napi(constructor)]
    pub fn new(folder: String) -> Self {
        let ads = Arc::new(Ads::new(Path::new(&folder)));
        Self { ads }
    }

    #[napi]
    pub async fn load(&self) -> Result<()> {
        let ads = self.ads.clone();
        aside(move || ads.load()).await
    }

    #[napi]
    pub fn due(&self) -> Result<Value> {
        let due = self.ads.due().into_iter();
        value(due.map(|list| (list.name, list.url)).collect::<Vec<_>>())
    }

    #[napi]
    pub async fn keep(&self, name: String, text: String) -> Result<bool> {
        let ads = self.ads.clone();
        let kept = aside(move || ads.keep(&name, &text)).await?;
        kept.map_err(|err| refused(err.to_string()))
    }

    #[napi]
    pub fn is_on(&self, page: String) -> Option<bool> {
        self.ads.is_on(&page)
    }

    #[napi]
    pub fn set(&self, page: String, on: bool) -> Result<()> {
        let kept = self.ads.set(&page, on);
        kept.map_err(|_| refused("The choice could not be kept."))
    }

    #[napi]
    pub fn blocks(&self, address: String, page: String, from: String, kind: String) -> bool {
        self.ads.blocks(&address, &page, &from, &kind)
    }

    #[napi]
    pub fn style(&self, address: String, page: String) -> Option<String> {
        self.ads.style(&address, &page)
    }

    #[napi]
    pub fn script(&self, address: String, page: String) -> Option<String> {
        self.ads.script(&address, &page)
    }

    #[napi]
    pub fn special(&self, address: String, page: String) -> Result<Value> {
        value(self.ads.special(&address, &page))
    }
}

type Answers = Arc<Mutex<Vec<Value>>>;

/// What a page waits for. Dropped without an answer it is a no.
struct Ticket {
    number: u32,
    allow: bool,
    answers: Answers,
}

impl Waits for Ticket {
    fn is(mut self, allow: bool) {
        self.allow = allow;
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let answer = json!({ "ticket": self.number, "allow": self.allow });
        lock(&self.answers).push(answer);
    }
}

#[derive(Deserialize)]
struct WantedFile {
    path: String,
    folder: bool,
    writes: bool,
}

#[derive(Deserialize)]
struct Wanted {
    page: String,
    site: String,
    permission: Option<Permission>,
    scheme: Option<String>,
    file: Option<WantedFile>,
    #[serde(rename = "byOwner")]
    by_owner: bool,
}

/// What pages ask the owner for. `take_answers` has every ticket that is decided.
#[napi]
pub struct PageAsks {
    asks: Asks<Ticket>,
    answers: Answers,
}

#[napi]
impl PageAsks {
    /// `kept`: of the one before, whose tickets are answered here from now on.
    #[napi(constructor)]
    pub fn new(kept: Option<Value>) -> Result<Self> {
        let answers = Answers::default();
        let waits = |number| Ticket {
            number,
            allow: false,
            answers: answers.clone(),
        };
        let asks = match kept {
            Some(kept) => Asks::from_kept(read::<Kept<u32>>(kept)?, waits),
            None => Asks::default(),
        };
        Ok(Self { asks, answers })
    }

    #[napi]
    pub fn keep(&self) -> Result<Value> {
        value(self.asks.keep(|ticket| ticket.number))
    }

    /// The ask to show, if the owner is to see one.
    #[napi]
    pub fn add(&mut self, wanted: Value, ticket: u32) -> Result<Value> {
        let wanted: Wanted = read(wanted)?;
        let wish = match (wanted.permission, wanted.scheme, wanted.file) {
            (Some(permission), ..) => Wish::Permission { permission },
            (None, Some(scheme), _) => Wish::Program { scheme },
            (None, None, Some(file)) => Wish::File {
                path: file.path,
                folder: file.folder,
                writes: file.writes,
            },
            (None, None, None) => return Err(refused("Nothing is asked for.")),
        };
        let answer = Ticket {
            number: ticket,
            allow: false,
            answers: self.answers.clone(),
        };
        let (page, site) = (wanted.page, wanted.site);
        value(self.asks.add(&page, site, wish, wanted.by_owner, answer))
    }

    #[napi]
    pub fn answer(&mut self, id: i64, allow: bool) {
        self.asks.answer(id as u64, allow);
    }

    /// The asks that ended with the page's document.
    #[napi]
    pub fn end(&mut self, page: String) -> Vec<i64> {
        self.asks
            .end(&page)
            .into_iter()
            .map(|id| id as i64)
            .collect()
    }

    #[napi]
    pub fn take_answers(&mut self) -> Vec<Value> {
        std::mem::take(&mut *lock(&self.answers))
    }
}
