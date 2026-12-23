use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io::Write;
use std::rc::Rc;
use std::time::Duration;

use super::*;

/// Well within the time a file is tried again.
const PAUSE: Duration = Duration::from_millis(100);

thread_local! {
    static STEPS_LEFT: Cell<Option<u32>> = const { Cell::new(None) };
    static MEANWHILE: RefCell<Option<Box<dyn FnMut()>>> = const { RefCell::new(None) };
    static ASIDE: RefCell<PathBuf> = const { RefCell::new(PathBuf::new()) };
    static HAS_LINKS: Cell<bool> = const { Cell::new(true) };
}

pub(super) fn step() -> anyhow::Result<()> {
    if !HAS_LINKS.get() {
        ASIDE.with_borrow(|aside| {
            for entry in fs::read_dir(aside).into_iter().flatten().flatten() {
                let _ = fs::remove_file(entry.path().join(LINKS));
            }
        });
    }
    MEANWHILE.with_borrow_mut(|meanwhile| {
        if let Some(meanwhile) = meanwhile {
            meanwhile();
        }
    });
    STEPS_LEFT.with(|left| match left.get() {
        Some(0) => anyhow::bail!("cut off"),
        Some(n) => {
            left.set(Some(n - 1));
            Ok(())
        }
        None => Ok(()),
    })
}

/// Runs `work` up to its step `n`; `true` when it was cut off there.
fn cut_off_at(n: u32, work: impl FnOnce() -> anyhow::Result<()>) -> bool {
    STEPS_LEFT.set(Some(n));
    let done = work();
    STEPS_LEFT.set(None);
    match done {
        Ok(()) => false,
        Err(err) => {
            assert_eq!(err.root_cause().to_string(), "cut off", "{err:#}");
            true
        }
    }
}

/// Does it on a drive with hard links and on one without.
fn on_both_drives(test: impl Fn()) {
    for links in [true, false] {
        HAS_LINKS.set(links);
        test();
    }
    HAS_LINKS.set(true);
}

struct Place {
    dir: tempfile::TempDir,
}

const SENT: [(&str, &str); 4] = [
    (".env", "KEY=new"),
    ("same.env", "same"),
    ("config/local/.env", "deep"),
    ("notes.txt", "new notes"),
];

impl Place {
    /// Files on their way to a folder that has an older `.env` and notes of its own.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let place = Self { dir };
        for folder in ["pc", "sent", "root", "aside"] {
            fs::create_dir(place.path(folder)).unwrap();
        }
        for (path, text) in SENT {
            write(&place.path("pc"), path, text);
        }
        ASIDE.set(place.path("aside"));
        place.pack(&SENT.map(|(path, _)| path));
        write(&place.root(), ".env", "KEY=old");
        write(&place.root(), "same.env", "same");
        write(&place.root(), "notes.txt", "old notes");
        write(&place.root(), "mine.txt", "mine");
        place
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn root(&self) -> PathBuf {
        self.path("root")
    }

    fn pack(&self, paths: &[&str]) {
        let files: Vec<_> = paths
            .iter()
            .map(|path| (path.to_string(), self.path("pc").join(path)))
            .collect();
        assert!(
            pack(&files, None, &Limits::NONE, &self.path("sent"), "files")
                .unwrap()
                .left_out
                .is_empty()
        );
    }

    /// The way back, and whether the install came to its end, cut off at step `n`.
    fn install_until(&self, n: u32) -> (FilesUndo, bool) {
        let (from, root, aside) = (self.path("sent"), self.root(), self.path("aside"));
        let install = Install {
            from: &from,
            name: "files",
            root: &root,
            under: "",
            aside: &aside,
            replaces: Replaces::Anything,
            keeps_unless_continued: true,
        };
        let entries = entries(&from, "files").unwrap();
        let undo = plan(&install, &entries, |_, _| Ok(())).unwrap();
        let cut_off = cut_off_at(n, || place(&install, &entries, &undo));
        (undo, !cut_off)
    }

    fn install(&self) -> anyhow::Result<FilesUndo> {
        let (from, root, aside) = (self.path("sent"), self.root(), self.path("aside"));
        let install = Install {
            from: &from,
            name: "files",
            root: &root,
            under: "",
            aside: &aside,
            replaces: Replaces::Anything,
            keeps_unless_continued: true,
        };
        super::install(&install, |_, _| Ok(()), |_| Ok(()))
    }

    /// Sends one file under a path no honest device would send.
    fn install_as(&self, path: &str) -> anyhow::Result<FilesUndo> {
        let list = self.path("sent").join("files.json");
        let entry = Entry {
            path: path.into(),
            bytes: 7,
            sha256: hash("KEY=new"),
        };
        fs::write(list, serde_json::to_vec(&[entry]).unwrap()).unwrap();
        fs::write(self.path("sent").join("files.data"), "KEY=new").unwrap();
        self.install()
    }
}

fn write(folder: &Path, path: &str, text: &str) {
    let file = folder.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

fn hash(text: &str) -> String {
    copy(&mut text.as_bytes(), &mut io::sink()).unwrap().1
}

/// Every file with its text, and every folder.
fn snapshot(folder: &Path) -> BTreeMap<PathBuf, Option<String>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                found.insert(path.clone(), None);
                folders.push(path);
            } else {
                let text = fs::read_to_string(&path).unwrap();
                found.insert(path, Some(text));
            }
        }
    }
    found
}

fn read(place: &Place, path: &str) -> String {
    fs::read_to_string(place.root().join(path)).unwrap()
}

#[test]
fn files_land_and_undo_puts_everything_back() {
    let place = Place::new();
    let before = snapshot(&place.root());
    let undo = place.install().unwrap();
    for (path, text) in SENT {
        assert_eq!(read(&place, path), text);
    }
    assert_eq!(read(&place, "mine.txt"), "mine");
    assert_eq!(snapshot(&place.root()).len(), before.len() + 3);
    assert_eq!(undo.undo().unwrap(), FilesUndone::default());
    assert_eq!(snapshot(&place.root()), before);
}

