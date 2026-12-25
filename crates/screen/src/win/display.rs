//! Feresa's own display, which Windows draws on in place of the device's screens. It is there as long as `Virtual`
//! is, and Windows goes back to the device's own when the process ends, however it ends.

use std::sync::mpsc::{Sender, channel};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_MODE_INFO_0,
    DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_PIXELFORMAT_32BPP,
    DISPLAYCONFIG_RATIONAL, DISPLAYCONFIG_SCANLINE_ORDERING_PROGRESSIVE,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_SOURCE_MODE, DISPLAYCONFIG_TARGET_DEVICE_NAME,
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ALL_PATHS, QDC_ONLY_ACTIVE_PATHS,
    QUERY_DISPLAY_CONFIG_FLAGS, QueryDisplayConfig, SDC_ALLOW_CHANGES, SDC_APPLY,
    SDC_USE_SUPPLIED_DISPLAY_CONFIG, SetDisplayConfig,
};
use windows::Win32::Devices::Enumeration::Pnp::{
    HSWDEVICE, SW_DEVICE_CREATE_INFO, SWDeviceCapabilitiesDriverRequired,
    SWDeviceCapabilitiesRemovable, SWDeviceCapabilitiesSilentInstall, SwDeviceClose,
    SwDeviceCreate,
};
use windows::Win32::Foundation::{E_FAIL, LUID, POINTL};
use windows::Win32::Graphics::Gdi::{
    DISPLAYCONFIG_PATH_ACTIVE, DISPLAYCONFIG_PATH_MODE_IDX_INVALID,
};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, REG_DWORD, RegSetKeyValueW};
use windows::core::{Error, HRESULT, HSTRING, PCWSTR, Result, w};

use super::{SETTINGS, text_of};

/// As the driver names its display.
const NAME: &str = "Feresa";
const COMES_WITHIN: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Size {
    pub width: u32,
    pub height: u32,
    pub hz: u32,
}

type Layout = (Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>);

fn layout(flags: QUERY_DISPLAY_CONFIG_FLAGS) -> Result<Layout> {
    // SAFETY: the buffers have the sizes Windows asked for.
    unsafe {
        let (mut paths, mut modes) = (0, 0);
        GetDisplayConfigBufferSizes(flags, &mut paths, &mut modes).ok()?;
        let mut all = (
            vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize],
            vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize],
        );
        QueryDisplayConfig(
            flags,
            &mut paths,
            all.0.as_mut_ptr(),
            &mut modes,
            all.1.as_mut_ptr(),
            None,
        )
        .ok()?;
        all.0.truncate(paths as usize);
        all.1.truncate(modes as usize);
        Ok(all)
    }
}

fn apply((paths, modes): &Layout) -> Result<()> {
    let how = SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES;
    // SAFETY: whole slices.
    HRESULT::from_win32(unsafe { SetDisplayConfig(Some(paths), Some(modes), how) } as u32).ok()
}

fn name_of(path: &DISPLAYCONFIG_PATH_INFO) -> String {
    let mut name = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
    name.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
        size: size_of_val(&name) as u32,
        adapterId: path.targetInfo.adapterId,
        id: path.targetInfo.id,
    };
    // SAFETY: the header says how large the struct around it is.
    unsafe { DisplayConfigGetDeviceInfo(&mut name.header) };
    text_of(&name.monitorFriendlyDeviceName)
}

/// The name a program finds it by, such as `\\.\DISPLAY5`.
fn device_of(path: &DISPLAYCONFIG_PATH_INFO) -> String {
    let mut name = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
    name.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
        size: size_of_val(&name) as u32,
        adapterId: path.sourceInfo.adapterId,
        id: path.sourceInfo.id,
    };
    // SAFETY: as in `name_of`.
    unsafe { DisplayConfigGetDeviceInfo(&mut name.header) };
    text_of(&name.viewGdiDeviceName)
}

fn set(name: &str, value: u32) -> Result<()> {
    let (key, name) = (HSTRING::from(SETTINGS), HSTRING::from(name));
    // SAFETY: the value is four bytes long.
    unsafe {
        RegSetKeyValueW(
            HKEY_LOCAL_MACHINE,
            &key,
            &name,
            REG_DWORD.0,
            Some((&raw const value).cast()),
            4,
        )
        .ok()
    }
}

unsafe extern "system" fn made(
    _: HSWDEVICE,
    result: HRESULT,
    tell: *const core::ffi::c_void,
    _: PCWSTR,
) {
    // SAFETY: `Virtual::new` keeps the sender until the device is closed.
    let _ = unsafe { &*tell.cast::<Sender<HRESULT>>() }.send(result);
}

pub(super) struct Virtual {
    device: HSWDEVICE,
    size: Size,
    card: LUID,
    /// The device's own screens as they were.
    before: Layout,
    _tell: Box<Sender<HRESULT>>,
}

