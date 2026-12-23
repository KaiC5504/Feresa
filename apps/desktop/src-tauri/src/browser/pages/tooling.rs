//! The developer tools' side of a page, the screen it shows as, and local files that change.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};

use super::{Pages, here};
use crate::browser::changes::{self, Stamp};
use crate::browser::main_thread::{after, aside};
use crate::browser::tools::{self, AGAIN, HEARD, Level, Screen, ToolEvent};
use crate::browser::{TOOL_EVENT, cdp, tell, watch};

const LOOK_AT_FILES_EVERY: Duration = Duration::from_millis(400);

impl Pages {
    pub fn set_tools(&mut self, id: &str, level: Level) {
        let Some(page) = self.pages.get_mut(id) else {
            return;
        };
        let before = std::mem::replace(&mut page.tools.level, level);
        if before != level {
            self.switch_tools(id, before);
        }
    }

    /// A page's window is new: what was asked of the one before holds for it.
    pub(super) fn tools_for_new_window(&mut self, id: &str) {
        let level = self.pages.get(id).map(|page| page.tools.level);
        if level.is_some_and(|level| level != Level::Off) {
            self.switch_tools(id, Level::Off);
        }
    }

    fn switch_tools(&mut self, id: &str, before: Level) {
        let Some(page) = self.pages.get_mut(id) else {
            return;
        };
        let Some(core) = page.core() else { return };
        if !std::mem::replace(&mut page.tools.is_heard, true) {
            for event in HEARD {
                let name = page.name.clone();
                let heard = cdp::hear(&core, event, move |told| {
                    let id = name.now();
                    here(move |pages| pages.tool_heard(&id, event, told));
                });
                if let Err(err) = heard {
                    eprintln!("a page's {event} cannot be heard: {err}");
                }
            }
        }
        let (level, claude) = (page.tools.level, page.work.is_on);
        self.console_again(id);
        tools::switch(&core, before, level, claude);
    }

    /// The browser is about to tell the page's messages from the start.
    pub fn console_again(&self, id: &str) {
        self.tell_tools(id, AGAIN, json!({}));
    }

    fn tool_heard(&mut self, id: &str, event: &'static str, mut told: Value) {
        let level = self.pages.get(id).map(|page| page.tools.level);
        if level.is_some_and(|level| tools::for_interface(level, event, &mut told)) {
            self.tell_tools(id, event, told);
        }
    }

    fn tell_tools(&self, id: &str, event: &'static str, told: Value) {
        let page = id.to_string();
        tell(&self.app, TOOL_EVENT, ToolEvent { page, event, told });
    }

    pub fn set_screen(&mut self, id: &str, screen: Option<Screen>) {
        if let Some(page) = self.pages.get_mut(id) {
            let is_real =
                |screen: &Screen| screen.width > 0 && screen.height > 0 && screen.density > 0.0;
            page.tools.screen = screen.filter(is_real);
        }
        self.lay_out();
    }

    pub fn file_read(&mut self, id: &str, path: PathBuf, stamp: Option<Stamp>) {
        if let Some(page) = self.pages.get_mut(id) {
            page.files.read(path, stamp);
        }
        self.watch_files();
    }

    /// Looks again and again at the files of the local page in front, for as long as one is there.
    pub(super) fn watch_files(&mut self) {
        if self.watching_files || self.changing_page().is_none() {
            return;
        }
        self.watching_files = true;
        after(&self.app, LOOK_AT_FILES_EVERY, || {
            here(|pages| {
                pages.watching_files = false;
                pages.look_at_files();
            });
        });
    }

    fn changing_page(&self) -> Option<&String> {
        let id = self.front.as_ref()?;
        let page = self.pages.get(id)?;
        (page.is_seen && !page.files.is_empty()).then_some(id)
    }

    fn look_at_files(&mut self) {
        let Some(id) = self.changing_page().cloned() else {
            return;
        };
        let paths = self.pages[&id].files.paths();
        let look = move || {
            let stamped = paths.into_iter().map(|path| {
                let stamp = changes::stamp(&path);
                (path, stamp)
            });
            stamped.collect::<Vec<_>>()
        };
        aside(&self.app, look, move |found| {
            here(move |pages| {
                pages.files_are(&id, &found);
                pages.watch_files();
            });
        });
    }

    fn files_are(&mut self, id: &str, found: &[(PathBuf, Option<Stamp>)]) {
        let Some(page) = self.pages.get_mut(id) else {
            return;
        };
        if page.files.have_changed(found)
            && page.takes_reload()
            && let Some(core) = page.core()
        {
            // The last look for typed text is up to a tick old, and what came since would be lost.
            let id = id.to_string();
            watch::look(&core, &page.frames, move |watched| {
                here(move |pages| {
                    if let Some(page) = pages.pages.get_mut(&id) {
                        page.reload_changed(watched);
                    }
                });
            });
        }
    }
}