#[test]
fn an_install_cut_off_anywhere_is_undone_even_by_undos_cut_off_too() {
    on_both_drives(|| {
        for cut in 0.. {
            let mut done = false;
            for undo_cut in 0.. {
                let place = Place::new();
                // One that replaces a file and one that does not, as there are many pairs.
                place.pack(&[".env", "config/local/.env"]);
                let before = snapshot(&place.root());
                let (undo, whole) = place.install_until(cut);
                done = whole;
                let cut_off = cut_off_at(undo_cut, || undo.undo().map(drop));
                let undone = undo.undo().unwrap();
                assert_eq!(undone, FilesUndone::default(), "{cut} {undo_cut}");
                assert_eq!(snapshot(&place.root()), before, "{cut} {undo_cut}");
                if !cut_off {
                    break;
                }
            }
            if done {
                assert!(cut > 8, "only {cut} steps");
                return;
            }
        }
    });
}

/// The same bytes are no proof: the file has to have been put there by the install.
#[test]
fn a_file_made_where_a_cut_off_install_never_put_one_stays() {
    on_both_drives(|| {
        for cut in 0.. {
            let place = Place::new();
            let (undo, whole) = place.install_until(cut);
            if whole {
                return;
            }
            let deep = place.root().join("config/local/.env");
            if deep.exists() {
                continue;
            }
            write(&place.root(), "config/local/.env", "deep");
            undo.undo().unwrap();
            assert_eq!(read(&place, "config/local/.env"), "deep", "cut at {cut}");
            assert_eq!(read(&place, ".env"), "KEY=old");
        }
    });
}

#[test]
fn what_was_changed_since_stays_and_is_named() {
    let place = Place::new();
    let undo = place.install().unwrap();
    write(&place.root(), ".env", "KEY=mine");
    write(&place.root(), "config/local/.env", "mine");
    fs::remove_file(place.root().join("notes.txt")).unwrap();
    let undone = undo.undo().unwrap();
    assert_eq!(undone.left, [".env", "config/local/.env", "notes.txt"]);
    assert_eq!(read(&place, ".env"), "KEY=mine");
    assert_eq!(read(&place, "config/local/.env"), "mine");
    assert!(!place.root().join("notes.txt").exists());
    let kept: Vec<_> = undone
        .kept
        .iter()
        .map(|file| fs::read_to_string(file).unwrap())
        .collect();
    assert_eq!(kept, ["KEY=old", "old notes"]);
}

#[test]
fn a_second_undo_touches_nothing_made_since_the_first() {
    let place = Place::new();
    let undo = place.install().unwrap();
    undo.undo().unwrap();
    write(&place.root(), "config/local/.env", "deep");
    write(&place.root(), ".env", "KEY=new");
    let since = snapshot(&place.root());
    assert_eq!(undo.undo().unwrap(), FilesUndone::default());
    assert_eq!(snapshot(&place.root()), since);
}

#[test]
fn an_undo_of_an_install_that_never_began_touches_nothing() {
    let place = Place::new();
    let (undo, _) = place.install_until(0);
    fs::remove_file(undo.aside.join(BEGUN)).unwrap();
    write(&place.root(), "config/local/.env", "deep");
    let since = snapshot(&place.root());
    assert_eq!(undo.undo().unwrap(), FilesUndone::default());
    assert_eq!(snapshot(&place.root()), since);
}

#[test]
fn a_failed_install_leaves_everything_as_it_was() {
    let place = Place::new();
    let before = snapshot(&place.root());
    let data = place.path("sent").join("files.data");
    let mut bytes = fs::read(&data).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&data, &bytes).unwrap();
    let err = format!("{:#}", place.install().unwrap_err());
    assert!(err.contains("notes.txt did not arrive whole"), "{err}");
    assert_eq!(snapshot(&place.root()), before);

    bytes.pop();
    fs::write(&data, &bytes).unwrap();
    let err = format!("{:#}", place.install().unwrap_err());
    assert!(err.contains("did not arrive whole"), "{err}");
    assert_eq!(snapshot(&place.root()), before);
}

#[test]
fn a_path_that_leads_elsewhere_is_refused_before_anything_is_written() {
    let place = Place::new();
    let before = snapshot(place.dir.path());
    for path in [
        "../out.env",
        "a/../../out.env",
        "..",
        ".",
        "",
        "a//b",
        "/out.env",
        "\\out.env",
        "a\\..\\..\\out.env",
        "C:/out.env",
        "C:out.env",
        "//server/share/out.env",
        "nul",
        "NUL.txt",
        "a/Con",
        "aux .env",
        "com1",
        "a/LPT9.log",
        "com¹",
        "file:stream",
        "a?",
        "a\n",
        "dots...",
        "space ",
        ".git/hooks/pre-commit",
        ".GIT/config",
        "sub/.git",
        "git~1/config",
    ] {
        let err = place.install_as(path).unwrap_err().to_string();
        assert!(err.contains("is not a path"), "{path:?}: {err}");
        let mut after = snapshot(place.dir.path());
        for sent in ["sent/files.json", "sent/files.data"] {
            let sent = place.path(sent);
            after.insert(sent.clone(), before[&sent].clone());
        }
        assert_eq!(after, before, "{path:?}");
    }
    for path in [
        "com.env",
        "com10",
        "console.log",
        ".gitignore",
        "a b/ü.env",
        ".env.local",
    ] {
        place.install_as(path).unwrap().undo().unwrap();
    }
}

