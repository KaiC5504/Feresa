//! Whether Windows sends an address through a proxy, which this downloader would go around.

use std::net::IpAddr;
use std::ptr::null;

use tauri::Url;
use windows_sys::Win32::Foundation::GlobalFree;
use windows_sys::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_AUTO_DETECT_TYPE_DHCP, WINHTTP_AUTO_DETECT_TYPE_DNS_A,
    WINHTTP_AUTOPROXY_AUTO_DETECT, WINHTTP_AUTOPROXY_CONFIG_URL, WINHTTP_AUTOPROXY_OPTIONS,
    WINHTTP_CURRENT_USER_IE_PROXY_CONFIG, WINHTTP_PROXY_INFO, WinHttpCloseHandle,
    WinHttpGetIEProxyConfigForCurrentUser, WinHttpGetProxyForUrl, WinHttpOpen,
};
use windows_sys::core::PWSTR;

use super::files::wide;

struct Settings {
    /// "Automatically detect settings", which is on by default and mostly finds nothing.
    detects: bool,
    script: Option<String>,
    fixed: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Automatic {
    Proxy,
    Direct,
    NoAnswer,
}

/// A fixed proxy counts even for an address on its list of exceptions.
pub fn applies(url: &Url) -> bool {
    if loopback(url) {
        return false;
    }
    let Some(settings) = settings() else {
        return false;
    };
    let automatic = if settings.detects || settings.script.is_some() {
        automatic(url, &settings)
    } else {
        Automatic::NoAnswer
    };
    decide(&settings, automatic)
}

fn decide(settings: &Settings, automatic: Automatic) -> bool {
    match automatic {
        Automatic::Proxy => true,
        Automatic::Direct => false,
        // A script that does not load may still be one that sends everything through a proxy.
        Automatic::NoAnswer => settings.script.is_some() || settings.fixed.is_some(),
    }
}

/// Browsers never use a proxy for the PC itself.
fn loopback(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    host == "localhost"
        || host.ends_with(".localhost")
        || host
            .trim_matches(['[', ']'])
            .parse()
            .is_ok_and(|address: IpAddr| address.is_loopback())
}

fn settings() -> Option<Settings> {
    let mut config = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
    // SAFETY: `config` is a valid place for the answer, whose strings `taken` frees.
    unsafe {
        if WinHttpGetIEProxyConfigForCurrentUser(&mut config) == 0 {
            return None;
        }
        taken(config.lpszProxyBypass);
        Some(Settings {
            detects: config.fAutoDetect != 0,
            script: taken(config.lpszAutoConfigUrl),
            fixed: taken(config.lpszProxy),
        })
    }
}

fn automatic(url: &Url, settings: &Settings) -> Automatic {
    let script = settings.script.as_deref().map(wide);
    let mut options = WINHTTP_AUTOPROXY_OPTIONS {
        fAutoLogonIfChallenged: 1,
        ..Default::default()
    };
    if settings.detects {
        options.dwFlags |= WINHTTP_AUTOPROXY_AUTO_DETECT;
        options.dwAutoDetectFlags = WINHTTP_AUTO_DETECT_TYPE_DHCP | WINHTTP_AUTO_DETECT_TYPE_DNS_A;
    }
    if let Some(script) = &script {
        options.dwFlags |= WINHTTP_AUTOPROXY_CONFIG_URL;
        options.lpszAutoConfigUrl = script.as_ptr();
    }
    let mut info = WINHTTP_PROXY_INFO::default();
    // SAFETY: every string ends with a zero and outlives the calls; the session is closed after its
    // only use, and the answer's strings are freed by `taken`.
    unsafe {
        let session = WinHttpOpen(null(), WINHTTP_ACCESS_TYPE_NO_PROXY, null(), null(), 0);
        if session.is_null() {
            return Automatic::NoAnswer;
        }
        let found = WinHttpGetProxyForUrl(
            session,
            wide(url.as_str()).as_ptr(),
            &mut options,
            &mut info,
        );
        WinHttpCloseHandle(session);
        if found == 0 {
            return Automatic::NoAnswer;
        }
        taken(info.lpszProxyBypass);
        match taken(info.lpszProxy) {
            Some(_) => Automatic::Proxy,
            None => Automatic::Direct,
        }
    }
}

/// The string WinHTTP allocated, now ours and freed; `None` for none or an empty one.
///
/// # Safety
/// `text` is null or a string from WinHTTP that nothing uses afterwards.
unsafe fn taken(text: PWSTR) -> Option<String> {
    if text.is_null() {
        return None;
    }
    // SAFETY: the caller's promise; WinHTTP's strings end with a zero.
    unsafe {
        let len = (0..).take_while(|&at| *text.add(at) != 0).count();
        let copy = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        GlobalFree(text.cast());
        (!copy.is_empty()).then_some(copy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proxy_of_any_kind_leaves_the_download_to_the_browser() {
        let set = |detects, script: Option<&str>, fixed: Option<&str>| Settings {
            detects,
            script: script.map(str::to_string),
            fixed: fixed.map(str::to_string),
        };
        let script = Some("http://proxy.example/proxy.pac");
        let fixed = Some("proxy.example:8080");
        for (settings, automatic, applies) in [
            (set(false, None, None), Automatic::NoAnswer, false),
            (set(true, None, None), Automatic::NoAnswer, false),
            (set(true, None, None), Automatic::Proxy, true),
            (set(true, None, fixed), Automatic::NoAnswer, true),
            (set(false, None, fixed), Automatic::NoAnswer, true),
            (set(false, script, None), Automatic::Proxy, true),
            (set(false, script, None), Automatic::Direct, false),
            (set(false, script, None), Automatic::NoAnswer, true),
        ] {
            assert_eq!(decide(&settings, automatic), applies);
        }
    }

    #[test]
    fn the_pc_itself_is_never_behind_a_proxy() {
        for (address, own) in [
            ("http://localhost:5173/a.zip", true),
            ("http://127.0.0.1:8080/a.zip", true),
            ("http://[::1]/a.zip", true),
            ("https://example.com/a.zip", false),
            ("http://10.0.0.1/a.zip", false),
            ("http://localhost.example.com/a.zip", false),
        ] {
            assert_eq!(loopback(&Url::parse(address).unwrap()), own, "{address}");
        }
    }
}
