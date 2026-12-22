//! What the interface is told of a page.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use webview2_com::GetFaviconCompletedHandler;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG, ICoreWebView2_15,
};
use windows::Win32::System::Com::IStream;
use windows::core::Interface;

use super::{Pages, here};
use crate::browser::main_thread::after;
use crate::browser::{STATE_EVENT, tell};

/// A page can change its title or address without end, thousands of times a second.
const TELL_EVERY: Duration = Duration::from_millis(33);
/// It goes along with every state.
const MAX_ICON: usize = 200_000;

impl Pages {
    /// Reads the page and tells the interface if anything is new.
    pub fn refresh(&mut self, id: &str) {
        let Some(page) = self.pages.get(id) else {
            return;
        };
        let opener = page.opener.as_ref();
        let opener_is_open = opener.is_some_and(|opener| self.pages.contains_key(opener));
        let Some(page) = self.pages.get_mut(id) else {
            return;
        };
        page.downloading = self.downloads.holds(id);
        let state = page.state(id, opener_is_open);
        if page.is_news(&state) {
            tell(&self.app, STATE_EVENT, state);
        }
    }

    /// `refresh` for what a page can do without end: now, or soon if it was told just before.
    pub fn changed(&mut self, id: &str) {
        let Some(page) = self.pages.get_mut(id) else {
            return;
        };
        let wait = page.may_tell_in(TELL_EVERY);
        if wait == Some(Duration::ZERO) {
            self.refresh(id);
        } else if let Some(wait) = wait {
            let id = id.to_string();
            after(&self.app, wait, || here(move |pages| pages.refresh(&id)));
        }
    }

    pub fn fetch_icon(&mut self, id: &str) {
        let Some(page) = self.pages.get_mut(id) else {
            return;
        };
        let Some(icons) = page
            .core()
            .and_then(|core| core.cast::<ICoreWebView2_15>().ok())
        else {
            return;
        };
        // One at a time; the newest is fetched once this one is here.
        page.icon_changed = page.fetching_icon;
        if std::mem::replace(&mut page.fetching_icon, true) {
            return;
        }
        let own = id.to_string();
        let fetched = GetFaviconCompletedHandler::create(Box::new(move |_, image| {
            let png = image.map(|image| read_all(&image)).unwrap_or_default();
            let fits = !png.is_empty() && png.len() <= MAX_ICON;
            let icon = fits.then(|| format!("data:image/png;base64,{}", STANDARD.encode(png)));
            here(move |pages| {
                let Some(page) = pages.pages.get_mut(&own) else {
                    return;
                };
                page.icon = icon;
                page.fetching_icon = false;
                if page.icon_changed {
                    pages.fetch_icon(&own);
                }
                pages.changed(&own);
            });
            Ok(())
        }));
        // SAFETY: a live page, called on the main thread.
        let asked = unsafe { icons.GetFavicon(COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG, &fetched) };
        page.fetching_icon = asked.is_ok();
    }
}

fn read_all(stream: &IStream) -> Vec<u8> {
    let mut all = Vec::new();
    let mut part = [0u8; 4096];
    loop {
        let mut read = 0;
        // SAFETY: the buffer and its length belong together.
        let result =
            unsafe { stream.Read(part.as_mut_ptr().cast(), part.len() as u32, Some(&mut read)) };
        if result.is_err() || read == 0 {
            return all;
        }
        all.extend_from_slice(&part[..read as usize]);
    }
}
