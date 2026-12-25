//! Takes the pictures of the desktop, encodes each and keeps to what the network and the other device can take.

use std::collections::VecDeque;
use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::thread::sleep;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use feresa_protocol::ScreenTold;
use windows::Win32::Foundation::{E_FAIL, HMODULE};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D10::ID3D10Multithread;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT,
    DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter1, IDXGIFactory6,
    IDXGIOutput1, IDXGIOutputDuplication,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetObjectW, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo, GetIconInfo, HCURSOR, HICON,
    ICONINFO,
};
use windows::core::{Error, HRESULT, Interface, Result};

use super::agent::Shared;
use super::display::{Size, Virtual};
use super::encode::Encoder;
use super::input::{Desktop, Place, stir};
use super::text_of;

/// Bits for each point of each picture: enough for text to be sharp the moment it stands still.
const BITS_A_POINT: f64 = 0.14;
const LEAST_BITS: u32 = 6_000_000;
const MOST_BITS: u32 = 150_000_000;
/// The most time's worth of pictures on their way at once.
const ON_THE_WAY: Duration = Duration::from_millis(120);
/// What an unhurried way takes, above which the network is thought to be full.
const EASY: Duration = Duration::from_millis(60);
/// A picture that stands still is sent this often again, each time sharper.
const SHARPER: u32 = 12;
const SHARPER_EVERY: Duration = Duration::from_millis(16);
/// Our own, in the range Windows leaves to programs.
const OTHER_DESKTOP: HRESULT = HRESULT(0xa004_0001_u32 as i32);
const TRIES: u32 = 40;
/// The first picture of a screen may take this long before something has to move.
const STILL: Duration = Duration::from_millis(150);
const TRY_AGAIN: Duration = Duration::from_millis(100);

/// What has been sent and what is known to have arrived.
#[derive(Default)]
pub(super) struct Way {
    sent: VecDeque<(u32, Instant)>,
    delays: Vec<Duration>,
    bytes: usize,
    pictures: u32,
    skipped: u32,
}

impl Way {
    pub(super) fn shown(&mut self, seq: u32) {
        while let Some((of, at)) = self.sent.front().copied() {
            if of > seq {
                break;
            }
            self.sent.pop_front();
            if of == seq {
                self.delays.push(at.elapsed());
            }
        }
    }

    pub(super) fn went(&mut self, bytes: usize) {
        self.bytes += bytes;
        self.pictures += 1;
    }

    fn is_full(&self) -> bool {
        let oldest = self.sent.front();
        self.sent.len() > 3 && oldest.is_some_and(|(_, at)| at.elapsed() > ON_THE_WAY)
    }

    /// What the last second was like, and the delay in its middle.
    fn pace(&mut self, over: Duration) -> (ScreenTold, Option<Duration>) {
        self.delays.sort();
        let middle = self.delays.get(self.delays.len() / 2).copied();
        let secs = over.as_secs_f32();
        let told = ScreenTold::Pace {
            pictures: (self.pictures as f32 / secs).round() as u32,
            delay_ms: middle.unwrap_or_default().as_secs_f32() * 1e3,
            mbit: self.bytes as f32 * 8e-6 / secs,
            skipped: self.skipped,
        };
        self.delays.clear();
        (self.bytes, self.pictures, self.skipped) = (0, 0, 0);
        (told, middle)
    }
}

/// The bits for the next second: fewer at once when pictures come late, more again step by step.
fn next_bits(now: u32, most: u32, late: bool) -> u32 {
    let next = if late { now / 10 * 7 } else { now / 100 * 108 };
    next.clamp(LEAST_BITS, most.max(LEAST_BITS))
}

fn bits_for(size: Size) -> u32 {
    let points = f64::from(size.width) * f64::from(size.height) * f64::from(size.hz);
    ((points * BITS_A_POINT) as u32).clamp(LEAST_BITS, MOST_BITS)
}

