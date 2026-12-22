//! Hears the sounds Windows makes for a program, like the one for a key nobody takes.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::S_OK;
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
    MMDeviceEnumerator, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::core::{Interface, Result};

/// The steps that ran, and those in which a sound was heard.
#[derive(Default)]
struct Heard {
    step: String,
    since: Option<Instant>,
    loud: Vec<String>,
}

pub struct Listener {
    heard: Arc<Mutex<Heard>>,
    over: Arc<AtomicBool>,
    listens: JoinHandle<()>,
}

impl Listener {
    pub fn new() -> Self {
        let heard = Arc::new(Mutex::new(Heard::default()));
        let over = Arc::new(AtomicBool::new(false));
        let (to, stop) = (heard.clone(), over.clone());
        let listens = thread::spawn(move || {
            // SAFETY: COM is this thread's own, and every object stays on it.
            unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED).unwrap();
                let (mut meters, mut looked) = (Vec::new(), None::<Instant>);
                let mut was_loud = false;
                while !stop.load(Ordering::Relaxed) {
                    if looked.is_none_or(|at| at.elapsed() > Duration::from_secs(1)) {
                        meters = system_sounds().unwrap();
                        looked = Some(Instant::now());
                    }
                    let is_loud = meters
                        .iter()
                        .any(|meter| meter.GetPeakValue().is_ok_and(|peak| peak > 0.0));
                    if is_loud && !was_loud {
                        let mut heard = to.lock().unwrap();
                        let into = heard.since.map_or(Duration::ZERO, |at| at.elapsed());
                        println!("  (Windows makes a sound, {into:?} into it)");
                        let step = heard.step.clone();
                        heard.loud.push(step);
                    }
                    was_loud = is_loud;
                    thread::sleep(Duration::from_millis(10));
                }
            }
        });
        Self {
            heard,
            over,
            listens,
        }
    }

    pub fn step(&self, name: &str) {
        let mut heard = self.heard.lock().unwrap();
        heard.step = name.into();
        heard.since = Some(Instant::now());
    }

    /// The steps in which there was a sound. The owner's other programs make the same ones.
    pub fn stop(self) -> Vec<String> {
        // A sound starts a moment after its cause.
        thread::sleep(Duration::from_millis(700));
        self.over.store(true, Ordering::Relaxed);
        self.listens.join().unwrap();
        std::mem::take(&mut self.heard.lock().unwrap().loud)
    }
}

/// # Safety
/// COM must be on for this thread.
unsafe fn system_sounds() -> Result<Vec<IAudioMeterInformation>> {
    let mut meters = Vec::new();
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for device in 0..devices.GetCount()? {
            let manager: IAudioSessionManager2 =
                devices.Item(device)?.Activate(CLSCTX_ALL, None)?;
            let sessions = manager.GetSessionEnumerator()?;
            for session in 0..sessions.GetCount()? {
                let session: IAudioSessionControl2 = sessions.GetSession(session)?.cast()?;
                if session.IsSystemSoundsSession() == S_OK {
                    meters.push(session.cast()?);
                }
            }
        }
    }
    Ok(meters)
}
