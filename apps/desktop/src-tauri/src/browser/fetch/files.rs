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
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::UI::Shell::{AttachmentServices, IAttachmentExecute};
use windows::core::PCWSTR;
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_IO_PENDING, ERROR_LOCK_VIOLATION,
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

/// A virus scanner that looks at the file can keep it this long.
const TRIES: u32 = 40;
const TRY_EVERY: Duration = Duration::from_millis(250);

/// The longest address Windows takes as a file's source.
const LONGEST_SOURCE: usize = 2083;

/// What another Feresa needs to go on with a download.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Side {
    pub url: String,
    pub referer: Option<String>,
    pub user_agent: String,
    pub size: u64,
    pub check: Option<Check>,
    /// The bytes still to fetch, from and to. Never one that is not on the disk yet.
    pub left: Vec<(u64, u64)>,
}

impl Side {
    pub fn new(request: &Request, check: Option<Check>) -> Self {
        Side {
            url: request.url.to_string(),
            referer: request.referer.clone(),
            user_agent: request.user_agent.clone(),
            size: request.size,
            check,
            left: vec![(0, request.size)],
        }
    }

    pub fn received(&self) -> u64 {
        let left: u64 = self.left.iter().map(|(place, end)| end - place).sum();
        self.size - left
    }

    /// Nothing received so far can be used.
    pub fn void(&mut self) {
        self.check = None;
        self.left = vec![(0, self.size)];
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

    fn side(&self) -> PathBuf {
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
        patiently(4, || {
            let file = self.open()?;
            claim(&file)?;
            Ok(file)
        })
    }

    /// The same without a way to write, so that the file can be scanned and moved meanwhile.
    pub fn claim_unwritten(&self) -> io::Result<File> {
        patiently(4, || {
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

    /// Moves in whole, so a power cut leaves the last one or this one.
    pub fn save(&self, side: &Side) -> io::Result<()> {
        let path = self.side();
        let temp = with_ending(&path, ".tmp");
        let mut file = File::create(&temp)?;
        file.write_all(&serde_json::to_vec(side)?)?;
        file.sync_all()?;
        drop(file);
        fs::rename(temp, path)
    }

    fn load(&self) -> Option<Side> {
        serde_json::from_slice(&fs::read(self.side()).ok()?).ok()
    }

    /// Does nothing while a Feresa works on it.
    pub fn remove(&self) {
        if self.in_use() {
            return;
        }
        let side = self.side();
        for path in [self.part(), side.clone(), with_ending(&side, ".tmp")] {
            let removed = patiently(4, || match fs::remove_file(&path) {
                Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
                removed => removed,
            });
            // Someone still has the data, so what describes it stays too.
            if removed.is_err() {
                return;
            }
        }
    }

    pub fn remove_side(&self) {
        let _ = patiently(4, || fs::remove_file(self.side()));
    }

    /// Gives the data its real name, or the next free number of it.
    pub fn take_name(&self) -> io::Result<PathBuf> {
        let part = wide(self.part());
        patiently(TRIES, || {
            for number in 0.. {
                let path = numbered(&self.target, number);
                // SAFETY: both paths end with a zero and outlive the call.
                let moved = unsafe {
                    MoveFileExW(part.as_ptr(), wide(&path).as_ptr(), MOVEFILE_WRITE_THROUGH)
                };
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
            let files = Files::of(folder.join(name.strip_suffix(SIDE)?));
            if files.in_use() {
                return None;
            }
            let mut side = files.load()?;
            let data = fs::metadata(files.part()).map(|part| part.len()).ok();
            if side.left.is_empty() && data.is_none() {
                // The file got its name just before Feresa closed.
                files.remove_side();
                return None;
            }
            if data != Some(side.size) || Plan::from_left(&side.left, side.size).is_none() {
                side.void();
            }
            Some((files, side))
        })
        .collect()
}

/// Scans the file and marks it as downloaded; false when Windows refuses it.
pub type Mark = fn(part: &Path, name: &str, source: &str) -> bool;

pub fn mark(part: &Path, name: &str, source: &str) -> bool {
    let source = if source.len() > LONGEST_SOURCE {
        "about:internet"
    } else {
        source
    };
    // SAFETY: COM is set up on this thread for exactly as long as it is used, and every string ends
    // with a zero and outlives the calls.
    unsafe {
        let ready = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let marked = patiently(4, || mark_once(part, name, source));
        if ready {
            CoUninitialize();
        }
        marked.is_ok()
    }
}

/// # Safety
/// COM has to be set up on this thread.
unsafe fn mark_once(part: &Path, name: &str, source: &str) -> windows::core::Result<()> {
    let [part, name, source] = [wide(part), wide(name), wide(source)];
    // SAFETY: the caller set up COM, and the strings end with a zero and outlive the calls.
    unsafe {
        let attachment: IAttachmentExecute =
            CoCreateInstance(&AttachmentServices, None, CLSCTX_INPROC_SERVER)?;
        attachment.SetLocalPath(PCWSTR(part.as_ptr()))?;
        attachment.SetFileName(PCWSTR(name.as_ptr()))?;
        attachment.SetSource(PCWSTR(source.as_ptr()))?;
        attachment.Save()
    }
}

fn patiently<T, E>(tries: u32, mut attempt: impl FnMut() -> Result<T, E>) -> Result<T, E> {
    for _ in 1..tries {
        if let Ok(done) = attempt() {
            return Ok(done);
        }
        thread::sleep(TRY_EVERY);
    }
    attempt()
}

fn with_ending(path: &Path, ending: &str) -> PathBuf {
    let mut path = path.as_os_str().to_owned();
    path.push(ending);
    path.into()
}

/// `setup.zip`, `setup (1).zip`, `setup (2).zip`.
fn numbered(path: &Path, number: u32) -> PathBuf {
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