fn junction(link: &Path, to: &Path) {
    #[cfg(windows)]
    {
        let made = feresa_agents::spawn_alone_std(
            std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .args([link, to])
                .stdout(std::process::Stdio::null()),
        )
        .unwrap()
        .wait()
        .unwrap();
        assert!(made.success());
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, link).unwrap();
}

#[test]
fn neither_install_nor_undo_goes_through_a_link() {
    let place = Place::new();
    let elsewhere = place.path("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    junction(&place.root().join("config"), &elsewhere);
    let before = snapshot(&elsewhere);
    let err = place.install().unwrap_err().to_string();
    assert!(err.contains("config is a link"), "{err}");
    assert_eq!(snapshot(&elsewhere), before);
    assert_eq!(read(&place, ".env"), "KEY=old");

    fs::remove_dir(place.root().join("config")).unwrap();
    let undo = place.install().unwrap();
    fs::rename(place.root().join("config"), place.path("moved")).unwrap();
    write(&elsewhere, "local/.env", "deep");
    let link = place.root().join("config");
    junction(&link, &elsewhere);
    assert_eq!(undo.undo().unwrap().left, ["config/local/.env"]);
    let there = fs::read_to_string(elsewhere.join("local/.env")).unwrap();
    assert_eq!(there, "deep");
    assert_eq!(read(&place, ".env"), "KEY=old");
    assert!(link.is_symlink(), "the owner's junction is gone");
}

#[test]
fn an_empty_folder_behind_a_link_is_not_the_installs() {
    let place = Place::new();
    let elsewhere = place.path("elsewhere");
    fs::create_dir_all(elsewhere.join("local")).unwrap();
    let undo = place.install().unwrap();
    let link = place.root().join("config");
    fs::rename(&link, place.path("moved")).unwrap();
    junction(&link, &elsewhere);
    undo.undo().unwrap();
    assert!(elsewhere.join("local").is_dir());
    assert!(link.is_symlink());
}

#[test]
fn the_way_back_can_take_in_what_a_program_wrote_on_purpose() {
    let place = Place::new();
    let before = snapshot(&place.root());
    let undo = place.install().unwrap();
    write(&place.root(), ".env", "KEY=new, and more");
    let undo = undo.as_they_are_now().unwrap();
    assert_eq!(undo.undo().unwrap(), FilesUndone::default());
    assert_eq!(snapshot(&place.root()), before);
}

#[cfg(windows)]
#[test]
fn a_file_open_for_longer_is_named_and_stays_as_it_is() {
    use std::os::windows::fs::OpenOptionsExt;

    // The second lets others do anything with the file, but could still be written with.
    for (writes, shares) in [(false, 1), (true, 7)] {
        let place = Place::new();
        let before = snapshot(&place.root());
        let open = || {
            File::options()
                .read(true)
                .append(writes)
                .share_mode(shares)
                .open(place.root().join("notes.txt"))
                .unwrap()
        };
        let held = open();
        let err = format!("{:#}", place.install().unwrap_err());
        assert!(err.contains("notes.txt is open in another"), "{err}");
        assert_eq!(snapshot(&place.root()), before);
        drop(held);

        let undo = place.install().unwrap();
        let held = open();
        let undone = undo.undo().unwrap();
        drop(held);
        for undone in [undone, undo.undo().unwrap()] {
            let expected = (vec!["notes.txt".into()], vec!["old notes".into()]);
            assert_eq!(told(&undone), expected);
            assert_eq!(read(&place, "notes.txt"), "new notes");
            assert_eq!(read(&place, ".env"), "KEY=old");
        }
        assert!(!undo.waiting().exists());
    }
}

#[test]
fn what_a_try_of_the_drive_left_behind_is_cleared_away() {
    let place = Place::new();
    let before = snapshot(&place.root());
    let (undo, _) = place.install_until(2);
    write(&undo.trial(), "probe", "");
    assert_eq!(undo.undo().unwrap(), FilesUndone::default());
    assert_eq!(snapshot(&place.root()), before);
}

/// Holds the notes so that they cannot be renamed, saves to them a little after the `.env`
/// before them has come to be `env`, and lets go.
#[cfg(windows)]
fn saved_while_held(root: &Path, env: &'static str) -> std::thread::JoinHandle<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
    };

    let mut held = File::options()
        .write(true)
        .share_mode(1)
        .open(root.join("notes.txt"))
        .unwrap();
    let first = root.join(".env");
    std::thread::spawn(move || {
        // On a busy machine it could wait for its turn longer than an install keeps trying.
        // SAFETY: the handle stands for this very thread and needs no closing.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
        let from = std::time::Instant::now();
        while !fs::read_to_string(&first).is_ok_and(|text| text == env) {
            assert!(from.elapsed().as_secs() < 60, "{env} never came");
            std::thread::sleep(PAUSE / 10);
        }
        std::thread::sleep(PAUSE * 3);
        held.set_len(0).unwrap();
        held.write_all(b"saved").unwrap();
    })
}

#[cfg(windows)]
#[test]
fn a_file_saved_between_two_tries_is_not_lost() {
    let place = Place::new();
    let before = snapshot(&place.root());
    let saving = saved_while_held(&place.root(), "KEY=new");
    let err = format!("{:#}", place.install().unwrap_err());
    saving.join().unwrap();
    assert!(err.contains("notes.txt was changed"), "{err}");
    let mut expected = before;
    expected.insert(place.root().join("notes.txt"), Some("saved".into()));
    assert_eq!(snapshot(&place.root()), expected);

    let place = Place::new();
    let undo = place.install().unwrap();
    let saving = saved_while_held(&place.root(), "KEY=old");
    let undone = undo.undo().unwrap();
    saving.join().unwrap();
    assert_eq!(undone.left, ["notes.txt"]);
    assert_eq!(read(&place, "notes.txt"), "saved");
    assert_eq!(read(&place, ".env"), "KEY=old");
}

