//! One download: who has it, and how far it is.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use url::Url;

use super::kept::{Change, Known};
use super::trial::Trial;
use super::{Browsers, Download, Fast, Next, Shown};
use crate::browser::address::told;

const SPEED_OVER: Duration = Duration::from_secs(3);

pub enum Engine {
    /// It has no name yet.
    Starting,
    Browser(Box<dyn Browsers>, Option<Trial>),
    Fast(Box<dyn Fast>),
    /// Its files wait in the folder, and nothing works on them.
    Left,
    /// The browser is done with the file, which moves to its name. True once somebody held it for so
    /// long that it can wait for the next start as well.
    Moving(bool),
    Over,
}

pub struct Entry {
    pub page: String,
    /// The page whose window the browser downloads it for.
    pub host: String,
    pub url: String,
    /// Where the fast downloader could ask for it, the best first.
    pub addresses: Vec<Url>,
    /// The page that started it, when it is known which did.
    pub from: Option<String>,
    pub is_top: bool,
    pub path: PathBuf,
    /// The folder the browser writes it in.
    pub work: PathBuf,
    pub engine: Engine,
    /// Reports of any other try are old.
    pub run: u64,
    pub state: Shown,
    pub received: u64,
    pub total: Option<u64>,
    /// What the browser had when the other took over, so that the interface sees no step back.
    pub had: u64,
    /// What the fast one said last.
    pub fast: u64,
    pub seen: VecDeque<(Instant, u64)>,
    pub told: Option<Instant>,
    /// When the browser's first bytes came, and how many, to know its speed without the fast one.
    pub first: Option<(Instant, u64)>,
    /// A trial showed that the browser's is the better one.
    pub tried: bool,
}

impl Entry {
    pub fn new(url: String, path: PathBuf, engine: Engine, state: Shown) -> Self {
        Self {
            page: String::new(),
            host: String::new(),
            url,
            addresses: Vec::new(),
            from: None,
            path,
            work: PathBuf::new(),
            engine,
            run: 0,
            state,
            received: 0,
            total: None,
            had: 0,
            fast: 0,
            seen: VecDeque::new(),
            told: None,
            first: None,
            tried: false,
            is_top: false,
        }
    }

    pub fn read_total(&mut self) -> Option<Next> {
        let Engine::Browser(own, _) = &self.engine else {
            return None;
        };
        let total = own.total()?;
        let is_new = self.total.replace(total).is_none();
        is_new.then(|| Next::NoteTotal(self.work.clone(), total))
    }

    /// The browser has nothing more to fetch: it checks the file, or waits for the owner.
    pub fn has_every_byte(&self) -> bool {
        let (Engine::Browser(own, _), Some(total)) = (&self.engine, self.total) else {
            return false;
        };
        own.has_finished() || own.received().max(self.received) >= total
    }

    pub fn refusal(&self) -> Option<String> {
        match &self.engine {
            Engine::Browser(own, _) => own.refusal(),
            _ => None,
        }
    }

    pub fn is_unfinished(&self) -> bool {
        matches!(self.state, Shown::Running | Shown::Paused)
    }

    pub fn outlives_feresa(&self) -> bool {
        matches!(self.engine, Engine::Fast(_) | Engine::Left)
    }

    pub fn name(&self) -> String {
        let name = self.path.file_name().unwrap_or_default();
        name.to_string_lossy().into()
    }

    /// Has the record know it as it is now.
    pub fn kept(&self, id: &str, finished: bool) -> Next {
        let is_whole = matches!(self.engine, Engine::Moving(_));
        Next::Record(Change::Keep(Known {
            id: id.into(),
            page: self.page.clone(),
            path: self.path.clone(),
            from: site_of(self.from.as_deref()).filter(|_| !finished),
            is_top: self.is_top && !finished,
            goes_on: !finished && (is_whole || self.outlives_feresa()),
            finished,
            at: 0,
        }))
    }

    /// The address of the page that started it.
    pub fn starter(&self) -> Option<Url> {
        Url::parse(self.from.as_deref()?).ok()
    }

    pub fn shown(&self, id: &str, speed: Option<u64>) -> Download {
        Download {
            id: id.into(),
            page: self.page.clone(),
            url: told(self.url.clone()),
            path: self.path.to_string_lossy().into(),
            received: self.received,
            total: self.total,
            speed: speed.filter(|_| self.state == Shown::Running),
            state: self.state,
            resumes: self.is_unfinished() && self.outlives_feresa(),
        }
    }

    /// Bytes a second over the last few seconds.
    pub fn measure(&mut self) -> u64 {
        let now = Instant::now();
        self.seen.push_back((now, self.received));
        while self.seen.len() > 2 && now - self.seen[1].0 >= SPEED_OVER {
            self.seen.pop_front();
        }
        let (since, before) = self.seen[0];
        let seconds = (now - since).as_secs_f64();
        if seconds < 0.1 {
            return 0;
        }
        (self.received.saturating_sub(before) as f64 / seconds) as u64
    }
}

/// Its address can say more than a file on the disk should.
fn site_of(page: Option<&str>) -> Option<String> {
    let site = Url::parse(page?).ok()?.origin();
    site.is_tuple().then(|| site.ascii_serialization())
}
