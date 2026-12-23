//! Where the page in front lies in Feresa's window, and whose the keyboard is.

use std::time::Duration;

use serde_json::json;
use tauri::{Manager, WebviewWindow};
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller3;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetCursorPos, GetForegroundWindow, IsChild, WindowFromPoint,
};
use windows::core::Interface;
use wry::WebViewExtWindows;

use super::Pages;
use crate::browser::area::Rounded;
use crate::browser::cdp;
use crate::browser::main_thread::{Reply, after};

const STILL_WITHIN: Duration = Duration::from_millis(300);
/// For a page Claude opened before the owner had any page in view.
const NO_AREA_YET: Rounded = Rounded {
    x: 0.0,
    y: 0.0,
    width: 1280.0,
    height: 800.0,
    radius: 0.0,
};

impl Pages {
    pub fn place(&mut self, id: Option<String>, area: Option<Rounded>) {
        if let Some(area) = area {
            self.area = Some(area);
            self.window = self.window_size();
        }
        self.front = id;
        self.lay_out();
    }

    pub fn cut_holes(&mut self, holes: Vec<Rounded>) {
        self.holes = holes;
        self.lay_out();
    }

    fn main_window(&self) -> Option<WebviewWindow> {
        self.app.get_webview_window("main")
    }

    /// Pixels in one of the interface's own. Windows' larger text raises it above the screen's.
    fn scale(&self) -> Option<f64> {
        let (mut scale, mut zoom) = (0.0, 1.0);
        if let Some(interface) = &self.interface {
            // SAFETY: a live page, called on the main thread.
            unsafe {
                let _ = interface.ZoomFactor(&mut zoom);
                if let Ok(interface) = interface.cast::<ICoreWebView2Controller3>() {
                    let _ = interface.RasterizationScale(&mut scale);
                }
            }
        }
        if scale > 0.0 && zoom > 0.0 {
            return Some(scale * zoom);
        }
        self.main_window()?.scale_factor().ok()
    }

    fn window_size(&self) -> (f64, f64) {
        let size = self.main_window().and_then(|window| {
            let scale = self.scale()?;
            Some(window.inner_size().ok()?.to_logical::<f64>(scale))
        });
        size.map_or((0.0, 0.0), |size| (size.width, size.height))
    }

    pub(super) fn window_changed(&mut self) {
        // The page area reaches to the window's right and bottom, so it grows with the window before
        // the interface has measured it again.
        let (width, height) = self.window_size();
        if let Some(area) = &mut self.area
            && width > 0.0
            && height > 0.0
        {
            area.width = (area.width + width - self.window.0).max(0.0);
            area.height = (area.height + height - self.window.1).max(0.0);
            self.window = (width, height);
        }
        self.lay_out();
    }

    pub(super) fn window_moved(&mut self) {
        for page in self.pages.values().filter(|page| page.visible) {
            page.moved();
        }
    }

    /// Puts the page in front in its area and hides every other, those Claude works in only from
    /// sight.
    pub(super) fn lay_out(&mut self) {
        let window = self.main_window();
        let is_shown = window.as_ref().is_some_and(|window| {
            window.is_visible().unwrap_or(true) && !window.is_minimized().unwrap_or(false)
        });
        let scale = self.scale();
        let front = self.front.clone().filter(|_| is_shown);
        if let (Some(id), Some(area), Some(scale)) = (&front, &self.area, scale)
            && let Some(page) = self.pages.get_mut(id)
        {
            // It may have been promised the keyboard before it was there.
            let is_new = page.show(area, &self.holes, scale, self.is_joined);
            if is_new && self.keyboard.page() == Some(id) {
                self.give_keyboard();
            }
        }
        // After the new one is up, or the interface would show for a moment between them.
        let area = self
            .area
            .filter(|area| area.width > 0.0 && area.height > 0.0);
        let others = self.pages.iter_mut();
        let others = others.filter(|(id, _)| Some(*id) != front.as_ref());
        let mut hidden = Vec::new();
        for (id, page) in others {
            let to_look = page.is_seen || !page.work.is_on;
            if page.work.is_on {
                page.work_unseen(&area.unwrap_or(NO_AREA_YET), scale.unwrap_or(1.0));
            } else if page.visible {
                page.hide();
            } else {
                continue;
            }
            if to_look {
                hidden.push(id.clone());
            }
        }
        self.watch_files();
        for id in hidden {
            // What was typed last must be known before an update looks.
            self.look(&id);
        }
    }