#[test]
fn a_file_put_where_files_wait_is_not_deleted() {
    let place = Place::new();
    let (undo, _) = place.install_until(3);
    write(&undo.waiting(), "mine.txt", "mine");
    let undone = undo.undo().unwrap();
    assert_eq!(undone.left, [undo.waiting().display().to_string()]);
    let there = snapshot(&undo.waiting());
    assert_eq!(there.len(), 2, "{there:?}");
    assert!(there.contains_key(&undo.waiting().join("mine.txt")));
    assert!(there.contains_key(&undo.waiting().join(".gitignore")));
    assert_eq!(read(&place, ".env"), "KEY=old");
}

/// The files named, each once, with the texts of the versions kept.
fn told(undone: &FilesUndone) -> (Vec<String>, Vec<String>) {
    let mut left = undone.left.clone();
    left.sort();
    let all = left.len();
    left.dedup();
    assert_eq!(left.len(), all, "named twice: {undone:?}");
    let mut kept: Vec<_> = undone
        .kept
        .iter()
        .map(|file| fs::read_to_string(file).unwrap())
        .collect();
    assert_eq!(
        undone.kept.iter().collect::<HashSet<_>>().len(),
        kept.len(),
        "kept twice: {undone:?}"
    );
    kept.sort();
    (left, kept)
}

#[test]
fn what_undo_kept_is_answered_by_every_later_run() {
    for cut in 0.. {
        let place = Place::new();
        let undo = place.install().unwrap();
        write(&place.root(), ".env", "KEY=mine");
        write(&place.root(), "config/local/.env", "mine");
        let cut_off = cut_off_at(cut, || undo.undo().map(drop));
        for _ in 0..2 {
            let (left, kept) = told(&undo.undo().unwrap());
            assert_eq!(left, [".env", "config/local/.env"], "{cut}");
            assert_eq!(kept, ["KEY=old"], "{cut}");
        }
        if !cut_off {
            return;
        }
    }
}

/// An undo stopped while it holds a file, which its program then still writes to.
#[test]
fn a_file_changed_while_it_was_taken_out_is_never_lost() {
    let at = SENT.len() - 2;
    for first in 0.. {
        for second in 0.. {
            let place = Place::new();
            let undo = place.install().unwrap();
            if !cut_off_at(first, || undo.undo().map(drop)) {
                return;
            }
            let held = undo.waiting().join(at.to_string());
            if !held.exists() || !undo.aside.join(BEGUN).exists() {
                break;
            }
            fs::write(&held, "written late").unwrap();
            write(&place.root(), "notes.txt", "in its place");
            let cut_off = cut_off_at(second, || undo.undo().map(drop));
            for _ in 0..2 {
                let (left, kept) = told(&undo.undo().unwrap());
                assert_eq!(left, ["notes.txt"], "{first} {second}");
                assert_eq!(kept, ["old notes", "written late"], "{first} {second}");
            }
            assert_eq!(read(&place, "notes.txt"), "in its place");
            if !cut_off {
                break;
            }
        }
    }
}

#[test]
fn a_failed_install_says_what_its_undo_kept() {
    let place = Place::new();
    let (env, notes) = (place.root().join(".env"), place.root().join("notes.txt"));
    // The owner saves both once the first is in place and the second is still to come.
    MEANWHILE.set(Some(Box::new(move || {
        if fs::read_to_string(&env).is_ok_and(|text| text == "KEY=new") {
            fs::write(&env, "KEY=mine").unwrap();
            fs::write(&notes, "my notes").unwrap();
        }
    })));
    let err = place.install().unwrap_err();
    MEANWHILE.set(None);
    let undone = err.downcast_ref::<FilesUndone>().expect("what was kept");
    assert_eq!(told(undone), (vec![".env".into()], vec!["KEY=old".into()]));
    assert_eq!(read(&place, ".env"), "KEY=mine");
    assert_eq!(read(&place, "notes.txt"), "my notes");
}

/// Each version a program wrote into a file while it was taken out is named, also one that was
/// copied aside just before a crash and written over since.
#[test]
fn every_version_written_while_undo_was_cut_off_is_named() {
    let mut seen = 0;
    for cut in 0.. {
        let place = Place::new();
        let undo = place.install().unwrap();
        let held = undo.waiting().join("2");
        for n in 0.. {
            assert!(cut_off_at(n, || undo.undo().map(drop)), "never taken out");
            if held.exists() {
                break;
            }
        }
        fs::write(&held, "written late").unwrap();
        write(&place.root(), "notes.txt", "in its place");
        let cut_off = cut_off_at(cut, || undo.undo().map(drop));
        if undo.changed(2).unwrap().len() == 1 && held.exists() {
            seen += 1;
            fs::write(&held, "written later").unwrap();
            let (left, kept) = told(&undo.undo().unwrap());
            assert_eq!(left, ["notes.txt"]);
            assert_eq!(kept, ["old notes", "written late", "written later"]);
        }
        if !cut_off {
            assert!(
                seen > 0,
                "no cut hit the moment between copying and deleting"
            );
            return;
        }
    }
}

#[test]
fn undo_goes_on_when_the_folder_of_a_file_is_gone() {
    for cut in 0.. {
        let place = Place::new();
        write(&place.root(), "config/local/.env", "older");
        let undo = place.install().unwrap();
        let cut_off = cut_off_at(cut, || undo.undo().map(drop));
        let env = place.root().join("config/local/.env");
        let was_back = fs::read_to_string(&env).is_ok_and(|text| text == "older");
        fs::remove_dir_all(place.root().join("config")).unwrap();
        let undone = undo.undo().unwrap_or_else(|err| panic!("{cut}: {err:#}"));
        if !was_back {
            assert_eq!(
                told(&undone),
                (vec!["config/local/.env".into()], vec!["older".into()]),
                "{cut}"
            );
        }
        assert_eq!(read(&place, ".env"), "KEY=old");
        if !cut_off {
            return;
        }
    }
}

