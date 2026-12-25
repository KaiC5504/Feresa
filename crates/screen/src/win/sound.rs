//! What the device plays, taken as it goes to its speakers.

use std::sync::atomic::Ordering::Relaxed;
use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient,
    IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVE_FORMAT_PCM,
    WAVEFORMATEX, eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::core::Result;

use super::agent::Shared;

const HZ: u32 = 48_000;
const FRAME: u16 = 4;
/// In 100 ns.
const BUFFER: i64 = 1_000_000;
const EVERY: Duration = Duration::from_millis(5);
const TRY_AGAIN: Duration = Duration::from_secs(2);
/// How many rounds pass before it looks whether the owner picked other speakers.
const ROUNDS: u32 = 400;

pub(super) fn run(shared: &Shared) {
    // SAFETY: once, on a thread of its own.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    while !shared.done.load(Relaxed) {
        // A device without speakers has nothing to play, and may get some.
        if listen(shared).is_err() {
            sleep(TRY_AGAIN);
        }
    }
}

fn speakers() -> Result<(IMMDevice, String)> {
    // SAFETY: the id is freed once read.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let one = all.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let id = one.GetId()?;
        let said = id.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id.0.cast()));
        Ok((one, said))
    }
}

/// Until the speakers change or nobody listens any more.
fn listen(shared: &Shared) -> Result<()> {
    let (from, id) = speakers()?;
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 2,
        nSamplesPerSec: HZ,
        nAvgBytesPerSec: HZ * u32::from(FRAME),
        nBlockAlign: FRAME,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    // SAFETY: each buffer is copied before it is given back.
    unsafe {
        let client: IAudioClient = from.Activate(CLSCTX_ALL, None)?;
        let how = AUDCLNT_STREAMFLAGS_LOOPBACK
            | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
            | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, how, BUFFER, 0, &format, None)?;
        let taker: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        for round in 1u32.. {
            if shared.done.load(Relaxed) {
                break;
            }
            while taker.GetNextPacketSize()? > 0 {
                let (mut bytes, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                taker.GetBuffer(&mut bytes, &mut frames, &mut flags, None, None)?;
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                if !silent && shared.watched.load(Relaxed) {
                    let len = frames as usize * usize::from(FRAME);
                    shared.out.sound(std::slice::from_raw_parts(bytes, len));
                }
                taker.ReleaseBuffer(frames)?;
            }
            if round.is_multiple_of(ROUNDS) && speakers()?.1 != id {
                break;
            }
            sleep(EVERY);
        }
        client.Stop()
    }
}
