//! When the sign-ins are read, saved and cleared. The files wait for the disk on other threads, one
//! save at a time for each.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::cookies::{self, Cookie, Kept};

const COPY_EVERY: Duration = Duration::from_secs(30 * 60);
/// The browser writes its cookies to the disk every half minute.
const WRITTEN_AFTER: Duration = Duration::from_secs(60);

/// The program these are part of, whose own thread waits for no disk.
pub trait Around {
    /// Learns whether everything is on the disk.
    type Told;
    /// Runs the job on another thread and gives what comes of it to `SignIns::ran`.
    fn aside(&self, job: Job);
    fn tell(&self, told: Self::Told, saved: bool);
}

/// What the files held when the browser started.
#[derive(Default)]
pub struct Found {
    pub cookies: Vec<Cookie>,
    pub from_copy: bool,
    /// An earlier start from the copy was cut short, and what the browser has since is newer.
    pub browser_has_some: bool,
    pub unreadable: bool,
    /// The unreadable file is still in place, and the next save would destroy it.
    sessions_in_the_way: bool,
    copy_in_the_way: bool,
    copy_age: Option<Duration>,
}

/// Reads the sign-ins to put back. Comes before anything makes the browser folder: the copy is for
/// when that is gone (`folder_is_there` says so), and until a new one has everything from it.
pub fn find(kept: &Kept, folder_is_there: bool) -> Found {
    let marker = cookies::restoring(&kept.copy);
    let saved = fs::metadata(&kept.copy).and_then(|meta| meta.modified());
    let mut found = Found {
        copy_age: saved.ok().and_then(|at| at.elapsed().ok()),
        ..Found::default()
    };
    if !folder_is_there || marker.exists() {
        (found.cookies, found.copy_in_the_way) = found.read(&kept.copy);
        found.from_copy = !found.cookies.is_empty();
        let marked = if found.from_copy {
            fs::write(&marker, "")
        } else {
            remove(&marker)
        };
        if let Err(err) = marked {
            eprintln!("cannot note that the sign-ins come from their copy: {err}");
        }
    }
    let own;
    (own, found.sessions_in_the_way) = found.read(&kept.sessions);
    found.cookies = cookies::missing_in(std::mem::take(&mut found.cookies), &own);
    found.cookies.extend(own);
    found.browser_has_some = found.from_copy && folder_is_there;
    found
}