#[cfg(windows)]
#[test]
fn a_folder_that_cannot_be_looked_at_is_not_taken_for_a_change() {
    let place = Place::new();
    let mut undo = place.install().unwrap();
    undo.files[2].path = "no|such/.env".into();
    let err = format!("{:#}", undo.undo().unwrap_err());
    assert!(err.contains("no|such"), "{err}");
}

#[test]
fn undo_puts_the_modified_time_back() {
    let place = Place::new();
    let env = place.root().join(".env");
    let then = std::time::SystemTime::now() - Duration::from_secs(86_400);
    let file = File::options().write(true).open(&env).unwrap();
    file.set_modified(then).unwrap();
    drop(file);
    let then = fs::metadata(&env).unwrap().modified().unwrap();
    let undo = place.install().unwrap();
    assert_ne!(fs::metadata(&env).unwrap().modified().unwrap(), then);
    undo.undo().unwrap();
    assert_eq!(read(&place, ".env"), "KEY=old");
    assert_eq!(fs::metadata(&env).unwrap().modified().unwrap(), then);
}

#[cfg(windows)]
fn set_read_only(file: &Path, on: bool) {
    let mut allowed = fs::metadata(file).unwrap().permissions();
    allowed.set_readonly(on);
    fs::set_permissions(file, allowed).unwrap();
}

#[cfg(windows)]
#[test]
fn a_read_only_file_is_named_in_plain_words() {
    let place = Place::new();
    let before = snapshot(&place.root());
    let notes = place.root().join("notes.txt");
    set_read_only(&notes, true);
    let err = format!("{:#}", place.install().unwrap_err());
    assert_eq!(err, "notes.txt is read-only here, so it cannot be replaced");
    assert_eq!(snapshot(&place.root()), before);
    set_read_only(&notes, false);

    let undo = place.install().unwrap();
    set_read_only(&notes, true);
    assert_eq!(undo.undo().unwrap(), FilesUndone::default());
    assert_eq!(snapshot(&place.root()), before);
}

#[test]
fn a_list_too_long_to_be_one_is_refused() {
    let place = Place::new();
    let list = place.path("sent").join("files.json");
    let entries: Vec<_> = (0..50_001)
        .map(|n| Entry {
            path: n.to_string(),
            bytes: 0,
            sha256: hash(""),
        })
        .collect();
    fs::write(&list, serde_json::to_vec(&entries).unwrap()).unwrap();
    fs::write(place.path("sent").join("files.data"), "").unwrap();
    let err = format!("{:#}", place.install().unwrap_err());
    assert!(err.contains("too many files"), "{err}");

    let file = File::create(&list).unwrap();
    file.set_len(33 * 1024 * 1024).unwrap();
    let err = format!("{:#}", place.install().unwrap_err());
    assert!(err.contains("too long"), "{err}");
}

fn a_move() -> feresa_protocol::MoveId {
    feresa_protocol::MoveId(crate::store::new_id())
}

/// The texts of the files kept for good.
fn texts(kept: &[PathBuf]) -> Vec<String> {
    let mut texts: Vec<_> = kept
        .iter()
        .map(|file| fs::read_to_string(file).unwrap())
        .collect();
    texts.sort();
    texts
}

#[test]
fn a_finish_cut_off_anywhere_goes_on_and_answers_the_same() {
    for cut in 0.. {
        let place = Place::new();
        write(&place.root(), "config/local/.env", "de");
        let undo = place.install().unwrap();
        let id = a_move();
        let data = place.path("data");
        let landed = snapshot(&place.root());
        let cut_off = cut_off_at(cut, || undo.finish(&data, &id).map(drop));
        for _ in 0..2 {
            let kept = undo.finish(&data, &id).unwrap();
            assert_eq!(texts(&kept), ["KEY=old", "old notes"], "{cut}");
            assert_eq!(snapshot(&place.path("aside")).len(), 0, "{cut}");
        }
        assert_eq!(undo.undo().unwrap(), FilesUndone::default());
        assert_eq!(snapshot(&place.root()), landed, "{cut}");
        if !cut_off {
            assert!(cut > 8, "only {cut} steps");
            return;
        }
    }
}

#[test]
fn a_finish_after_an_undo_keeps_what_that_kept() {
    for cut in 0.. {
        let place = Place::new();
        let undo = place.install().unwrap();
        // Cut off with the notes taken out, which their program then still writes to.
        let notes = undo.waiting().join("2");
        for n in 0.. {
            assert!(cut_off_at(n, || undo.undo().map(drop)), "never taken out");
            if notes.exists() {
                break;
            }
        }
        fs::write(&notes, "written late").unwrap();
        write(&place.root(), "notes.txt", "in its place");
        write(&place.root(), "same.env", "mine");
        undo.undo().unwrap();
        let (id, data) = (a_move(), place.path("data"));
        let after = snapshot(&place.root());
        let cut_off = cut_off_at(cut, || undo.finish(&data, &id).map(drop));
        for _ in 0..2 {
            let kept = undo.finish(&data, &id).unwrap();
            assert_eq!(texts(&kept), ["old notes", "written late"], "{cut}");
            assert_eq!(snapshot(&place.path("aside")).len(), 0, "{cut}");
        }
        assert_eq!(snapshot(&place.root()), after);
        if !cut_off {
            return;
        }
    }
}

