//! The files of a download: the data in `<name>.part`, what is left to fetch in `<name>.part.json`,
//! and the finished file.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::Url;
use windows::Win32::System::Com::Urlmon::{CoInternetCreateSecurityManager, URLZONE_INTERNET};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::UI::Shell::{AttachmentServices, IAttachmentExecute};
use windows::core::PCWSTR;
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_IO_PENDING,
    ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, ERROR_USER_MAPPED_FILE,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDiskFreeSpaceExW,
    LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx, MOVEFILE_WRITE_THROUGH,
    MoveFileExW,
};
use windows_sys::Win32::System::IO::{DeviceIoControl, OVERLAPPED};
use windows_sys::Win32::System::Ioctl::{FILE_SET_SPARSE_BUFFER, FSCTL_SET_SPARSE};

use super::Request;
use super::ask::Check;
use super::plan::Plan;

const PART: &str = ".part";
const SIDE: &str = ".part.json";
const TEMP: &str = ".tmp";

/// What Windows takes for one name, and for a whole path where it does not take long ones, as when
/// it scans a file.
const LONGEST_NAME: usize = 255;
const LONGEST_PATH: usize = 259;
/// For ` (12)`, when the name is taken.
const NUMBER: usize = 5;

/// A virus scanner that looks at the file can keep it this long.
pub const PATIENCE: Duration = Duration::from_secs(10);
const SHORT_PATIENCE: Duration = Duration::from_secs(1);
pub const TRY_EVERY: Duration = Duration::from_millis(250);

/// The longest address Windows takes as a file's source.
const LONGEST_SOURCE: usize = 2083;
/// A server that sends every part from another site would grow the side file without end.
const MOST_SOURCES: usize = 32;
/// Stands for any address out there.
const ANYWHERE: &str = "about:internet";

/// What another Feresa needs to go on with a download.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Side {
    pub url: String,
    pub referer: Option<String>,
    pub user_agent: String,
    pub size: u64,
    pub check: Option<Check>,
    /// The file's type, as in `application/zip`.
    pub kind: Option<String>,
    /// The bytes still to fetch, from and to. Never one that is not on the disk yet.
    pub left: Vec<(u64, u64)>,
    /// The addresses that sent what is here, one for each site.
    #[serde(default)]
    pub sources: Vec<String>,
}

impl Side {
    pub fn new(request: &Request, check: Option<Check>, kind: Option<String>) -> Self {
        Side {
            url: request.url.to_string(),
            referer: request.referer.clone(),
            user_agent: request.user_agent.clone(),
            size: request.size,
            check,
            kind,
            left: vec![(0, request.size)],
            sources: Vec::new(),
        }
    }

    pub fn comes_from(&mut self, address: &Url) {
        add_source(&mut self.sources, address);
    }

    pub fn received(&self) -> u64 {
        let left: u64 = self.left.iter().map(|(place, end)| end - place).sum();
        self.size - left
    }

    /// Nothing received so far can be used.
    pub fn void(&mut self) {
        self.check = None;
        self.left = vec![(0, self.size)];
        self.sources.clear();
    }
}

pub fn add_source(sources: &mut Vec<String>, address: &Url) {
    let site = address.origin();
    let is_its = |known: &String| Url::parse(known).is_ok_and(|known| known.origin() == site);
    if sources.iter().any(is_its) {
        return;
    }
    if sources.len() < MOST_SOURCES {
        sources.push(address.to_string());
    } else if sources.len() == MOST_SOURCES {
        sources.push(ANYWHERE.into());
    }
}

#[derive(Clone, Debug)]
pub struct Files {
    pub target: PathBuf,
}

impl Files {
    pub fn of(target: PathBuf) -> Self {
        Files { target }
    }