fn best_card() -> Result<IDXGIAdapter1> {
    // SAFETY: plain calls.
    unsafe {
        let factory: IDXGIFactory6 = CreateDXGIFactory1()?;
        factory.EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE)
    }
}

struct Source {
    copy: IDXGIOutputDuplication,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    vendor: u32,
    size: Size,
}

/// Begins to take the pictures of the display called `name`, or else of the main one.
fn open(name: Option<&str>, place: &Place, had: Option<&Encoder>) -> Result<Source> {
    // SAFETY: plain calls on objects that are kept.
    unsafe {
        let factory: IDXGIFactory6 = CreateDXGIFactory1()?;
        let mut at = 0;
        while let Ok(card) = factory.EnumAdapters1(at) {
            at += 1;
            let mut of = 0;
            while let Ok(output) = card.EnumOutputs(of) {
                of += 1;
                let desc = output.GetDesc()?;
                let r = desc.DesktopCoordinates;
                let wanted = match name {
                    Some(name) => text_of(&desc.DeviceName) == name,
                    None => r.left == 0 && r.top == 0,
                };
                if !desc.AttachedToDesktop.as_bool() || !wanted {
                    continue;
                }
                let about = card.GetDesc1()?;
                // A new device would need a new encoder, and that a second.
                let kept = had.filter(|it| of_card(it.device()) == Some(about.AdapterLuid));
                let (device, context) = match kept {
                    Some(had) => (had.device().clone(), had.context().clone()),
                    None => device_on(&card)?,
                };
                let copy = output.cast::<IDXGIOutput1>()?.DuplicateOutput(&device)?;
                let mode = copy.GetDesc().ModeDesc;
                let rate = mode.RefreshRate;
                *place.lock().unwrap() = r;
                return Ok(Source {
                    copy,
                    device,
                    context,
                    vendor: about.VendorId,
                    size: Size {
                        width: mode.Width & !1,
                        height: mode.Height & !1,
                        hz: ((f64::from(rate.Numerator) / f64::from(rate.Denominator.max(1)))
                            .round() as u32)
                            .max(1),
                    },
                });
            }
        }
    }
    Err(Error::new(E_FAIL, "no display is on"))
}

fn of_card(device: &ID3D11Device) -> Option<windows::Win32::Foundation::LUID> {
    // SAFETY: plain calls.
    unsafe {
        let card = device
            .cast::<windows::Win32::Graphics::Dxgi::IDXGIDevice>()
            .ok()?
            .GetAdapter()
            .ok()?;
        Some(card.GetDesc().ok()?.AdapterLuid)
    }
}

fn device_on(card: &IDXGIAdapter1) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut device, mut context) = (None, None);
    // SAFETY: plain calls; the device protects itself, as the encoder uses it from threads of its own.
    unsafe {
        D3D11CreateDevice(
            card,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let device: ID3D11Device = device.ok_or(E_FAIL)?;
        let _ = device
            .cast::<ID3D10Multithread>()?
            .SetMultithreadProtected(true);
        Ok((device, context.ok_or(E_FAIL)?))
    }
}