#[test]
fn an_install_or_undo_cut_off_is_not_finished() {
    let (id, before) = (a_move(), Place::new());
    let (_, whole) = before.install_until(u32::MAX);
    assert!(whole);
    for cut in 0.. {
        let place = Place::new();
        let (undo, whole) = place.install_until(cut);
        if whole {
            break;
        }
        let aside = snapshot(&place.path("aside"));
        let waits = undo.waiting().exists() || !undo.aside.join(PLACING).exists();
        let finished = undo.finish(&place.path("data"), &id);
        assert_eq!(finished.is_err(), waits, "{cut}");
        if waits {
            assert_eq!(snapshot(&place.path("aside")), aside);
            assert_eq!(undo.undo().unwrap(), FilesUndone::default());
            assert_eq!(read(&place, ".env"), "KEY=old");
        }
    }
    let place = Place::new();
    let undo = place.install().unwrap();
    write(&place.root(), ".env", "KEY=mine");
    assert!(cut_off_at(1, || undo.undo().map(drop)));
    assert!(undo.finish(&place.path("data"), &id).is_err());
    assert_eq!(told(&undo.undo().unwrap()).1, ["KEY=old"]);
}

/// An undone install whose undo had to keep two later versions of the notes and the older one.
fn undone_with_three_versions() -> (Place, FilesUndo) {
    for cut in 0.. {
        let place = Place::new();
        let undo = place.install().unwrap();
        let held = undo.waiting().join("2");
        for n in 0.. {
            assert!(cut_off_at(n, || undo.undo().map(drop)), "never taken out");
            if held.exists() {
                break;
            }
        }
        fs::write(&held, "written late").unwrap();
        write(&place.root(), "notes.txt", "in its place");
        assert!(
            cut_off_at(cut, || undo.undo().map(drop)),
            "no cut hit the moment between copying and deleting"
        );
        if undo.aside.join("2.changed-1").exists() && held.exists() {
            fs::write(&held, "written later").unwrap();
            undo.undo().unwrap();
            return (place, undo);
        }
    }
    unreachable!()
}

#[test]
fn a_finish_cut_off_between_two_versions_still_finds_the_second() {
    for cut in 0.. {
        let (place, undo) = undone_with_three_versions();
        let (id, data) = (a_move(), place.path("data"));
        let cut_off = cut_off_at(cut, || undo.finish(&data, &id).map(drop));
        for _ in 0..2 {
            let kept = undo
                .finish(&data, &id)
                .unwrap_or_else(|err| panic!("{cut}: {err:#}"));
            let expected = ["old notes", "written late", "written later"];
            assert_eq!(texts(&kept), expected, "{cut}");
            assert_eq!(snapshot(&place.path("aside")).len(), 0, "{cut}");
        }
        if !cut_off {
            return;
        }
    }
}

#[test]
fn a_finish_leaves_and_names_what_it_did_not_put_aside() {
    let place = Place::new();
    let undo = place.install().unwrap();
    write(&undo.aside, "mine.txt", "mine");
    let (id, data) = (a_move(), place.path("data"));
    for _ in 0..2 {
        let kept = undo.finish(&data, &id).unwrap();
        assert_eq!(texts(&kept), ["KEY=old", "mine", "old notes"]);
        assert_eq!(kept.last().unwrap(), &undo.aside.join("mine.txt"));
    }
}

/// The owner may take one of the kept versions away.
#[test]
fn a_kept_version_is_named_also_without_the_one_before_it() {
    let (place, undo) = undone_with_three_versions();
    let (id, data) = (a_move(), place.path("data"));
    let kept = undo.finish(&data, &id).unwrap();
    fs::remove_file(&kept[0]).unwrap();
    assert_eq!(undo.finish(&data, &id).unwrap(), kept[1..]);
}

#[test]
fn a_folder_that_stays_after_all_is_hidden_from_git_again() {
    // The second is cut off while it was written, the third no text.
    for ignore in [&b"*\n"[..], b"", b"*\n\xff"] {
        let folder = tempfile::tempdir().unwrap();
        let (hides, mine) = (
            folder.path().join(".gitignore"),
            folder.path().join("mine.txt"),
        );
        fs::write(&hides, ignore).unwrap();
        let put = move |_| fs::write(&mine, "mine").unwrap();
        assert!(!at_each_step(put, || close(folder.path())).unwrap());
        assert_eq!(fs::read_to_string(&hides).unwrap(), "*\n");
    }
}

/// Runs `work` with `act` called at each of its steps, with the number of the step.
fn at_each_step<T>(mut act: impl FnMut(u32) + 'static, work: impl FnOnce() -> T) -> T {
    let mut n = 0;
    MEANWHILE.set(Some(Box::new(move || {
        act(n);
        n += 1;
    })));
    let done = work();
    MEANWHILE.set(None);
    done
}

/// Saves as many editors do, with a new file renamed over the older one, at step `n`. Answers
/// what `work` does, and what was there before the save if it came to that step.
fn saved_at<T>(n: u32, file: &Path, work: impl FnOnce() -> T) -> (T, Option<Option<String>>) {
    let before = Rc::new(RefCell::new(None));
    let (seen, file) = (before.clone(), file.to_path_buf());
    let save = move |step| {
        if step == n {
            seen.replace(Some(fs::read_to_string(&file).ok()));
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            let new = file.with_extension("saving");
            fs::write(&new, "saved").unwrap();
            fs::rename(new, &file).unwrap();
        }
    };
    let done = at_each_step(save, work);
    (done, before.take())
}

#[test]
fn a_file_saved_by_a_rename_at_any_moment_of_an_install_stays_and_is_named() {
    on_both_drives(|| {
        for path in ["notes.txt", "config/local/.env"] {
            for n in 0.. {
                let place = Place::new();
                let file = place.root().join(path);
                let (installed, saved) = saved_at(n, &file, || place.install());
                if saved.is_none() {
                    assert!(n > 8, "only {n} steps");
                    break;
                }
                assert_eq!(read(&place, path), "saved", "{path} {n}");
                match installed {
                    Ok(undo) => assert_eq!(undo.undo().unwrap().left, [path], "{n}"),
                    Err(err) => assert!(format!("{err:#}").contains(path), "{n}: {err:#}"),
                }
                assert_eq!(read(&place, path), "saved", "{path} {n}");
            }
        }
    });
}