    /// Whether the working files fit too, whose names are longer.
    pub fn fit(target: &Path) -> bool {
        let units = |text: &OsStr| text.encode_wide().count();
        let name = units(target.file_name().unwrap_or_default());
        let path = std::path::absolute(target).unwrap_or_else(|_| target.to_owned());
        name + NUMBER + SIDE.len() + TEMP.len() <= LONGEST_NAME
            && units(path.as_os_str()) + NUMBER + PART.len() <= LONGEST_PATH
    }

    /// Takes the name for a new download, or the next free number of it.
    pub fn reserve(target: &Path) -> io::Result<Files> {
        for number in 0.. {
            let files = Files::of(numbered(target, number));
            if files.target.exists() || files.side().exists() {
                continue;
            }
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(files.part())
            {
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err),
                Ok(_) => return Ok(files),
            }
        }
        unreachable!("some number is free")
    }

    pub fn part(&self) -> PathBuf {
        with_ending(&self.target, PART)
    }

    pub fn side(&self) -> PathBuf {
        with_ending(&self.target, SIDE)
    }

    /// Others may read and write the file meanwhile, but not move or delete it.
    pub fn open(&self) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(self.part())
    }

    /// Opens the data and keeps every other Feresa, and `left_in`, away from it until this closes;
    /// `WouldBlock` when another has it.
    pub fn claim(&self) -> io::Result<File> {
        patiently(SHORT_PATIENCE, || {
            let file = self.open()?;
            claim(&file)?;
            Ok(file)
        })
    }

    /// The same without a way to write, so that the file can be scanned and moved meanwhile.
    pub fn claim_unwritten(&self) -> io::Result<File> {
        patiently(SHORT_PATIENCE, || {
            let file = self.open_unwritten()?;
            claim(&file)?;
            Ok(file)
        })
    }

    fn open_unwritten(&self) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .open(self.part())
    }

    fn in_use(&self) -> bool {
        self.open_unwritten()
            .is_ok_and(|file| claim(&file).is_err())
    }

    /// Moves in whole, so a power cut leaves the last one or this one. Fails at once when someone
    /// holds the side file; `held` tells.
    pub fn save(&self, side: &Side) -> io::Result<()> {
        let path = self.side();
        let temp = with_ending(&path, TEMP);
        let mut file = File::create(&temp)?;
        file.write_all(&serde_json::to_vec(side)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, &path)
    }

    /// What the side file says is left, checked against the data as it is now.
    pub fn load(&self) -> io::Result<Side> {
        let text = patiently(SHORT_PATIENCE, || fs::read(self.side()))?;
        let mut side: Side = serde_json::from_slice(&text)?;
        let data = fs::metadata(self.part()).map(|part| part.len()).ok();
        let named = side.left.is_empty() && data.is_none();
        let possible = Plan::from_left(&side.left, side.size).is_some();
        if !named && (data != Some(side.size) || !possible) {
            side.void();
        }
        Ok(side)
    }

    /// Waits a moment for whoever has the files; false when a Feresa still works on them.
    pub fn remove(&self) -> bool {
        // Held until the end, so that nobody goes on with them meanwhile.
        let _held = match self.claim_unwritten() {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return false,
            held => held,
        };
        let side = self.side();
        [self.part(), side.clone(), with_ending(&side, TEMP)]
            .iter()
            .all(|path| {
                // Without the data gone, what describes it stays too.
                let removed = patiently(PATIENCE, || fs::remove_file(path));
                removed.is_ok() || !path.exists()
            })
    }

    pub fn remove_side(&self) {
        let _ = patiently(SHORT_PATIENCE, || fs::remove_file(self.side()));
    }

    /// Whether the disk has room for this many more bytes. A disk that does not say has.
    pub fn have_room_for(target: &Path, bytes: u64) -> bool {
        let Some(folder) = target.parent() else {
            return true;
        };
        let mut free = 0;
        // SAFETY: the path ends with a zero and `free` is a valid place for the answer.
        let known = unsafe {
            GetDiskFreeSpaceExW(
                wide(folder.join("")).as_ptr(),
                &mut free,
                null_mut(),
                null_mut(),
            )
        };
        known == 0 || free >= bytes
    }
}