impl Found {
    /// The cookies of a file, and whether an unreadable one stays in the way.
    fn read(&mut self, path: &Path) -> (Vec<Cookie>, bool) {
        match cookies::load(path) {
            Ok(cookies) => (cookies, false),
            Err(cookies::Unreadable) => {
                self.unreadable = true;
                (Vec::new(), cookies::set_aside(path).is_err())
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Which {
    Sessions,
    Copy,
}

/// What to do with a file next. No cookies means no file.
struct Work {
    cookies: Option<Vec<Cookie>>,
    /// Also delete what else may hold what is being cleared: the unreadable one set aside, and the
    /// files of saves that died.
    clear_aside: bool,
}

impl Work {
    fn run(&self, path: &Path, in_the_way: bool) -> io::Result<()> {
        if self.clear_aside {
            remove(&cookies::aside(path))?;
            cookies::clear_left_behind(path, Duration::ZERO);
        }
        let Some(cookies) = &self.cookies else {
            remove(&cookies::restoring(path))?;
            return remove(path);
        };
        if in_the_way {
            if self.clear_aside {
                remove(path)?;
            } else {
                cookies::set_aside(path)?;
            }
        }
        cookies::save(path, cookies)
    }
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// Something to do on the disk.
pub struct Job(Doing);

enum Doing {
    Write {
        which: Which,
        path: PathBuf,
        in_the_way: bool,
        work: Work,
    },
    /// Notes that the browser has what came from the copy.
    EndRestoring(PathBuf),
}

pub struct Ran(Outcome);

enum Outcome {
    Wrote(Which, io::Result<()>, Work),
    EndedRestoring(io::Result<()>),
}

impl Job {
    pub fn run(self) -> Ran {
        Ran(match self.0 {
            Doing::Write {
                which,
                path,
                in_the_way,
                work,
            } => Outcome::Wrote(which, work.run(&path, in_the_way), work),
            Doing::EndRestoring(marker) => Outcome::EndedRestoring(remove(&marker)),
        })
    }
}

struct File {
    path: PathBuf,
    /// What it holds, once this run has written it.
    held: Option<Vec<Cookie>>,
    in_the_way: bool,
    running: bool,
    next: Option<Work>,
}

impl File {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            held: None,
            in_the_way: false,
            running: false,
            next: None,
        }
    }

    fn is_busy(&self) -> bool {
        self.running || self.next.is_some()
    }
}

pub struct SignIns<A: Around> {
    around: A,
    sessions: File,
    copy: File,
    copied: Option<Instant>,
    /// The browser started from the copy and may not have it on the disk yet. Until then the copy
    /// stays as it is.
    restoring: bool,
    back_since: Option<Instant>,
    pub written_after: Duration,
    waiting: Vec<A::Told>,
    failed: bool,
}

impl<A: Around> SignIns<A> {
    pub fn new(kept: Kept, around: A) -> Self {
        Self {
            around,
            sessions: File::new(kept.sessions),
            copy: File::new(kept.copy),
            copied: None,
            restoring: false,
            back_since: None,
            written_after: WRITTEN_AFTER,
            waiting: Vec::new(),
            failed: false,
        }
    }

    pub fn kept(&self) -> Kept {
        Kept {
            sessions: self.sessions.path.clone(),
            copy: self.copy.path.clone(),
        }
    }

    pub fn found(&mut self, found: &Found) {
        self.sessions.in_the_way = found.sessions_in_the_way;
        self.copy.in_the_way = found.copy_in_the_way;
        self.copied = found
            .copy_age
            .and_then(|age| Instant::now().checked_sub(age));
        self.restoring = found.from_copy;
        self.back_since = None;
    }

    /// Everything found is in the browser. True when it came from the copy.
    pub fn are_back(&mut self) -> bool {
        self.back_since = self.restoring.then(Instant::now);
        self.restoring
    }

    pub fn is_restoring(&self) -> bool {
        self.restoring
    }

    /// Lets the copy be renewed again once the browser has had the time to write what came from it.
    pub fn end_restoring(&mut self) {
        if self
            .back_since
            .is_none_or(|since| since.elapsed() < self.written_after)
        {
            return;
        }
        self.back_since = None;
        let marker = cookies::restoring(&self.copy.path);
        self.around.aside(Job(Doing::EndRestoring(marker)));
    }

    /// Saves what an answer of `Network.getAllCookies` lists and the files do not hold. `clearing`
    /// writes both now, over all they held.
    pub fn save(&mut self, answer: Option<&Value>, clearing: bool, told: A::Told) {
        let lists = answer.and_then(|answer| {
            let mut sessions = cookies::listed(answer).ok()?;
            sessions.retain(cookies::ends_with_browser);
            Some((sessions, cookies::listed(answer).ok()?))
        });
        let Some((sessions, all)) = lists else {
            self.around.tell(told, false);
            return;
        };
        self.waiting.push(told);
        let work = |cookies| Work {
            cookies: Some(cookies),
            clear_aside: clearing,
        };
        if clearing || self.sessions.held.as_ref() != Some(&sessions) {
            self.queue(Which::Sessions, work(sessions));
        }
        let due = !self.restoring
            && !self.copy.is_busy()
            && self.copied.is_none_or(|at| at.elapsed() >= COPY_EVERY);
        if clearing || (due && self.copy.held.as_ref() != Some(&all)) {
            self.queue(Which::Copy, work(all));
        }
        self.tell_if_done();
    }

    /// Deletes both files, and the unreadable ones set aside.
    pub fn delete(&mut self, told: A::Told) {
        self.waiting.push(told);
        self.restoring = false;
        self.back_since = None;
        for which in [Which::Sessions, Which::Copy] {
            let work = Work {
                cookies: None,
                clear_aside: true,
            };
            self.queue(which, work);
        }
    }

    fn file(&mut self, which: Which) -> &mut File {
        match which {
            Which::Sessions => &mut self.sessions,
            Which::Copy => &mut self.copy,
        }
    }

    fn queue(&mut self, which: Which, mut work: Work) {
        let file = self.file(which);
        if file.running {
            work.clear_aside |= file.next.take().is_some_and(|next| next.clear_aside);
            file.next = Some(work);
            return;
        }
        file.running = true;
        let (path, in_the_way) = (file.path.clone(), file.in_the_way);
        self.around.aside(Job(Doing::Write {
            which,
            path,
            in_the_way,
            work,
        }));
    }

    pub fn ran(&mut self, ran: Ran) {
        match ran.0 {
            Outcome::Wrote(which, result, work) => self.wrote(which, result, work),
            Outcome::EndedRestoring(Ok(())) => self.restoring = false,
            Outcome::EndedRestoring(Err(err)) => {
                eprintln!("cannot note that the sign-ins are back: {err}");
                self.are_back();
            }
        }
    }

    fn wrote(&mut self, which: Which, result: io::Result<()>, work: Work) {
        let file = self.file(which);
        file.running = false;
        let next = file.next.take();
        match &result {
            Ok(()) => {
                file.in_the_way = false;
                let is_written = work.cookies.is_some();
                file.held = Some(work.cookies.unwrap_or_default());
                if matches!(which, Which::Copy) {
                    self.copied = is_written.then(Instant::now);
                }
            }
            Err(err) => eprintln!("the browser's sign-ins could not be saved: {err}"),
        }
        self.failed |= result.is_err();
        if let Some(next) = next {
            self.queue(which, next);
        }
        self.tell_if_done();
    }

    fn tell_if_done(&mut self) {
        if self.sessions.is_busy() || self.copy.is_busy() {
            return;
        }
        let saved = !std::mem::take(&mut self.failed);
        for told in self.waiting.drain(..) {
            self.around.tell(told, saved);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs::File as Opened;
    use std::os::windows::fs::OpenOptionsExt;
    use std::rc::Rc;

    use serde_json::json;
    use tempfile::TempDir;

    use super::*;

    fn kept() -> (TempDir, Kept) {
        let dir = tempfile::tempdir().unwrap();
        let kept = Kept::new(&dir.path().join("data"), &dir.path().join("backups"));
        (dir, kept)
    }

    /// As when the browser's folder is the one the file is in.
    fn find_in(kept: &Kept) -> Found {
        find(kept, kept.sessions.parent().unwrap().exists())
    }

    fn cookies(names: &[&str]) -> Vec<Cookie> {
        let list: Vec<_> = names
            .iter()
            .map(|name| json!({ "name": name, "domain": "a.com", "session": true }))
            .collect();
        cookies::listed(&json!({ "cookies": list })).unwrap()
    }

    fn damage(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "damaged").unwrap();
    }

    #[test]
    fn the_copy_is_read_when_the_browser_folder_is_gone_and_until_it_is_back_for_good() {
        let (_dir, kept) = kept();
        let found = find_in(&kept);
        assert!(found.cookies.is_empty() && !found.from_copy && !found.unreadable);
        assert_eq!(found.copy_age, None);

        cookies::save(&kept.copy, &cookies(&["copied"])).unwrap();
        let found = find_in(&kept);
        assert_eq!(found.cookies, cookies(&["copied"]));
        assert!(found.from_copy && found.copy_age.is_some());

        // The browser made its folder and died before it had them all.
        fs::create_dir_all(kept.sessions.parent().unwrap()).unwrap();
        cookies::save(&kept.sessions, &cookies(&["newer"])).unwrap();
        let found = find_in(&kept);
        assert_eq!(found.cookies, cookies(&["copied", "newer"]));
        assert!(found.from_copy && found.browser_has_some);

        fs::remove_file(cookies::restoring(&kept.copy)).unwrap();
        fs::remove_file(&kept.sessions).unwrap();
        let found = find_in(&kept);
        assert!(found.cookies.is_empty() && !found.from_copy);

        cookies::save(&kept.sessions, &cookies(&["own"])).unwrap();
        assert_eq!(find_in(&kept).cookies, cookies(&["own"]));
    }

    #[test]
    fn a_browser_that_is_new_beside_the_files_gets_what_both_hold() {
        let (_dir, kept) = kept();
        cookies::save(&kept.copy, &cookies(&["copied", "both"])).unwrap();
        cookies::save(&kept.sessions, &cookies(&["both", "own"])).unwrap();
        let found = find(&kept, false);
        assert_eq!(found.cookies, cookies(&["copied", "both", "own"]));
        assert!(found.from_copy && !found.browser_has_some);
    }

    #[derive(Default)]
    struct Here {
        jobs: RefCell<Vec<Job>>,
        told: RefCell<Vec<(u8, bool)>>,
    }

    impl Around for Rc<Here> {
        type Told = u8;
        fn aside(&self, job: Job) {
            self.jobs.borrow_mut().push(job);
        }
        fn tell(&self, told: u8, saved: bool) {
            self.told.borrow_mut().push((told, saved));
        }
    }

    #[test]
    fn a_save_is_told_once_both_files_have_it_and_an_unchanged_one_writes_nothing() {
        let (_dir, kept) = kept();
        let paths = (kept.sessions.clone(), kept.copy.clone());
        let here = Rc::new(Here::default());
        let mut sign_ins = SignIns::new(kept, here.clone());
        let run_all = |sign_ins: &mut SignIns<_>| {
            let jobs = here.jobs.take();
            let count = jobs.len();
            for job in jobs {
                sign_ins.ran(job.run());
            }
            count
        };
        let answer = json!({ "cookies": [
            { "name": "a", "domain": "a.com", "session": true },
            { "name": "b", "domain": "a.com", "session": false },
        ] });
        sign_ins.save(Some(&answer), false, 1);
        assert!(here.told.borrow().is_empty());
        assert_eq!(run_all(&mut sign_ins), 2);
        assert_eq!(cookies::load(&paths.0).unwrap().len(), 1);
        assert_eq!(cookies::load(&paths.1).unwrap().len(), 2);

        sign_ins.save(Some(&answer), false, 2);
        assert_eq!(run_all(&mut sign_ins), 0);
        sign_ins.save(None, false, 3);
        sign_ins.delete(4);
        assert_eq!(run_all(&mut sign_ins), 2);
        assert!(!paths.0.exists() && !paths.1.exists());
        let told = [(1, true), (2, true), (3, false), (4, true)];
        assert_eq!(*here.told.borrow(), told);
    }

    #[test]
    fn a_start_with_no_copy_left_to_finish_is_an_ordinary_one() {
        let (_dir, kept) = kept();
        cookies::save(&kept.sessions, &cookies(&["own"])).unwrap();
        fs::create_dir_all(kept.copy.parent().unwrap()).unwrap();
        fs::write(cookies::restoring(&kept.copy), "").unwrap();
        let found = find_in(&kept);
        assert_eq!(found.cookies, cookies(&["own"]));
        assert!(!found.from_copy && !cookies::restoring(&kept.copy).exists());
    }

    #[test]
    fn an_unreadable_file_is_set_aside_before_the_first_save() {
        for folder_is_there in [true, false] {
            let (_dir, kept) = kept();
            let path = if folder_is_there {
                &kept.sessions
            } else {
                &kept.copy
            };
            damage(path);
            let found = find_in(&kept);
            assert!(found.unreadable && found.cookies.is_empty() && !found.from_copy);
            assert!(!found.sessions_in_the_way && !found.copy_in_the_way);
            assert!(!path.exists());
            assert_eq!(fs::read(cookies::aside(path)).unwrap(), b"damaged");
        }
    }

    #[test]
    fn nothing_is_saved_over_an_unreadable_file_that_cannot_be_moved() {
        let (_dir, kept) = kept();
        damage(&kept.sessions);
        let held = Opened::options()
            .read(true)
            .share_mode(1)
            .open(&kept.sessions)
            .unwrap();
        assert!(find_in(&kept).sessions_in_the_way);
        let work = Work {
            cookies: Some(cookies(&["new"])),
            clear_aside: false,
        };
        assert!(work.run(&kept.sessions, true).is_err());
        drop(held);
        assert_eq!(fs::read(&kept.sessions).unwrap(), b"damaged");

        work.run(&kept.sessions, true).unwrap();
        assert_eq!(cookies::load(&kept.sessions).unwrap(), cookies(&["new"]));
        assert_eq!(
            fs::read(cookies::aside(&kept.sessions)).unwrap(),
            b"damaged"
        );
    }

    #[test]
    fn clearing_leaves_no_older_file_behind() {
        let (_dir, kept) = kept();
        for in_the_way in [true, false] {
            for cookies in [None, Some(cookies(&["left"]))] {
                damage(&kept.copy);
                damage(&cookies::aside(&kept.copy));
                let died = kept.copy.with_extension("1.0.tmp");
                damage(&died);
                let work = Work {
                    cookies,
                    clear_aside: true,
                };
                work.run(&kept.copy, in_the_way).unwrap();
                assert!(!cookies::aside(&kept.copy).exists() && !died.exists());
                match &work.cookies {
                    None => assert!(!kept.copy.exists()),
                    Some(left) => assert_eq!(&cookies::load(&kept.copy).unwrap(), left),
                }
                // Nothing there is nothing to clear.
                work.run(&kept.copy, in_the_way).unwrap();
            }
        }
    }
}
