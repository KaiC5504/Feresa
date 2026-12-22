//! One version of the file on its way: what every connection of it does.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read};
use std::os::windows::fs::FileExt;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::thread::JoinHandle;
use std::time::Duration;

use tauri::Url;
use ureq::Agent;

use super::ask::{self, Check, Trouble};
use super::files::{self, Files, Side, patiently};
use super::plan::{Plan, SMALLEST};
use super::run::Event;
use super::{Cookies, Request, lock};

const BUFFER: usize = 128 * 1024;
// A part is halved while one buffer of it may be on its way to the disk.
const _: () = assert!(BUFFER as u64 <= SMALLEST);

/// For the save at a pause, which the owner waits for.
const LAST_PATIENCE: Duration = Duration::from_secs(2);

/// How a connection ended.
pub enum Outcome {
    /// Its part is whole, or another connection took it.
    Finished,
    Lost,
    Refused,
    Busy(Option<Duration>),
    Error(u16),
    /// An address the server sent on to no longer answers; the first one has to be asked again.
    Moved,
    Changed,
    /// The whole file in place of its part.
    NoPart,
    Disk(io::Error),
}

/// One version of the file on its way, shared by its connections.
pub struct Round {
    request: Request,
    cookies: Arc<dyn Cookies>,
    /// Where the server last sent a connection on to.
    address: Mutex<Url>,
    check: Check,
    size: u64,
    files: Files,
    pub sheet: Mutex<Sheet>,
    /// Never without one whose bytes are counted.
    sources: Mutex<Vec<String>>,
    /// Gone once the round is stopped, and nothing is written after that.
    data: RwLock<Option<File>>,
    saved: Mutex<Saved>,
}

struct Saved {
    /// What the side file on the disk says.
    left: Vec<(u64, u64)>,
    /// The download is over, and nothing may write a side file after that.
    over: bool,
}

pub struct Sheet {
    pub plan: Plan,
    /// Connections that are receiving.
    pub open: usize,
}

/// One connection that is receiving, until it is dropped.
struct Open<'a>(&'a Round);

impl Drop for Open<'_> {
    fn drop(&mut self) {
        lock(&self.0.sheet).open -= 1;
    }
}

impl Round {
    pub fn new(
        request: Request,
        cookies: Arc<dyn Cookies>,
        check: Check,
        files: Files,
        data: File,
        plan: Plan,
        sources: Vec<String>,
    ) -> Round {
        let saved = Saved {
            left: plan.left(),
            over: false,
        };
        Round {
            saved: Mutex::new(saved),
            address: Mutex::new(request.url.clone()),
            size: request.size,
            request,
            cookies,
            check,
            files,
            sheet: Mutex::new(Sheet { plan, open: 0 }),
            sources: Mutex::new(sources),
            data: RwLock::new(Some(data)),
        }
    }

    pub fn received(&self) -> u64 {
        self.size - lock(&self.sheet).plan.bytes_left()
    }

    pub fn sources(&self) -> Vec<String> {
        lock(&self.sources).clone()
    }

    pub fn work(&self, worker: u64, place: u64, agent: &Agent, events: &Sender<Event>) -> Outcome {
        let address = lock(&self.address).clone();
        let check = &self.check;
        let asked = ask::from(agent, &self.request, &*self.cookies, &address, place, check);
        let right = asked.and_then(|(reached, response)| {
            ask::judge(&response, place, self.size, check)?;
            Ok((reached, response))
        });
        let (reached, response) = match right {
            Ok(right) => right,
            Err(Trouble::Refused) => return Outcome::Refused,
            Err(Trouble::Busy(wait)) => return Outcome::Busy(wait),
            Err(Trouble::NoCookies) => return Outcome::Lost,
            Err(Trouble::Lost | Trouble::Unusable) => {
                return self.not_from(&address, Outcome::Lost);
            }
            Err(Trouble::NoPart) => return Outcome::NoPart,
            Err(Trouble::Changed) => return self.not_from(&address, Outcome::Changed),
            Err(Trouble::Answered(status)) => {
                return self.not_from(&address, Outcome::Error(status));
            }
        };
        let open = {
            let mut sheet = lock(&self.sheet);
            sheet.open += 1;
            sheet.open
        };
        let _open = Open(self);
        let _ = events.send(Event::Opened(worker, open));
        files::add_source(&mut lock(&self.sources), &reached);
        *lock(&self.address) = reached;
        self.receive(worker, place, response.into_body().into_reader())
            .unwrap_or_else(Outcome::Disk)
    }