/// Moves a finished file to its name, or the next free number of it. Never over another file.
pub fn move_into_place(file: &Path, target: &Path) -> io::Result<PathBuf> {
    let from = wide(file);
    patiently(PATIENCE, || {
        for number in 0.. {
            let path = numbered(target, number);
            // SAFETY: both paths end with a zero and outlive the call.
            let moved =
                unsafe { MoveFileExW(from.as_ptr(), wide(&path).as_ptr(), MOVEFILE_WRITE_THROUGH) };
            if moved != 0 {
                return Ok(path);
            }
            let err = io::Error::last_os_error();
            let taken = [ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS];
            if !taken.contains(&(err.raw_os_error().unwrap_or_default() as u32)) {
                return Err(err);
            }
        }
        unreachable!("some number is free")
    })
}

/// Locks one byte that no file reaches, which holds up nobody who reads or writes the data. Windows
/// lets go of it with the handle, also when Feresa is killed.
fn claim(file: &File) -> io::Result<()> {
    let mut place = OVERLAPPED::default();
    place.Anonymous.Anonymous.Offset = u32::MAX - 1;
    place.Anonymous.Anonymous.OffsetHigh = i32::MAX as u32;
    // SAFETY: the handle is open, and it is not an asynchronous one, so the call is over with
    // `place` when it returns.
    let locked = unsafe {
        LockFileEx(
            file.as_raw_handle(),
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            1,
            0,
            &mut place,
        )
    };
    if locked != 0 {
        return Ok(());
    }
    let err = io::Error::last_os_error();
    Err(match err.raw_os_error().unwrap_or_default() as u32 {
        ERROR_LOCK_VIOLATION | ERROR_IO_PENDING => io::ErrorKind::WouldBlock.into(),
        _ => err,
    })
}

/// Gives an empty file its full size. It is sparse, or Windows would fill everything
/// before the last part with zeros at that part's first byte, which takes seconds for a big file.
pub fn lay_out(file: &File, size: u64) -> io::Result<()> {
    set_sparse(file, true);
    file.set_len(size)
}

/// Only a disk that knows sparse files does this, and the download works without.
pub fn set_sparse(file: &File, sparse: bool) {
    let wanted = FILE_SET_SPARSE_BUFFER { SetSparse: sparse };
    let mut returned = 0;
    // SAFETY: the handle is open, and the buffer has the size given and outlives the call.
    unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_SET_SPARSE,
            (&raw const wanted).cast(),
            size_of_val(&wanted) as u32,
            null_mut(),
            0,
            &mut returned,
            null_mut(),
        );
    }
}

/// The downloads in a folder that nobody works on.
pub fn left_in(folder: &Path) -> Vec<(Files, Side)> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let name = name.strip_suffix(SIDE).filter(|name| !name.is_empty())?;
            let files = Files::of(folder.join(name));
            if files.in_use() {
                return None;
            }
            let side = files.load().ok()?;
            if side.left.is_empty() && !files.part().exists() {
                // The file got its name just before Feresa closed.
                files.remove_side();
                return None;
            }
            Some((files, side))
        })
        .collect()
}

/// Scans the file and marks it as downloaded.
pub type Mark = fn(part: &Path, name: &str, sources: &[String]) -> Marked;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Marked {
    Fine,
    Refused,
    /// Windows never got to look at it.
    Unchecked,
}

pub fn mark(part: &Path, name: &str, sources: &[String]) -> Marked {
    // SAFETY: COM is set up on this thread for exactly as long as it is used.
    unsafe {
        let ready = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let source = least_trusted(sources);
        let mut marked = mark_once(part, name, source);
        for _ in 0..3 {
            if marked == Marked::Fine {
                break;
            }
            thread::sleep(TRY_EVERY);
            marked = mark_once(part, name, source);
        }
        if ready {
            CoUninitialize();
        }
        marked
    }
}