    fn is_in_front(&self, id: &str) -> bool {
        self.front.as_deref() == Some(id) && self.pages.get(id).is_some_and(|page| page.is_seen)
    }

    fn feresa_is_in_front(&self) -> bool {
        let window = self.main_window().and_then(|window| window.hwnd().ok());
        // SAFETY: only reads which window is in front.
        window
            .is_some_and(|window| unsafe { GetAncestor(GetForegroundWindow(), GA_ROOT) == window })
    }

    pub fn focus(&mut self, id: Option<String>) {
        let is_a_page = id.is_some();
        self.keyboard.is_for(id);
        if is_a_page {
            self.give_keyboard();
        } else {
            self.give_interface_keyboard();
        }
    }

    fn give_interface_keyboard(&self) {
        if self.feresa_is_in_front()
            && let Some(window) = self.main_window()
        {
            let interface: &tauri::Webview = window.as_ref();
            let _ = interface.set_focus();
        }
    }

    /// Hands the keyboard to the page it belongs to. While another program is in front that waits:
    /// WebView2 would pull Feresa there.
    fn give_keyboard(&mut self) {
        let page = self.keyboard.page().filter(|id| self.is_in_front(id));
        if let Some(page) = page.and_then(|id| self.pages.get(id))
            && let Some(view) = &page.view
            && self.feresa_is_in_front()
        {
            let _ = view.focus();
            self.keyboard.is_given();
        }
    }

    /// Windows gives the interface the keyboard as Feresa comes back.
    pub(super) fn give_back_keyboard(&mut self) {
        if self.keyboard.returns() {
            self.give_keyboard();
        }
    }

    pub fn window_is(&mut self, in_front: bool, by_click: bool) {
        self.keyboard.window_is(in_front, by_click);
    }

    pub fn pressed(&mut self, id: &str) {
        self.keyboard.is_pressed(id);
    }

    pub fn keyboard_moved(&mut self, id: &str, got: bool) {
        if !got {
            self.keyboard.is_lost(id, self.feresa_is_in_front());
        } else if !self.keyboard.is_taken(id, self.is_mouse_down_in(id)) {
            self.give_interface_keyboard();
        }
    }

    /// The word of the click itself may still be on its way.
    fn is_mouse_down_in(&self, id: &str) -> bool {
        let page = self.pages.get(id).and_then(|page| page.view.as_ref());
        page.is_some_and(|view| is_mouse_down_in(view.hwnd()))
    }

    pub fn still(&mut self, id: &str, reply: Reply<Option<String>>) {
        // WebView2 never answers this for a hidden page.
        let page = self.core(id).filter(|_| self.is_in_front(id));
        let Some(core) = page else {
            reply.send(None);
            return;
        };
        let late = reply.clone();
        after(&self.app, STILL_WITHIN, move || late.send(None));
        let ask = json!({ "format": "jpeg", "quality": 80, "optimizeForSpeed": true });
        cdp::call(&core, "Page.captureScreenshot", ask, move |answer| {
            let picture = answer.ok().and_then(|answer| {
                let data = answer["data"].as_str()?;
                Some(format!("data:image/jpeg;base64,{data}"))
            });
            reply.send(picture);
        });
    }
}

fn is_mouse_down_in(window: HWND) -> bool {
    let mut at = POINT::default();
    // SAFETY: only reads the mouse and what window it is over.
    unsafe {
        [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON]
            .iter()
            .any(|button| GetAsyncKeyState(i32::from(button.0)) < 0)
            && GetCursorPos(&mut at).is_ok()
            && IsChild(window, WindowFromPoint(at)).as_bool()
    }
}