    /// A signed address runs out while the one that led to it still works.
    fn not_from(&self, asked: &Url, outcome: Outcome) -> Outcome {
        if *asked == self.request.url {
            return outcome;
        }
        let mut address = lock(&self.address);
        if *address == *asked {
            *address = self.request.url.clone();
        }
        Outcome::Moved
    }

    pub fn receive(&self, worker: u64, mut place: u64, mut body: impl Read) -> io::Result<Outcome> {
        let mut buffer = vec![0; BUFFER];
        loop {
            let Some(room) = lock(&self.sheet).plan.room(worker) else {
                return Ok(Outcome::Finished);
            };
            let most = room.min(BUFFER as u64) as usize;
            let read = match body.read(&mut buffer[..most]) {
                Ok(0) | Err(_) => return Ok(Outcome::Lost),
                Ok(read) => read,
            };
            let data = self.data.read().unwrap_or_else(PoisonError::into_inner);
            let Some(file) = &*data else {
                return Ok(Outcome::Finished);
            };
            // The part can have become shorter, or another's, while this waited.
            let Some(room) = lock(&self.sheet).plan.room(worker) else {
                return Ok(Outcome::Finished);
            };
            let bytes = &buffer[..read.min(room as usize)];
            write_all_at(file, bytes, place)?;
            place += bytes.len() as u64;
            lock(&self.sheet).plan.wrote(worker, bytes.len() as u64);
        }
    }

    /// Ends every connection and closes the data. A thread that still waits for its server is left
    /// behind, since Windows does not wake it: it finds the data gone and touches nothing.
    pub fn stop(&self, workers: HashMap<u64, Agent>) {
        *self.data.write().unwrap_or_else(PoisonError::into_inner) = None;
        for agent in workers.into_values() {
            agent.shutdown();
        }
    }

    /// Writes down what is left. The places are read before the data is flushed, so the side file
    /// never counts bytes a power cut could take.
    pub fn save(&self, side: &Side, patience: Duration) -> io::Result<()> {
        let left = lock(&self.sheet).plan.left();
        let side = Side {
            left,
            // Read after the places, so that every byte counted has its source here.
            sources: self.sources(),
            ..side.clone()
        };
        self.files.open()?.sync_data()?;
        patiently(patience, || {
            let mut saved = lock(&self.saved);
            if saved.over {
                return Err(io::ErrorKind::Interrupted.into());
            }
            self.files.save(&side)?;
            saved.left = side.left.clone();
            Ok(())
        })
    }

    /// Nothing writes the side file after this, not even a save that waits for a scanner.
    pub fn end_saving(&self) {
        lock(&self.saved).over = true;
    }

    /// Saves for the last time and says what the side file has now, which is older when somebody
    /// holds it for too long.
    pub fn save_last(&self, side: &Side, beside: Option<JoinHandle<()>>) -> Vec<(u64, u64)> {
        self.end_saving();
        if let Some(beside) = beside {
            let _ = beside.join();
        }
        lock(&self.saved).over = false;
        let _ = self.save(side, LAST_PATIENCE);
        lock(&self.saved).left.clone()
    }
}

fn write_all_at(file: &File, mut bytes: &[u8], mut place: u64) -> io::Result<()> {
    while !bytes.is_empty() {
        match file.seek_write(bytes, place)? {
            0 => return Err(io::ErrorKind::WriteZero.into()),
            written => {
                bytes = &bytes[written..];
                place += written as u64;
            }
        }
    }
    Ok(())
}