#[test]
fn a_file_saved_by_a_rename_at_any_moment_of_an_undo_stays_and_is_named() {
    on_both_drives(|| {
        for (path, new, older) in [
            ("notes.txt", "new notes", Some("old notes")),
            ("config/local/.env", "deep", None),
        ] {
            for n in 0.. {
                let place = Place::new();
                let undo = place.install().unwrap();
                let file = place.root().join(path);
                let (undone, saved) = saved_at(n, &file, || undo.undo().unwrap());
                let Some(before) = saved else {
                    assert!(n > 8, "only {n} steps");
                    break;
                };
                assert_eq!(read(&place, path), "saved", "{path} {n}");
                let was_back = before.as_deref() == older;
                if !was_back {
                    let kept: Vec<_> = older.into_iter().map(String::from).collect();
                    assert_eq!(told(&undone), (vec![path.into()], kept), "{path} {n}");
                }
                assert!(before.is_none_or(|text| text == new || was_back), "{n}");
            }
        }
    });
}

/// Has the notes open for writing from step `n` to the next, wherever they are by then, and
/// writes to them at the end of that. Answers what `work` does, whether it came to that step,
/// and whether there was something to open.
fn written_to_from<T>(n: u32, root: &Path, work: impl FnOnce() -> T) -> (T, bool, bool) {
    let (came, opened) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
    let theirs = Rc::new(RefCell::new(None::<File>));
    let act = {
        let (came, opened, theirs) = (came.clone(), opened.clone(), theirs.clone());
        let root = root.to_path_buf();
        move |step| {
            if let Some(mut file) = theirs.take() {
                file.write_all(b", late").unwrap();
            }
            if step == n {
                came.set(true);
                let waiting = fs::read_dir(&root)
                    .unwrap()
                    .map(|entry| entry.unwrap().path())
                    .find(|path| path.to_string_lossy().contains(".feresa-"));
                let names = waiting.iter().flat_map(|w| [w.join("2.was"), w.join("2")]);
                let file = names
                    .chain([root.join("notes.txt")])
                    .find_map(|file| File::options().append(true).open(file).ok());
                opened.set(file.is_some());
                theirs.replace(file);
            }
        }
    };
    let done = at_each_step(act, work);
    if let Some(mut file) = theirs.take() {
        file.write_all(b", late").unwrap();
    }
    (done, came.get(), opened.get())
}

/// What was written late is in place, or in a file or a folder that is named.
fn assert_late_is_kept(place: &Place, undone: &FilesUndone, n: u32) {
    let named = |file: &PathBuf| {
        *file == place.root().join("notes.txt")
            || undone
                .left
                .iter()
                .any(|left| Path::new(left).is_absolute() && file.starts_with(left))
    };
    let mut files = snapshot(&place.root());
    files.retain(|file, _| named(file));
    let in_place = files.into_values().flatten();
    let kept = undone.kept.iter().map(|k| fs::read_to_string(k).unwrap());
    let all: Vec<_> = in_place.chain(kept).collect();
    assert!(
        all.iter().any(|text| text.ends_with(", late")),
        "{n}: only {all:?}, {undone:?}"
    );
}

#[test]
fn what_a_program_writes_at_any_moment_is_not_lost() {
    for n in 0.. {
        let place = Place::new();
        let (installed, came, opened) = written_to_from(n, &place.root(), || place.install());
        if !came {
            break;
        }
        let undone = match installed {
            Ok(_) => FilesUndone::default(),
            Err(err) => err.downcast_ref().cloned().unwrap_or_default(),
        };
        if opened {
            assert_late_is_kept(&place, &undone, n);
        }
    }
    for n in 0.. {
        let place = Place::new();
        let undo = place.install().unwrap();
        let (undone, came, opened) = written_to_from(n, &place.root(), || undo.undo().unwrap());
        if !came {
            return;
        }
        if opened {
            assert_late_is_kept(&place, &undone, n);
        }
    }
}

/// Also while the file still has the name it was written under, where the owner's change shows
/// as well.
#[test]
fn a_file_changed_after_an_install_was_cut_off_stays_and_is_named() {
    on_both_drives(|| {
        for cut in 0.. {
            let place = Place::new();
            let (undo, whole) = place.install_until(cut);
            let notes = place.root().join("notes.txt");
            if fs::read_to_string(&notes).is_ok_and(|text| text == "new notes") {
                fs::write(&notes, "mine").unwrap();
                let undone = undo.undo().unwrap();
                let expected = (vec!["notes.txt".into()], vec!["old notes".into()]);
                assert_eq!(told(&undone), expected, "{cut}");
                assert_eq!(read(&place, "notes.txt"), "mine", "{cut}");
                assert!(!undo.waiting().exists(), "{cut}");
            }
            if whole {
                return;
            }
        }
    });
}

/// What git says in the root, with nothing of this computer's settings.
fn git(root: &Path, args: &[&str]) -> String {
    let done = feresa_agents::spawn_alone_std(
        std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", root.join("../no-config"))
            .stdout(std::process::Stdio::piped()),
    )
    .unwrap()
    .wait_with_output()
    .unwrap();
    assert!(done.status.success(), "git {args:?}");
    String::from_utf8(done.stdout).unwrap()
}

impl Place {
    /// The root as a project whose git ignores every file sent.
    fn in_git(&self) {
        let root = self.root();
        write(&root, ".git/info/exclude", "*.env\nnotes.txt\nmine.txt\n");
        git(&root, &["init", "-q"]);
        write(&root, ".git/info/exclude", "*.env\nnotes.txt\nmine.txt\n");
        assert_eq!(seen_by_git(&root), "");
    }
}

