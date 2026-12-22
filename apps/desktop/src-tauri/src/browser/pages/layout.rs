//! Where the page in front lies in Feresa's window, and whose the keyboard is.

use std::time::{Duration, Instant};

use serde_json::json;
use tauri::{Manager, WebviewWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, GetForegroundWindow};

use super::Pages;
use crate::browser::area::Rounded;
use crate::browser::cdp;
use crate::browser::main_thread::{Reply, after};

/// A click moves the keyboard within this time.
const PRESS_MOVES_WITHIN: Duration = Duration::from_secs(1);
const STILL_WITHIN: Duration = Duration::from_millis(300);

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

    fn window_size(&self) -> (f64, f64) {
        let size = self.main_window().and_then(|window| {
            let scale = window.scale_factor().ok()?;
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

    /// Puts the page in front in its area and hides every other.
    pub(super) fn lay_out(&mut self) {
        let window = self.main_window();
        let is_shown = window.as_ref().is_some_and(|window| {
            window.is_visible().unwrap_or(true) && !window.is_minimized().unwrap_or(false)
        });
        let scale = window.and_then(|window| window.scale_factor().ok());
        let front = self.front.clone().filter(|_| is_shown);
        if let (Some(id), Some(area), Some(scale)) = (&front, &self.area, scale)
            && let Some(page) = self.pages.get_mut(id)
        {
            page.show(area, &self.holes, scale);
        }
        // After the new one is up, or the interface would show for a moment between them.
        let hidden: Vec<String> = self
            .pages
            .iter()
            .filter(|(id, page)| page.visible && Some(*id) != front.as_ref())
            .map(|(id, _)| id.clone())
            .collect();
        for id in hidden {
            if let Some(page) = self.pages.get_mut(&id) {
                page.hide();
            }
            // What was typed last must be known before an update looks.
            self.look(&id);
        }
    }

    fn is_in_front(&self, id: &str) -> bool {
        self.front.as_deref() == Some(id) && self.pages.get(id).is_some_and(|page| page.visible)
    }

    fn feresa_is_in_front(&self) -> bool {
        let window = self.main_window().and_then(|window| window.hwnd().ok());
        // SAFETY: only reads which window is in front.
        window
            .is_some_and(|window| unsafe { GetAncestor(GetForegroundWindow(), GA_ROOT) == window })
    }

    pub fn focus(&mut self, id: Option<String>) {
        self.keyboard = id;
        if self.keyboard.is_some() {
            self.give_keyboard(false);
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
    /// WebView2 would pull Feresa there. Windows gives the interface the keyboard as Feresa comes
    /// back, unless a click on the way in already chose.
    pub(super) fn give_keyboard(&mut self, coming_back: bool) {
        let Some(id) = self.keyboard.clone().filter(|id| self.is_in_front(id)) else {
            return;
        };
        if !(coming_back && is_mouse_down())
            && self.feresa_is_in_front()
            && let Some(page) = self.pages.get(&id)
            && let Some(view) = &page.view
        {
            let _ = view.focus();
        }
    }

    pub fn pressed(&mut self) {
        self.pressed = Some(Instant::now());
    }

    /// Only a click or the interface gives a page the keyboard: one that takes it by itself would
    /// catch what the owner types elsewhere.
    pub fn keyboard_moved(&mut self, id: &str, got: bool) {
        let is_its = self.keyboard.as_deref() == Some(id);
        let is_pressed = self
            .pressed
            .is_some_and(|at| at.elapsed() < PRESS_MOVES_WITHIN);
        if got && !is_its && !is_pressed && !is_mouse_down() {
            self.give_interface_keyboard();
        } else if got {
            self.keyboard = Some(id.into());
        } else if is_its && self.feresa_is_in_front() {
            self.keyboard = None;
        }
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

fn is_mouse_down() -> bool {
    // SAFETY: only reads the mouse buttons.
    [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON]
        .iter()
        .any(|button| unsafe { GetAsyncKeyState(i32::from(button.0)) } < 0)
}
