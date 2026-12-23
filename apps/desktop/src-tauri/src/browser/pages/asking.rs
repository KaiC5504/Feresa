//! What a page asks the owner for, from WebView2's event to his answer.

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use tauri::AppHandle;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    GetNonDefaultPermissionSettingsCompletedHandler, LaunchingExternalUriSchemeEventHandler,
    PermissionRequestedEventHandler, ScreenCaptureStartingEventHandler,
    SetPermissionStateCompletedHandler,
};
use windows::core::{HSTRING, Interface, Result};

use super::{Pages, here};
use crate::browser::asks::{self, Permission, SitePermission, Wish};
use crate::browser::main_thread::Reply;
use crate::browser::view::{Name, flag, text};
use crate::browser::{ASK_EVENT, ASK_GONE_EVENT, shell, tell, tell_notice};

/// A script can cause a hundred a second.
const NOTICE_AGAIN_AFTER: Duration = Duration::from_secs(5);

const KINDS: [(COREWEBVIEW2_PERMISSION_KIND, Permission); 5] = [
    (COREWEBVIEW2_PERMISSION_KIND_CAMERA, Permission::Camera),
    (
        COREWEBVIEW2_PERMISSION_KIND_MICROPHONE,
        Permission::Microphone,
    ),
    (
        COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION,
        Permission::Location,
    ),
    (
        COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS,
        Permission::Notifications,
    ),
    (
        COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ,
        Permission::Clipboard,
    ),
];

/// WebView2's question, open until this is dropped. It is a no until the owner says yes.
struct Held {
    args: ICoreWebView2PermissionRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
}

impl Held {
    fn answer(self, allow: bool, keep: bool) {
        let answered = set(&self.args, allow, keep);
        if let Err(err) = answered {
            eprintln!("a page did not get its answer: {err}");
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: on the main thread, where it was made, and once.
        let _ = unsafe { self.deferral.Complete() };
    }
}

fn set(args: &ICoreWebView2PermissionRequestedEventArgs, allow: bool, keep: bool) -> Result<()> {
    let state = if allow {
        COREWEBVIEW2_PERMISSION_STATE_ALLOW
    } else {
        COREWEBVIEW2_PERMISSION_STATE_DENY
    };
    // SAFETY: the arguments of an event that is running or deferred, on the main thread.
    unsafe {
        args.SetState(state)?;
        args.cast::<ICoreWebView2PermissionRequestedEventArgs3>()?
            .SetSavesInProfile(keep)
    }
}

/// WebView2 itself would ask in a window of its own, or allow without asking.
///
/// # Safety
/// `page` must be live, and this the main thread.
pub unsafe fn listen(page: &ICoreWebView2, name: &Name) -> Result<()> {
    let own = name.clone();
    let permission = PermissionRequestedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        set(&args, false, false)?;
        let mut kind = COREWEBVIEW2_PERMISSION_KIND_UNKNOWN_PERMISSION;
        // SAFETY: the arguments of a running event.
        unsafe { args.PermissionKind(&mut kind)? };
        if kind == COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS {
            // After a no the page's later downloads would never be told, not even a clicked one.
            // `Downloads` has limits of its own.
            return set(&args, true, false);
        }
        let asked = KINDS.iter().find(|(of, _)| *of == kind);
        let Some((_, permission)) = asked else {
            return Ok(());
        };
        let Some(site) = asks::site(&text(|to| unsafe { args.Uri(to) })) else {
            return Ok(());
        };
        let by_owner = flag(|to| unsafe { args.IsUserInitiated(to) });
        let deferral = unsafe { args.GetDeferral()? };
        let held = Held { args, deferral };
        let (id, permission) = (own.now(), *permission);
        here(move |pages| pages.asks_permission(&id, site, permission, by_owner, held));
        Ok(())
    }));
    let screen = ScreenCaptureStartingEventHandler::create(Box::new(|_, args| {
        args.map_or(Ok(()), |args| unsafe { args.SetCancel(true) })
    }));
    let own = name.clone();
    let program = LaunchingExternalUriSchemeEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        // Feresa starts it itself, after the owner's yes.
        unsafe { args.SetCancel(true)? };
        let address = text(|to| unsafe { args.Uri(to) });
        let from = text(|to| unsafe { args.InitiatingOrigin(to) });
        let by_owner = flag(|to| unsafe { args.IsUserInitiated(to) });
        let id = own.now();
        here(move |pages| pages.asks_program(&id, &address, &from, by_owner));
        Ok(())
    }));
    unsafe {
        page.add_PermissionRequested(&permission, &mut 0)?;
        page.cast::<ICoreWebView2_27>()?
            .add_ScreenCaptureStarting(&screen, &mut 0)?;
        page.cast::<ICoreWebView2_18>()?
            .add_LaunchingExternalUriScheme(&program, &mut 0)
    }
}

impl Pages {
    fn asks_permission(
        &mut self,
        id: &str,
        site: String,
        permission: Permission,
        by_owner: bool,
        held: Held,
    ) {
        // Every file has the same site, so an answer for one must not be kept for all.
        let keep = site.starts_with("http");
        let answer = Box::new(move |allow| held.answer(allow, keep));
        self.ask(id, site, Wish::Permission { permission }, by_owner, answer);
    }