/// Shows the screen until nobody asks for it any more. An error is the end of it, in words for the owner.
pub(super) fn run(
    shared: &Arc<Shared>,
    place: &Place,
    size: Size,
) -> std::result::Result<(), String> {
    let mut encoder: Option<Encoder> = None;
    let mut looks = Looks::default();
    let mut desktop = Desktop::new();
    while !shared.done.load(Relaxed) {
        let own_screen = shared.own_screen.load(Relaxed);
        let display = if own_screen {
            None
        } else {
            let card = best_card().and_then(|it| unsafe { it.GetDesc1() });
            let made = card.and_then(|card| Virtual::new(size, card.AdapterLuid));
            Some(
                made.map_err(|err| format!("Feresa's display did not come up: {}", err.message()))?,
            )
        };
        let name = display.as_ref().map(|it| it.name.clone());
        let mut tries = 0;
        while !shared.done.load(Relaxed) && shared.own_screen.load(Relaxed) == own_screen {
            desktop.follow();
            looks.guard(shared, &desktop);
            if let Some(display) = &display {
                display.stay_alone();
            }
            let before = shared.sent();
            let shown = open(name.as_deref(), place, encoder.as_ref()).and_then(|source| {
                show(
                    shared,
                    source,
                    own_screen,
                    &mut encoder,
                    &mut desktop,
                    &mut looks,
                )
            });
            if let Err(err) = shown {
                // Windows takes the picture away whenever the desktop or the display changes. After anything else the
                // encoder, or the graphics card's driver under it, may be of no more use.
                if ![DXGI_ERROR_ACCESS_LOST, OTHER_DESKTOP].contains(&err.code()) {
                    encoder = None;
                }
                if shared.sent() != before {
                    tries = 0;
                }
                tries += 1;
                if tries > TRIES {
                    return Err(format!(
                        "Windows gives no picture of the screen: {}",
                        err.message()
                    ));
                }
                if tries > 1 {
                    sleep(TRY_AGAIN);
                }
            }
        }
    }
    Ok(())
}

fn show(
    shared: &Arc<Shared>,
    source: Source,
    own_screen: bool,
    encoder: &mut Option<Encoder>,
    desktop: &mut Desktop,
    looks: &mut Looks,
) -> Result<()> {
    let size = source.size;
    let most = bits_for(size);
    if encoder
        .as_ref()
        .is_none_or(|it| it.size() != size || it.device() != &source.device)
    {
        *encoder = None;
        let out = shared.clone();
        *encoder = Some(Encoder::new(
            &source.device,
            &source.context,
            source.vendor,
            size,
            most,
            move |done| {
                out.way.lock().unwrap().went(done.data.len());
                out.out.picture(done.key, done.seq, &done.data);
            },
        )?);
        shared.bits.store(most, Relaxed);
    }
    let encoder = encoder.as_ref().ok_or(E_FAIL)?;
    shared.out.told(&ScreenTold::Ready {
        width: size.width,
        height: size.height,
        hz: size.hz,
        own_screen,
    });
    shared.key_frame.store(true, Relaxed);
    let frame = Duration::from_secs(1) / size.hz;
    let (mut seen, mut fresh, mut left, mut last) = (false, false, 0, Instant::now());
    let mut second = Instant::now();
    let (mut stirred, mut right) = (Instant::now(), false);
    loop {
        if shared.done.load(Relaxed) || shared.own_screen.load(Relaxed) != own_screen {
            return Ok(());
        }
        if desktop.keep_up() {
            return Err(Error::new(
                OTHER_DESKTOP,
                "another desktop came to the front",
            ));
        }
        looks.tell(shared, desktop);
        let wait = if fresh { Duration::ZERO } else { frame };
        if take(&source, encoder, wait, !seen)? {
            if fresh {
                shared.way.lock().unwrap().skipped += 1;
            }
            (seen, fresh) = (true, true);
            left = SHARPER;
        }
        if second.elapsed() >= Duration::from_secs(1) {
            let (told, delay) = shared.way.lock().unwrap().pace(second.elapsed());
            second = Instant::now();
            let ScreenTold::Pace { skipped, .. } = told else {
                unreachable!()
            };
            shared.out.told(&told);
            if let Some(delay) = delay {
                let now = shared.bits.load(Relaxed);
                let next = next_bits(now, most, delay > EASY || skipped > size.hz / 20);
                if next != now {
                    encoder.set_bits(next);
                    shared.bits.store(next, Relaxed);
                }
            }
        }
        if !shared.watched.load(Relaxed) {
            sleep(Duration::from_millis(20));
            continue;
        }
        let asked = shared.key_frame.load(Relaxed);
        if !seen {
            if stirred.elapsed() >= STILL {
                right = !right;
                stir(right);
                stirred = Instant::now();
            }
            continue;
        }
        if !(fresh || asked || (left > 0 && last.elapsed() >= SHARPER_EVERY)) {
            continue;
        }
        if shared.way.lock().unwrap().is_full() {
            // The newest picture is kept, and goes once there is room.
            sleep(Duration::from_millis(1));
            continue;
        }
        if !encoder.ready(frame * 2)? {
            continue;
        }
        let key = shared.key_frame.swap(false, Relaxed);
        let seq = shared.next_seq();
        shared
            .way
            .lock()
            .unwrap()
            .sent
            .push_back((seq, Instant::now()));
        encoder.encode(seq, key)?;
        last = Instant::now();
        if !fresh {
            left = left.saturating_sub(1);
        }
        fresh = false;
    }
}