fn seen_by_git(root: &Path) -> String {
    git(root, &["status", "--porcelain"]) + &git(root, &["add", "-A", "-n"])
}

#[test]
fn git_sees_nothing_at_any_moment_of_an_install_or_undo() {
    let watch = |place: &Place| {
        let root = place.root();
        move |step| assert_eq!(seen_by_git(&root), "", "step {step}")
    };
    let place = Place::new();
    place.in_git();
    let undo = at_each_step(watch(&place), || place.install()).unwrap();
    assert_eq!(seen_by_git(&place.root()), "");
    at_each_step(watch(&place), || undo.undo()).unwrap();
    assert_eq!(seen_by_git(&place.root()), "");
    for cut in 0.. {
        let place = Place::new();
        place.in_git();
        let (undo, whole) = place.install_until(cut);
        assert_eq!(seen_by_git(&place.root()), "", "{cut}");
        undo.undo().unwrap();
        assert_eq!(seen_by_git(&place.root()), "", "{cut}");
        if whole {
            return;
        }
    }
}

/// An undone install whose folder stayed, as a program had the notes open in there.
#[cfg(windows)]
fn with_a_leftover(place: &Place) -> FilesUndo {
    let undo = place.install().unwrap();
    let notes = undo.waiting().join("2");
    for n in 0.. {
        assert!(cut_off_at(n, || undo.undo().map(drop)), "never taken out");
        if notes.exists() {
            break;
        }
    }
    let held = File::open(&notes).unwrap();
    let undone = undo.undo().unwrap();
    drop(held);
    let folder = undo.waiting().display().to_string();
    assert_eq!(undone.left, ["notes.txt".to_owned(), folder]);
    assert!(notes.exists());
    undo
}

#[cfg(windows)]
#[test]
fn a_folder_left_over_is_out_of_gits_sight_and_cleared_by_a_later_run() {
    let later: [fn(&Place, &FilesUndo); 4] = [
        |_, undo| {
            let undone = undo.undo().unwrap();
            assert_eq!(undone.left, ["notes.txt"]);
        },
        |place, undo| {
            let kept = undo.finish(&place.path("data"), &a_move()).unwrap();
            assert_eq!(texts(&kept), Vec::<String>::new());
        },
        |place, _| {
            place.install().unwrap();
        },
        |place, _| {
            let (other, _) = place.install_until(0);
            other.undo().unwrap();
        },
    ];
    for (n, later) in later.iter().enumerate() {
        let place = Place::new();
        place.in_git();
        let undo = with_a_leftover(&place);
        assert_eq!(seen_by_git(&place.root()), "", "{n}");
        later(&place, &undo);
        assert!(!undo.waiting().exists(), "{n}");
    }
}

#[cfg(windows)]
#[test]
fn a_folder_left_over_is_cleared_also_by_runs_that_are_cut_off() {
    for cut in 0.. {
        let place = Place::new();
        place.in_git();
        let undo = with_a_leftover(&place);
        // The run itself goes on, and names the folder.
        cut_off_at(cut, || undo.undo().map(drop));
        let cut_off = undo.waiting().exists();
        assert_eq!(seen_by_git(&place.root()), "", "{cut}");
        assert_eq!(undo.undo().unwrap().left, ["notes.txt"], "{cut}");
        assert!(!undo.waiting().exists(), "{cut}");
        if !cut_off {
            assert!(cut > 0, "only {cut} steps");
            return;
        }
    }
}

#[cfg(windows)]
#[test]
fn a_folder_left_over_with_anything_else_in_it_stays_and_is_named() {
    let changes: [fn(&Path); 6] = [
        // With the bytes of an exchanged file, but not under the name that one has here.
        |folder| write(folder, "mine.txt", "new notes"),
        |folder| write(folder, "0", "new notes"),
        |folder| write(folder, "2.was", "new notes"),
        |folder| write(folder, "2", "written late"),
        |folder| write(folder, "mine.txt", "mine"),
        |folder| write(folder, "mine/deep.txt", "mine"),
    ];
    for change in changes {
        let place = Place::new();
        place.in_git();
        let undo = with_a_leftover(&place);
        let folder = undo.waiting();
        change(&folder);
        let before = snapshot(&folder);
        let named = folder.display().to_string();
        assert!(undo.undo().unwrap().left.contains(&named));
        let kept = undo.finish(&place.path("data"), &a_move()).unwrap();
        assert!(kept.contains(&folder), "{kept:?}");
        let later = place.install().unwrap();
        assert!(later.stayed().iter().any(|stayed| stayed.contains(&named)));
        assert!(later.undo().unwrap().left.contains(&named));
        assert_eq!(snapshot(&folder), before);
        assert_eq!(seen_by_git(&place.root()), "");
    }
}

#[test]
fn a_run_leaves_the_folder_of_another_that_is_not_over() {
    for cut in 0.. {
        let place = Place::new();
        let (undo, whole) = place.install_until(cut);
        let before = undo.waiting().exists().then(|| snapshot(&undo.waiting()));
        // An install of its own that changes nothing here.
        place.pack(&["same.env"]);
        let other = place.install().unwrap();
        assert_eq!(other.undo().unwrap(), FilesUndone::default());
        let after = undo.waiting().exists().then(|| snapshot(&undo.waiting()));
        assert_eq!(after, before, "{cut}");
        if whole {
            return;
        }
    }
}

#[test]
fn a_file_with_a_single_name_has_no_second_one() {
    let folder = tempfile::tempdir().unwrap();
    let (one, two) = (folder.path().join("1"), folder.path().join("2"));
    fs::write(&one, "a").unwrap();
    assert!(!disk::is_same(&one, &one).unwrap());
    assert!(!disk::is_same(&one, &two).unwrap());
    fs::hard_link(&one, &two).unwrap();
    assert!(disk::is_same(&one, &two).unwrap());
}
