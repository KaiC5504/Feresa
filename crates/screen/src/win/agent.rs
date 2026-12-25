//! The part that takes the pictures and presses the keys. The service starts it in the session at the device's screen
//! and talks with it over its stdin and stdout; it ends when the service hangs up, and the display goes with it.

use std::io::{self, BufReader, Read, Write};
use std::process::ExitCode;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::{sleep, spawn};
use std::time::{Duration, Instant};

use feresa_protocol::{SCREEN_PICTURE, SCREEN_SOUND, ScreenAsk, ScreenTold};
use windows::Win32::Foundation::RECT;
use windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_FULL, MFStartup};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Power::{
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

use super::desk::Desk;
use super::display::Size;
use super::video::Way;
use super::{desk, input, sound, video};
use crate::seal::Said;

const MAX_ASK: usize = 16 << 20;
/// How long the last words may take to go out.
const LAST_WORDS: Duration = Duration::from_millis(300);

/// What the speakers play in 200 ms. More than that waiting to go out would only come late.
const MOST_SOUND: usize = 48_000 * 4 / 5;

pub(super) struct Out {
    said: Sender<Said>,
    /// The bytes of sound that are still to go out.
    sound: Arc<AtomicUsize>,
}

impl Out {
    fn say(&self, said: Said) {
        // Nobody left to hear it: the process is about to end.
        let _ = self.said.send(said);
    }

    pub(super) fn told(&self, told: &ScreenTold) {
        self.say(Said::Text(
            serde_json::to_string(told).expect("plain values"),
        ));
    }

    pub(super) fn picture(&self, key: bool, seq: u32, data: &[u8]) {
        let head = [SCREEN_PICTURE, u8::from(key)];
        self.say(Said::Bytes([&head, &seq.to_le_bytes()[..], data].concat()));
    }

    pub(super) fn sound(&self, samples: &[u8]) {
        if self.sound.load(Relaxed) > MOST_SOUND {
            return;
        }
        self.sound.fetch_add(samples.len() + 1, Relaxed);
        self.say(Said::Bytes([&[SCREEN_SOUND], samples].concat()));
    }
}

pub(super) struct Shared {
    pub out: Out,
    pub desk: Desk,
    pub way: Mutex<Way>,
    pub bits: AtomicU32,
    seq: AtomicU32,
    pub watched: AtomicBool,
    pub own_screen: AtomicBool,
    pub key_frame: AtomicBool,
    pub done: AtomicBool,
}

impl Shared {
    pub(super) fn sent(&self) -> u32 {
        self.seq.load(Relaxed)
    }

    /// Goes on over a change of the display, so that no number means two pictures.
    pub(super) fn next_seq(&self) -> u32 {
        self.seq.fetch_add(1, Relaxed)
    }
}

/// `None` once the service hung up.
fn read(from: &mut impl Read) -> io::Result<Option<ScreenAsk>> {
    let mut len = [0; 4];
    match from.read_exact(&mut len) {
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        read => read?,
    }
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_ASK {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; len];
    from.read_exact(&mut bytes)?;
    match Said::from_bytes(&bytes)? {
        Said::Text(text) => Ok(Some(serde_json::from_str(&text)?)),
        Said::Bytes(_) => Err(io::ErrorKind::InvalidData.into()),
    }
}

/// Writes what is said until nobody reads it any more.
fn write(said: &std::sync::mpsc::Receiver<Said>, sound: &AtomicUsize) {
    let mut to = io::stdout().lock();
    for one in said {
        let bytes = one.to_bytes();
        let len = (bytes.len() as u32).to_le_bytes();
        let wrote = to.write_all(&len).and_then(|()| to.write_all(&bytes));
        if wrote.and_then(|()| to.flush()).is_err() {
            return;
        }
        if let Said::Bytes(bytes) = &one
            && bytes[0] == SCREEN_SOUND
        {
            sound.fetch_sub(bytes.len(), Relaxed);
        }
    }
}

/// Does what is asked until the service hangs up.
fn listen(from: &mut impl Read, shared: &Shared, press: &Sender<ScreenAsk>) {
    while let Ok(Some(ask)) = read(from) {
        match ask {
            ScreenAsk::Start { .. } => {}
            ScreenAsk::OwnScreen { on } => {
                shared.own_screen.store(on, Relaxed);
                shared.desk.show_sign(on);
            }
            ScreenAsk::Watch { on } => {
                shared.watched.store(on, Relaxed);
                // What was on the way when nobody looked is never said to be shown.
                *shared.way.lock().unwrap() = Way::default();
                if on {
                    shared.key_frame.store(true, Relaxed);
                }
            }
            ScreenAsk::Shown { seq } => shared.way.lock().unwrap().shown(seq),
            ScreenAsk::KeyFrame => {
                // Those it skipped until then are never said to be shown.
                *shared.way.lock().unwrap() = Way::default();
                shared.key_frame.store(true, Relaxed);
            }
            ScreenAsk::Clipboard { text } => shared.desk.put_text(text),
            pressed => {
                let _ = press.send(pressed);
            }
        }
    }
    shared.done.store(true, Relaxed);
}

pub fn run() -> ExitCode {
    let (say, said) = channel::<Said>();
    let sound = Arc::new(AtomicUsize::new(0));
    spawn({
        let sound = sound.clone();
        move || write(&said, &sound)
    });
    let mut from = BufReader::new(io::stdin());
    let Ok(Some(ScreenAsk::Start {
        width,
        height,
        hz,
        own_screen,
        from: name,
    })) = read(&mut from)
    else {
        return ExitCode::from(2);
    };
    // SAFETY: once, before anything else of theirs is used.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);
    }
    let shared = Arc::new(Shared {
        out: Out { said: say, sound },
        desk: Desk::default(),
        way: Mutex::default(),
        bits: AtomicU32::new(0),
        seq: AtomicU32::new(0),
        watched: AtomicBool::new(true),
        own_screen: AtomicBool::new(own_screen),
        key_frame: AtomicBool::new(true),
        done: AtomicBool::new(false),
    });
    let place = Arc::new(Mutex::new(RECT::default()));
    let (press, presses) = channel();
    let pressing = spawn({
        let (place, shared) = (place.clone(), shared.clone());
        move || input::run(&presses, &place, &shared)
    });
    spawn({
        let shared = shared.clone();
        move || desk::run(shared, &name)
    });
    spawn({
        let shared = shared.clone();
        move || sound::run(&shared)
    });
    spawn({
        let (shared, press) = (shared.clone(), press.clone());
        move || listen(&mut from, &shared, &press)
    });
    let size = Size {
        width: width.clamp(640, 7680) & !1,
        height: height.clamp(480, 4320) & !1,
        hz: hz.clamp(24, 240),
    };
    // SAFETY: a plain call; it counts for as long as this thread runs.
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED) };
    let done = video::run(&shared, &place, size);
    // No key stays down when the process ends.
    shared.done.store(true, Relaxed);
    let _ = press.send(ScreenAsk::LetGo);
    drop(press);
    let since = Instant::now();
    while !pressing.is_finished() && since.elapsed() < LAST_WORDS {
        sleep(Duration::from_millis(5));
    }
    if let Err(why) = done {
        shared.out.told(&ScreenTold::Ended { why });
        sleep(LAST_WORDS);
    }
    ExitCode::SUCCESS
}
