//! Puts the service and the display on this device, and takes them away again.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use feresa_service::{ask_admin, folder_in_programs, once_free};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    DIGCF_ALLCLASSES, DiUninstallDevice, SP_COPY_STYLE, SP_DEVINFO_DATA, SPOST_PATH,
    SUOI_FORCEDELETE, SetupCopyOEMInfW, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo,
    SetupDiGetClassDevsW, SetupUninstallOEMInfW,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::Security::Cryptography::{
    CERT_CONTEXT, CERT_FIND_SUBJECT_STR_W, CERT_OPEN_STORE_FLAGS, CERT_QUERY_ENCODING_TYPE,
    CERT_STORE_ADD_REPLACE_EXISTING, CERT_STORE_PROV_SYSTEM_W, CERT_SYSTEM_STORE_LOCAL_MACHINE_ID,
    CERT_SYSTEM_STORE_LOCATION_SHIFT, CertAddEncodedCertificateToStore, CertCloseStore,
    CertDeleteCertificateFromStore, CertDuplicateCertificateContext, CertFindCertificateInStore,
    CertOpenStore, HCERTSTORE, PKCS_7_ASN_ENCODING, X509_ASN_ENCODING,
};
use windows::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, REG_MULTI_SZ, RRF_RT_REG_MULTI_SZ, RegDeleteTreeW, RegGetValueW,
    RegSetKeyValueW,
};
use windows::core::{HSTRING, PCWSTR, Result as WinResult, w};

use super::{SERVICE, SETTINGS, wide};
use crate::seal::Id;

const CERTIFICATE: &str = "Feresa screen driver";
const PROGRAM: &str = "feresa-screen.exe";
const SAID: &str = "setup.log";
/// The driver as `drivers/screen/build.ps1` made and signed it.
const DRIVER: [(&str, &[u8]); 3] = [
    (
        "FeresaScreen.inf",
        include_bytes!("../../../../drivers/screen/package/FeresaScreen.inf"),
    ),
    (
        "FeresaScreen.cat",
        include_bytes!("../../../../drivers/screen/package/FeresaScreen.cat"),
    ),
    (
        "FeresaScreen.dll",
        include_bytes!("../../../../drivers/screen/package/FeresaScreen.dll"),
    ),
];
const SIGNED_BY: &[u8] = include_bytes!("../../../../drivers/screen/package/FeresaScreen.cer");
/// How long the owner may take to say yes there, and the work after it.
const ACCEPTED_WITHIN: Duration = Duration::from_secs(180);

/// Only an administrator can write there, so no other program can change what runs with full rights.
pub(super) fn home() -> PathBuf {
    folder_in_programs("Feresa Screen")
}

fn id_of(text: &str) -> Option<Id> {
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    let mut id = [0; 32];
    for (at, byte) in id.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[at * 2..at * 2 + 2], 16).ok()?;
    }
    Some(id)
}