    pub fn asks_program(&mut self, id: &str, address: &str, from: &str, by_owner: bool) {
        let Some(site) = asks::site(from) else { return };
        let (scheme, address) = match asks::program(address) {
            Ok(program) => program,
            Err(why) => return self.notice_now_and_then(why),
        };
        let app = self.app.clone();
        let answer = Box::new(move |allow| {
            if allow {
                start_program(&app, address);
            }
        });
        self.ask(id, site, Wish::Program { scheme }, by_owner, answer);
    }

    fn ask(
        &mut self,
        id: &str,
        site: String,
        wish: Wish,
        by_owner: bool,
        answer: Box<dyn FnOnce(bool)>,
    ) {
        let Some(page) = self.pages.get_mut(id) else {
            return;
        };
        if let Some(ask) = self.asks.add(id, site, wish, by_owner, answer) {
            page.work
                .note("The page asks for something only the owner can allow, on its tab.".into());
            tell(&self.app, ASK_EVENT, ask);
        }
    }

    pub fn answer(&mut self, ask: u64, allow: bool) {
        self.asks.answer(ask, allow);
    }

    pub fn end_asks(&mut self, id: &str) {
        for ask in self.asks.end(id) {
            tell(&self.app, ASK_GONE_EVENT, ask);
        }
    }

    pub fn notice_now_and_then(&mut self, text: String) {
        let noticed = self.noticed.as_ref();
        if noticed.is_none_or(|at| at.elapsed() > NOTICE_AGAIN_AFTER) {
            self.noticed = Some(Instant::now());
            tell_notice(&self.app, text);
        }
    }

    fn profile(&self) -> Option<ICoreWebView2Profile4> {
        let keeper = self.keeper()?.cast::<ICoreWebView2_13>().ok()?;
        // SAFETY: a live page, called on the main thread.
        unsafe { keeper.Profile() }.ok()?.cast().ok()
    }

    /// What the owner decided for a site.
    pub fn permissions(&mut self, site: String, reply: Reply<Vec<SitePermission>>) {
        if !self.is_on() && !self.folder.exists() {
            reply.send(Vec::new());
            return;
        }
        self.when_on(move |pages, _| {
            let Some(profile) = pages.profile() else {
                reply.send(Vec::new());
                return;
            };
            let told = reply.clone();
            let listed =
                GetNonDefaultPermissionSettingsCompletedHandler::create(Box::new(move |_, all| {
                    let found = all.map(|all| decided(&all, &site)).unwrap_or_default();
                    told.send(found);
                    Ok(())
                }));
            // SAFETY: a live profile, called on the main thread.
            if unsafe { profile.GetNonDefaultPermissionSettings(&listed) }.is_err() {
                reply.send(Vec::new());
            }
        });
    }

    /// `None` lets the site ask again.
    pub fn set_permission(
        &mut self,
        site: String,
        permission: Permission,
        allowed: Option<bool>,
        reply: Reply<std::result::Result<(), String>>,
    ) {
        const NOT_KEPT: &str = "The choice could not be kept.";
        self.when_on(move |pages, _| {
            let Some(profile) = pages.profile() else {
                reply.send(Err(NOT_KEPT.into()));
                return;
            };
            let state = match allowed {
                Some(true) => COREWEBVIEW2_PERMISSION_STATE_ALLOW,
                Some(false) => COREWEBVIEW2_PERMISSION_STATE_DENY,
                None => COREWEBVIEW2_PERMISSION_STATE_DEFAULT,
            };
            let kind = KINDS.iter().find(|(_, of)| *of == permission);
            let kind = kind.map_or(COREWEBVIEW2_PERMISSION_KIND_UNKNOWN_PERMISSION, |it| it.0);
            let told = reply.clone();
            let done = SetPermissionStateCompletedHandler::create(Box::new(move |result| {
                told.send(result.map_err(|_| NOT_KEPT.into()));
                Ok(())
            }));
            // SAFETY: a live profile, called on the main thread.
            let asked =
                unsafe { profile.SetPermissionState(kind, &HSTRING::from(site), state, &done) };
            if asked.is_err() {
                reply.send(Err(NOT_KEPT.into()));
            }
        });
    }
}

/// The owner may first have to answer Windows, which waits on this thread.
fn start_program(app: &AppHandle, address: String) {
    let app = app.clone();
    thread::spawn(move || {
        if let Err(why) = shell::open(Path::new(&address)) {
            tell_notice(&app, why);
        }
    });
}

fn decided(all: &ICoreWebView2PermissionSettingCollectionView, site: &str) -> Vec<SitePermission> {
    let mut count = 0;
    // SAFETY: a live list, read on the main thread.
    let _ = unsafe { all.Count(&mut count) };
    let settings = (0..count).filter_map(|at| unsafe { all.GetValueAtIndex(at) }.ok());
    settings
        .filter_map(|setting| {
            let origin = text(|to| unsafe { setting.PermissionOrigin(to) });
            let mut kind = COREWEBVIEW2_PERMISSION_KIND_UNKNOWN_PERMISSION;
            let mut state = COREWEBVIEW2_PERMISSION_STATE_DEFAULT;
            unsafe {
                setting.PermissionKind(&mut kind).ok()?;
                setting.PermissionState(&mut state).ok()?;
            }
            let (_, permission) = KINDS.iter().find(|(of, _)| *of == kind)?;
            let is_its = asks::site(&origin).as_deref() == Some(site);
            let is_decided = state != COREWEBVIEW2_PERMISSION_STATE_DEFAULT;
            (is_its && is_decided).then_some(SitePermission {
                permission: *permission,
                allowed: state == COREWEBVIEW2_PERMISSION_STATE_ALLOW,
            })
        })
        .collect()
}