/// Windows warns about a file by the zone of its address, and only one address can be told.
///
/// # Safety
/// COM has to be set up on this thread.
unsafe fn least_trusted(sources: &[String]) -> &str {
    let mut manager = None;
    // SAFETY: the caller set up COM, and `manager` is a valid place for the answer.
    let _ = unsafe { CoInternetCreateSecurityManager(None, &mut manager, 0) };
    let zone = |source: &str| {
        let mut zone = URLZONE_INTERNET.0 as u32;
        if let Some(manager) = &manager {
            let source = wide(source);
            // SAFETY: the text ends with a zero, and both outlive the call.
            let known = unsafe { manager.MapUrlToZone(PCWSTR(source.as_ptr()), &mut zone, 0) };
            if known.is_err() {
                return URLZONE_INTERNET.0 as u32;
            }
        }
        zone
    };
    let sources = sources.iter().map(|source| {
        // Windows takes a name it cannot read for one of the owner's own network.
        if source.len() > LONGEST_SOURCE || Url::parse(source).is_err() {
            ANYWHERE
        } else {
            source
        }
    });
    sources
        .max_by_key(|source| zone(source))
        .unwrap_or(ANYWHERE)
}

/// # Safety
/// COM has to be set up on this thread.
unsafe fn mark_once(part: &Path, name: &str, source: &str) -> Marked {
    let [part, name, source] = [wide(part), wide(name), wide(source)];
    // SAFETY: the caller set up COM, and the strings end with a zero and outlive the calls.
    let told = unsafe {
        CoCreateInstance(&AttachmentServices, None, CLSCTX_INPROC_SERVER).and_then(
            |attachment: IAttachmentExecute| {
                attachment.SetLocalPath(PCWSTR(part.as_ptr()))?;
                attachment.SetFileName(PCWSTR(name.as_ptr()))?;
                attachment.SetSource(PCWSTR(source.as_ptr()))?;
                Ok(attachment)
            },
        )
    };
    let Ok(attachment) = told else {
        return Marked::Unchecked;
    };
    // SAFETY: as above.
    match unsafe { attachment.Save() } {
        Ok(()) => Marked::Fine,
        Err(_) => Marked::Refused,
    }
}

/// Tries again while someone else has the file. Counts time and not attempts, since on a busy
/// disk one attempt can take a second.
pub fn patiently<T>(time: Duration, mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let begun = Instant::now();
    while begun.elapsed() < time {
        match attempt() {
            Err(err) if held(&err) => thread::sleep(TRY_EVERY),
            done => return done,
        }
    }
    attempt()
}

pub fn held(err: &io::Error) -> bool {
    // A file that is being deleted or replaced also says "access denied".
    let codes = [
        ERROR_ACCESS_DENIED,
        ERROR_SHARING_VIOLATION,
        ERROR_LOCK_VIOLATION,
        ERROR_USER_MAPPED_FILE,
    ];
    let code = err.raw_os_error().unwrap_or_default() as u32;
    err.kind() == io::ErrorKind::WouldBlock || codes.contains(&code)
}

pub fn with_ending(path: &Path, ending: &str) -> PathBuf {
    let mut path = path.as_os_str().to_owned();
    path.push(ending);
    path.into()
}

/// `setup.zip`, `setup (1).zip`, `setup (2).zip`.
pub fn numbered(path: &Path, number: u32) -> PathBuf {
    if number == 0 {
        return path.to_owned();
    }
    let mut name = path.file_stem().unwrap_or_default().to_owned();
    name.push(format!(" ({number})"));
    if let Some(extension) = path.extension() {
        name.push(".");
        name.push(extension);
    }
    path.with_file_name(name)
}

pub fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}