impl Virtual {
    /// Turns the device's own screens off and this one on, drawn by the graphics card `card`.
    pub(super) fn new(size: Size, card: LUID) -> Result<Self> {
        for (name, value) in [
            ("Width", size.width),
            ("Height", size.height),
            ("Hz", size.hz),
            ("CardLow", card.LowPart),
            ("CardHigh", card.HighPart as u32),
        ] {
            set(name, value)?;
        }
        let before = layout(QDC_ONLY_ACTIVE_PATHS)?;
        let (tell, told) = channel();
        let tell = Box::new(tell);
        let info = SW_DEVICE_CREATE_INFO {
            cbSize: size_of::<SW_DEVICE_CREATE_INFO>() as u32,
            pszInstanceId: w!("1"),
            pszzHardwareIds: w!("FeresaScreen\0"),
            pszDeviceDescription: w!("Feresa screen"),
            CapabilityFlags: (SWDeviceCapabilitiesRemovable.0
                | SWDeviceCapabilitiesSilentInstall.0
                | SWDeviceCapabilitiesDriverRequired.0) as u32,
            ..Default::default()
        };
        // SAFETY: the sender outlives the device.
        let device = unsafe {
            SwDeviceCreate(
                w!("FeresaScreen"),
                w!("HTREE\\ROOT\\0"),
                &info,
                None,
                Some(made),
                Some((&raw const *tell).cast()),
            )?
        };
        let own = Virtual {
            device,
            size,
            card,
            before,
            _tell: tell,
        };
        told.recv_timeout(COMES_WITHIN)
            .map_err(|_| Error::new(E_FAIL, "the display was not made in time"))?
            .ok()?;
        let since = Instant::now();
        // Windows arranges the new display by itself at first, and refuses or undoes ours meanwhile.
        while !own.is_alone()? {
            let done = own.turn_on();
            if since.elapsed() > COMES_WITHIN {
                return Err(done
                    .err()
                    .unwrap_or_else(|| Error::new(E_FAIL, "Windows keeps another display on")));
            }
            sleep(Duration::from_millis(50));
        }
        Ok(own)
    }

    /// While the display is being made Windows shows it on the graphics card for a moment, under another name.
    fn is_ours(&self, path: &DISPLAYCONFIG_PATH_INFO) -> bool {
        path.targetInfo.targetAvailable.as_bool()
            && path.sourceInfo.adapterId != self.card
            && name_of(path) == NAME
    }

    /// Turns every other display off.
    fn turn_on(&self) -> Result<()> {
        let all = layout(QDC_ALL_PATHS)?.0;
        let mut path = all
            .into_iter()
            .find(|path| self.is_ours(path))
            .ok_or_else(|| Error::new(E_FAIL, "Windows did not see the display"))?;
        path.flags = DISPLAYCONFIG_PATH_ACTIVE;
        path.sourceInfo.Anonymous.modeInfoIdx = 0;
        path.targetInfo.Anonymous.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        path.targetInfo.refreshRate = DISPLAYCONFIG_RATIONAL {
            Numerator: self.size.hz,
            Denominator: 1,
        };
        path.targetInfo.scanLineOrdering = DISPLAYCONFIG_SCANLINE_ORDERING_PROGRESSIVE;
        let mode = DISPLAYCONFIG_MODE_INFO {
            infoType: DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE,
            id: path.sourceInfo.id,
            adapterId: path.sourceInfo.adapterId,
            Anonymous: DISPLAYCONFIG_MODE_INFO_0 {
                sourceMode: DISPLAYCONFIG_SOURCE_MODE {
                    width: self.size.width,
                    height: self.size.height,
                    pixelFormat: DISPLAYCONFIG_PIXELFORMAT_32BPP,
                    position: POINTL { x: 0, y: 0 },
                },
            },
        };
        apply(&(vec![path], vec![mode]))
    }

    /// Whether it is the only one that is on, at the size and rate that were asked for.
    fn is_alone(&self) -> Result<bool> {
        let (on, modes) = layout(QDC_ONLY_ACTIVE_PATHS)?;
        let fits = |path: &DISPLAYCONFIG_PATH_INFO| {
            let rate = path.targetInfo.refreshRate;
            // SAFETY: a path that is on has its mode among those that came with it.
            let mode = unsafe {
                modes
                    .get(path.sourceInfo.Anonymous.modeInfoIdx as usize)
                    .map(|mode| mode.Anonymous.sourceMode)
            };
            self.is_ours(path)
                && rate.Numerator.div_ceil(rate.Denominator.max(1)) == self.size.hz
                && mode
                    .is_some_and(|it| (it.width, it.height) == (self.size.width, self.size.height))
        };
        Ok(!on.is_empty() && on.iter().all(fits))
    }

    /// The name of it now, such as `\\.\DISPLAY5`. Windows may have turned the device's own screens on again, as
    /// when one is plugged in or it wakes; they go off first.
    pub(super) fn name(&self) -> Result<String> {
        if !self.is_alone()? {
            self.turn_on()?;
        }
        let on = layout(QDC_ONLY_ACTIVE_PATHS)?.0;
        let ours = on.iter().find(|path| self.is_ours(path));
        ours.map(device_of)
            .ok_or_else(|| Error::new(E_FAIL, "Feresa's display is off"))
    }
}

impl Drop for Virtual {
    fn drop(&mut self) {
        let _ = apply(&self.before);
        // SAFETY: closed once.
        unsafe { SwDeviceClose(self.device) };
    }
}