/// The devices that may use this one's screen.
pub(super) fn trusted() -> Vec<Id> {
    let mut text = vec![0u16; 1 << 14];
    let mut len = (text.len() * 2) as u32;
    // SAFETY: the buffer has the length that is said.
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &HSTRING::from(SETTINGS),
            w!("Devices"),
            RRF_RT_REG_MULTI_SZ,
            None,
            Some(text.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    if read.is_err() {
        return Vec::new();
    }
    let text = String::from_utf16_lossy(&text[..len as usize / 2]);
    text.split('\0').filter_map(id_of).collect()
}

fn trust(ids: &[Id]) -> WinResult<()> {
    let hex = |id: &Id| {
        id.iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    let list: Vec<u16> = ids
        .iter()
        .flat_map(|id| wide(&hex(id)))
        .chain([0])
        .collect();
    // SAFETY: the length is that of the list.
    unsafe {
        RegSetKeyValueW(
            HKEY_LOCAL_MACHINE,
            &HSTRING::from(SETTINGS),
            w!("Devices"),
            REG_MULTI_SZ.0,
            Some(list.as_ptr().cast()),
            (list.len() * 2) as u32,
        )
    }
    .ok()
}

pub(super) fn forget(id: &Id) -> WinResult<()> {
    let mut left = trusted();
    left.retain(|it| it != id);
    trust(&left)
}

/// Whether the part is on this device, running or not.
pub fn is_set_up() -> bool {
    SERVICE.is_set_up()
}

const STORES: [&str; 2] = ["Root", "TrustedPublisher"];
const DER: CERT_QUERY_ENCODING_TYPE =
    CERT_QUERY_ENCODING_TYPE(X509_ASN_ENCODING.0 | PKCS_7_ASN_ENCODING.0);

struct Store(HCERTSTORE);

impl Store {
    /// One of the device's, which count for everyone on it.
    fn open(name: &str) -> WinResult<Self> {
        let of = CERT_OPEN_STORE_FLAGS(
            CERT_SYSTEM_STORE_LOCAL_MACHINE_ID << CERT_SYSTEM_STORE_LOCATION_SHIFT,
        );
        let name = wide(name);
        // SAFETY: closed when dropped.
        unsafe {
            CertOpenStore(
                CERT_STORE_PROV_SYSTEM_W,
                DER,
                None,
                of,
                Some(name.as_ptr().cast()),
            )
            .map(Store)
        }
    }

    /// Every one of ours, of this build and of those before it.
    fn clear(&self) {
        let named = wide(CERTIFICATE);
        let mut last: *const CERT_CONTEXT = std::ptr::null();
        loop {
            // SAFETY: Windows frees `last`, and deleting frees the copy.
            unsafe {
                let before = (!last.is_null()).then_some(last);
                last = CertFindCertificateInStore(
                    self.0,
                    DER,
                    0,
                    CERT_FIND_SUBJECT_STR_W,
                    Some(named.as_ptr().cast()),
                    before,
                );
                if last.is_null() {
                    return;
                }
                let _ = CertDeleteCertificateFromStore(CertDuplicateCertificateContext(Some(last)));
            }
        }
    }

    fn add(&self) -> WinResult<()> {
        // SAFETY: a plain call.
        unsafe {
            CertAddEncodedCertificateToStore(
                Some(self.0),
                DER,
                SIGNED_BY,
                CERT_STORE_ADD_REPLACE_EXISTING,
                None,
            )
        }
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        // SAFETY: closed once.
        let _ = unsafe { CertCloseStore(Some(self.0), 0) };
    }
}

/// Windows' own names, such as `oem215.inf`, for our driver, whichever build of it.
fn drivers() -> Vec<String> {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let Ok(all) = fs::read_dir(Path::new(&windows).join("INF")) else {
        return Vec::new();
    };
    all.flatten()
        .filter(|it| {
            let name = it.file_name().to_string_lossy().to_ascii_lowercase();
            name.starts_with("oem")
                && name.ends_with(".inf")
                && fs::read(it.path()).is_ok_and(|text| is_ours(&text))
        })
        .filter_map(|it| it.file_name().into_string().ok())
        .collect()
}

fn is_ours(inf: &[u8]) -> bool {
    let ours = b"CatalogFile = FeresaScreen.cat";
    inf.windows(ours.len()).any(|at| at == ours)
}

/// Windows remembers the display and its monitor after they went, and keeps a driver as long as it does.
fn forget_devices() {
    for of in [w!("SWD\\FeresaScreen"), w!("DISPLAY\\FKA0001")] {
        // SAFETY: the list is closed once, after its last use.
        unsafe {
            let Ok(all) = SetupDiGetClassDevsW(None, of, None, DIGCF_ALLCLASSES) else {
                continue;
            };
            let mut device = SP_DEVINFO_DATA {
                cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            let mut at = 0;
            while SetupDiEnumDeviceInfo(all, at, &mut device).is_ok() {
                at += 1;
                let _ = DiUninstallDevice(HWND::default(), all, &device, 0, None);
            }
            let _ = SetupDiDestroyDeviceInfoList(all);
        }
    }
}

fn drop_driver(name: &str) -> WinResult<()> {
    // SAFETY: a plain call.
    unsafe { SetupUninstallOEMInfW(&HSTRING::from(name), SUOI_FORCEDELETE, None) }.ok()
}

fn add_driver(inf: &Path) -> WinResult<String> {
    let mut name = [0u16; 260];
    // SAFETY: the buffer says its length.
    unsafe {
        SetupCopyOEMInfW(
            &HSTRING::from(inf),
            PCWSTR::null(),
            SPOST_PATH,
            SP_COPY_STYLE(0),
            Some(&mut name),
            None,
            None,
        )?;
    }
    let whole = PathBuf::from(super::text_of(&name));
    let name = whole.file_name().unwrap_or_default();
    Ok(name.to_string_lossy().into_owned())
}

fn put_in(ids: &[String]) -> Result<(), String> {
    let why =
        |what: &'static str| move |err: windows::core::Error| format!("{what}: {}", err.message());
    let file = |what: &'static str| move |err: io::Error| format!("{what}: {err}");
    let trusted: Option<Vec<Id>> = ids.iter().map(|id| id_of(id)).collect();
    let Some(trusted) = trusted.filter(|ids| !ids.is_empty()) else {
        return Err("No device was named.".into());
    };
    let home = home();
    fs::create_dir_all(home.join("driver")).map_err(file("The folder could not be made"))?;
    SERVICE
        .stop()
        .map_err(why("The one from before does not stop"))?;
    let own = std::env::current_exe().map_err(file("The program was not found"))?;
    let program = home.join(PROGRAM);
    once_free(|| fs::copy(&own, &program)).map_err(file("The program could not be copied"))?;

    for name in STORES {
        let store = Store::open(name).map_err(why("The certificates could not be opened"))?;
        store.clear();
        store.add().map_err(why("The certificate was not taken"))?;
    }
    forget_devices();
    let before = drivers();
    for (name, bytes) in DRIVER {
        fs::write(home.join("driver").join(name), bytes)
            .map_err(file("The display could not be copied"))?;
    }
    let now = add_driver(&home.join("driver").join(DRIVER[0].0))
        .map_err(why("Windows did not take the display"))?;
    for old in before.iter().filter(|old| !old.eq_ignore_ascii_case(&now)) {
        // One left over is only a few files.
        let _ = drop_driver(old);
    }

    trust(&trusted).map_err(why("The devices could not be written down"))?;
    SERVICE
        .start(&program)
        .map_err(why("The service did not start"))
}

fn take_out() -> Result<(), String> {
    let mut left = Vec::new();
    if let Err(err) = SERVICE.remove() {
        left.push(format!("the service: {}", err.message()));
    }
    forget_devices();
    for name in drivers() {
        if let Err(err) = drop_driver(&name) {
            left.push(format!("the display {name}: {}", err.message()));
        }
    }
    for name in STORES {
        match Store::open(name) {
            Ok(store) => store.clear(),
            Err(err) => left.push(format!("a certificate: {}", err.message())),
        }
    }
    // SAFETY: a plain call.
    let _ = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, &HSTRING::from(SETTINGS)) };
    if home().exists()
        && let Err(err) = once_free(|| fs::remove_dir_all(home()))
    {
        left.push(format!("its folder: {err}"));
    }
    if left.is_empty() {
        Ok(())
    } else {
        Err(format!("Left behind: {}", left.join(", ")))
    }
}

/// Needs an administrator, and leaves the reason in a file when it does not work.
pub fn install(ids: &[String]) -> ExitCode {
    let done = put_in(ids);
    let program = home().join(PROGRAM);
    if done.is_err() && is_set_up() && program.exists() {
        // The one from before works on.
        let _ = SERVICE.start(&program);
    }
    let said = home().join(SAID);
    let _ = fs::write(said, done.as_ref().err().map_or("", String::as_str));
    if done.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Needs an administrator.
pub fn remove() -> ExitCode {
    match take_out() {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

/// Asks at this device's screen to put it in, for the devices with these keys. Blocks until that is done.
pub fn set_up(ids: &[String]) -> Result<(), String> {
    let with = format!("screen-install {}", ids.join(" "));
    let own = std::env::current_exe().map_err(|err| err.to_string())?;
    match ask_admin(&own, &with, None, ACCEPTED_WITHIN) {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
            return Err("It was not allowed there.".into());
        }
        Err(err) => return Err(format!("Windows did not ask for it: {err}")),
    }
    let why = fs::read_to_string(home().join(SAID)).unwrap_or_default();
    Err(if why.is_empty() {
        "It was not put in.".into()
    } else {
        why
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_key_is_a_device() {
        assert_eq!(id_of(&"0a".repeat(32)), Some([10; 32]));
        assert_eq!(id_of(&"0a".repeat(31)), None);
        assert_eq!(id_of(&"0g".repeat(32)), None);
        assert_eq!(id_of(&"é".repeat(32)), None);
    }

    #[test]
    fn our_driver_is_known_by_what_it_says_of_itself() {
        assert!(is_ours(DRIVER[0].1));
        assert!(!is_ours(b"CatalogFile = Other.cat"));
    }
}