/// Copies the newest picture for the encoder, when there is one within `wait`.
/// Only the `first` is there whether or not anything changed.
fn take(source: &Source, encoder: &Encoder, wait: Duration, first: bool) -> Result<bool> {
    let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
    let mut got = None;
    let wait = wait.as_micros().div_ceil(1000) as u32;
    // SAFETY: the picture is copied before it is given back.
    unsafe {
        match source.copy.AcquireNextFrame(wait, &mut info, &mut got) {
            Ok(()) => {}
            Err(err) if err.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
            Err(err) => return Err(err),
        }
        let is_new = first || info.LastPresentTime != 0;
        if is_new && let Some(got) = got {
            let picture: ID3D11Texture2D = got.cast()?;
            source.context.CopyResource(&encoder.picture, &picture);
        }
        source.copy.ReleaseFrame()?;
        Ok(is_new)
    }
}

/// What is told of the desktop besides its picture.
struct Looks {
    pointer: Option<HCURSOR>,
    guarded: Option<bool>,
    looked: Instant,
}

impl Default for Looks {
    fn default() -> Self {
        Looks {
            pointer: None,
            guarded: None,
            looked: Instant::now(),
        }
    }
}

const LOOK_EVERY: Duration = Duration::from_millis(100);

impl Looks {
    fn tell(&mut self, shared: &Shared, desktop: &Desktop) {
        let mut info = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: the struct says its size.
        if unsafe { GetCursorInfo(&mut info) }.is_ok() {
            let now = if info.flags == CURSOR_SHOWING {
                info.hCursor
            } else {
                HCURSOR::default()
            };
            if self.pointer != Some(now) {
                self.pointer = Some(now);
                let (png, x, y) =
                    pointer(now).map_or((None, 0, 0), |(png, x, y)| (Some(png), x, y));
                shared.out.told(&ScreenTold::Pointer { png, x, y });
            }
        }
        if self.looked.elapsed() >= LOOK_EVERY {
            self.guard(shared, desktop);
        }
    }

    fn guard(&mut self, shared: &Shared, desktop: &Desktop) {
        self.looked = Instant::now();
        let on = desktop.is_guarded();
        if self.guarded != Some(on) {
            self.guarded = Some(on);
            shared.out.told(&ScreenTold::Guarded { on });
        }
    }
}

/// A pointer as a PNG in base64, and the point in it that points.
fn pointer(of: HCURSOR) -> Option<(String, u32, u32)> {
    if of.is_invalid() {
        return None;
    }
    // SAFETY: every object made here is deleted here.
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(HICON(of.0), &mut info).ok()?;
        let mut mask = BITMAP::default();
        GetObjectW(
            info.hbmMask.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut mask).cast()),
        );
        // One without colours has its two masks on top of each other.
        let colour = !info.hbmColor.is_invalid();
        let _ = DeleteObject(info.hbmMask.into());
        if colour {
            let _ = DeleteObject(info.hbmColor.into());
        }
        let (width, height) = (
            mask.bmWidth,
            if colour {
                mask.bmHeight
            } else {
                mask.bmHeight / 2
            },
        );
        if !(1..=256).contains(&width) || !(1..=256).contains(&height) {
            return None;
        }
        let on_black = drawn(of, width, height, 0x00)?;
        let on_white = drawn(of, width, height, 0xff)?;
        let rgba = on_black
            .as_chunks::<4>()
            .0
            .iter()
            .zip(on_white.as_chunks::<4>().0)
            .flat_map(|(b, w)| see_through(b, w))
            .collect();
        let picture = image::RgbaImage::from_raw(width as u32, height as u32, rgba)?;
        let mut png = Vec::new();
        picture
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .ok()?;
        Some((BASE64_STANDARD.encode(png), info.xHotspot, info.yHotspot))
    }
}

/// The colour and the opacity of a point, from what it looks like on black and on white, each as BGRX.
fn see_through(on_black: &[u8], on_white: &[u8]) -> [u8; 4] {
    let shines = (0..3)
        .map(|at| i32::from(on_white[at]) - i32::from(on_black[at]))
        .max()
        .unwrap_or(0);
    // One that turns what is under it around looks white on black and black on white: shown in black.
    if shines < 0 {
        return [0, 0, 0, 255];
    }
    let alpha = 255 - shines;
    let whole = |at: usize| {
        (i32::from(on_black[at]) * 255)
            .checked_div(alpha)
            .unwrap_or(0)
            .min(255) as u8
    };
    [whole(2), whole(1), whole(0), alpha as u8]
}

unsafe fn drawn(of: HCURSOR, width: i32, height: i32, ground: u8) -> Option<Vec<u8>> {
    // SAFETY: the bits belong to the bitmap and are copied before it goes.
    unsafe {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let map = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let len = (width * height * 4) as usize;
        std::ptr::write_bytes(bits.cast::<u8>(), ground, len);
        let dc = CreateCompatibleDC(None);
        let before = SelectObject(dc, map.into());
        let done = DrawIconEx(dc, 0, 0, HICON(of.0), width, height, 0, None, DI_NORMAL);
        let all = std::slice::from_raw_parts(bits.cast::<u8>(), len).to_vec();
        SelectObject(dc, before);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(map.into());
        done.ok().map(|()| all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_network_gets_fewer_bits_at_once_and_more_step_by_step() {
        let size = Size {
            width: 2560,
            height: 1440,
            hz: 155,
        };
        let most = bits_for(size);
        assert!((75_000_000..85_000_000).contains(&most), "{most}");
        let less = next_bits(most, most, true);
        assert!(less < most / 10 * 8);
        assert!(next_bits(less, most, false) > less);
        assert_eq!(next_bits(most, most, false), most);
        assert_eq!(next_bits(LEAST_BITS, most, true), LEAST_BITS);
    }

    #[test]
    fn a_shown_picture_clears_the_way_for_those_before_it_too() {
        let mut way = Way::default();
        let long_ago = Instant::now()
            .checked_sub(Duration::from_millis(500))
            .unwrap();
        way.sent.extend((1..=6).map(|seq| (seq, long_ago)));
        assert!(way.is_full());
        way.shown(5);
        assert_eq!(way.sent.len(), 1);
        assert_eq!(way.delays.len(), 1);
        assert!(!way.is_full());
    }

    #[test]
    fn a_pointer_keeps_its_colours_and_its_soft_edges() {
        assert_eq!(
            see_through(&[0, 0, 0, 0], &[255, 255, 255, 0])[3],
            0,
            "nothing there"
        );
        assert_eq!(
            see_through(&[10, 20, 30, 0], &[10, 20, 30, 0]),
            [30, 20, 10, 255],
            "solid"
        );
        assert_eq!(
            see_through(&[128, 128, 128, 0], &[255, 255, 255, 0]),
            [255, 255, 255, 128],
            "half white"
        );
        assert_eq!(
            see_through(&[255, 255, 255, 0], &[0, 0, 0, 0]),
            [0, 0, 0, 255],
            "turned around"
        );
    }
}
