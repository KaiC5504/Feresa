//! The browser's process: its start, the sign-ins that go back into it, and its end.

use std::io;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::json;
use tauri::async_runtime;
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2;
use wry::WebViewExtWindows;

use super::{Browser, Pages, here};
use crate::browser::cookies::{self, Cookie};
use crate::browser::downloads::Downloads;
use crate::browser::main_thread::{Last, Reply, after, aside};
use crate::browser::process::{self, Process};
use crate::browser::sign_ins::{self, Found};
use crate::browser::zoom::Zooms;
use crate::browser::{cdp, tell_notice, view};

const RESTORES_WITHIN: Duration = Duration::from_secs(10);
const ENDS_WITHIN: Duration = Duration::from_secs(5);

const PUT_BACK: &str = "Your sign-ins were put back from their backup.";
const SIGN_IN_AGAIN: &str = "Some sites may ask you to sign in again.";

impl Pages {
    /// Runs `then` once the browser is up and every sign-in is back, or tells it why that failed.
    pub(super) fn when_on(&mut self, then: impl FnOnce(&mut Self, Result<(), String>) + 'static) {
        if self.is_on() && !self.is_running() {
            self.browser_died();
        }
        match &mut self.browser {
            Browser::On { .. } => then(self, Ok(())),
            Browser::Starting { waiting, .. } => waiting.push(Box::new(then)),
            Browser::Off => {
                self.browser = Browser::Starting {
                    waiting: vec![Box::new(then)],
                    keeper: None,
                };
                static NEXT: AtomicU64 = AtomicU64::new(1);
                let start = NEXT.fetch_add(1, Ordering::Relaxed);
                self.start = start;
                let (kept, zooms) = (self.sign_ins.kept(), self.zoom_file());
                let (folder, ending) = (self.folder.clone(), self.ending.take());
                aside(
                    &self.app,
                    move || {
                        if let Some(process) = ending {
                            // A new one would join it and die with it.
                            process.wait_for_end(ENDS_WITHIN);
                        }
                        let folder_is_there = kept.sessions.parent().is_some_and(Path::exists);
                        let found = sign_ins::find(&kept, folder_is_there);
                        (found, Zooms::read(&zooms), process::can_live_in(&folder))
                    },
                    move |(found, zooms, can_live)| {
                        here(move |pages| {
                            pages.zooms.fill(zooms);
                            pages.start(start, found, can_live);
                        });
                    },
                );
            }
        }
    }

    fn start(&mut self, start: u64, mut found: Found, can_live: io::Result<()>) {
        if !self.is_starting(start) {
            return;
        }
        self.sign_ins.found(&found);
        if found.unreadable && !self.said_sign_in_again {
            self.said_sign_in_again = true;
            tell_notice(&self.app, SIGN_IN_AGAIN.into());
        }
        if let Err(err) = can_live {
            let folder = self.folder.display();
            return self.not_started(&format!("The browser cannot write to {folder}: {err}"));
        }
        let made = view::keeper(&self.app, self.folder.clone(), move || {
            here(move |pages| pages.browser_ended(start));
        });
        let core = match (made, &mut self.browser) {
            (Ok(made), Browser::Starting { keeper, .. }) => keeper.insert(made).webview(),
            (Err(err), _) => return self.not_started(&err),
            _ => return,
        };
        // An answer that never comes must not keep the first page waiting for ever.
        after(&self.app, RESTORES_WITHIN, move || {
            here(move |pages| {
                if pages.is_starting(start) {
                    pages.not_started(process::NO_ANSWER);
                }
            });
        });
        let done = Last::new(move || here(move |pages| pages.on(start)));
        let cookies = std::mem::take(&mut found.cookies);
        if !found.browser_has_some {
            put_back(&core, &cookies, &done);
            return;
        }
        let view = core.clone();
        cdp::call(&core, "Network.getAllCookies", json!({}), move |answer| {
            let own = answer.ok().and_then(|all| cookies::listed(&all).ok());
            let missing = cookies::missing_in(cookies, &own.unwrap_or_default());
            put_back(&view, &missing, &done);
        });
    }

    fn on(&mut self, start: u64) {
        if !self.is_starting(start) {
            return;
        }
        let Browser::Starting {
            waiting,
            keeper: Some(keeper),
        } = std::mem::replace(&mut self.browser, Browser::Off)
        else {
            return;
        };
        let up = Process::of(&keeper.webview());
        if let Some(process) = up {
            let env = keeper.environment();
            self.browser = Browser::On {
                keeper,
                env,
                process,
            };
            self.idle_since = Instant::now();
            if self.sign_ins.are_back() {
                tell_notice(&self.app, PUT_BACK.into());
            }
        }
        for then in waiting {
            let up = self.is_on().then_some(());
            then(self, up.ok_or_else(|| "The browser stopped.".into()));
        }
        if self.is_on() {
            self.tell_left();
        }
        if !self.ticking {
            self.ticking = true;
            self.tick_later();
        }
    }

    fn not_started(&mut self, why: &str) {
        if let Browser::Starting { waiting, .. } =
            std::mem::replace(&mut self.browser, Browser::Off)
        {
            for then in waiting {
                then(self, Err(why.into()));
            }
        }
    }

    fn is_starting(&self, start: u64) -> bool {
        self.start == start && matches!(self.browser, Browser::Starting { .. })
    }

    pub(super) fn is_on(&self) -> bool {
        matches!(self.browser, Browser::On { .. })
    }

    pub(super) fn is_running(&self) -> bool {
        matches!(&self.browser, Browser::On { process, .. } if process.is_running())
    }

    fn browser_ended(&mut self, start: u64) {
        if self.start == start {
            self.browser_died();
        }
    }

    /// Every page went with it. Each is made again when it is reloaded, and at once if it was still
    /// on its way: the browser can take a page while it ends.
    fn browser_died(&mut self) {
        if matches!(self.browser, Browser::Starting { .. }) {
            return self.not_started("The browser stopped.");
        }
        let Browser::On { process, .. } = std::mem::replace(&mut self.browser, Browser::Off) else {
            return;
        };
        self.ending = Some(process);
        let mut lost = Vec::new();
        let ids: Vec<String> = self.pages.keys().cloned().collect();
        for id in ids {
            self.end_asks(&id);
            if let Some(page) = self.pages.get_mut(&id) {
                if self.exiting {
                    page.lose_view();
                } else {
                    lost.extend(page.browser_died());
                }
            }
            self.refresh(&id);
        }
        self.with_downloads(Downloads::browser_died);
        for asked in lost {
            let nobody = Reply::new(async_runtime::channel(1).0);
            self.when_on(move |pages, on| pages.open_on(on, asked, false, nobody));
        }
    }
}

fn put_back(view: &ICoreWebView2, cookies: &[Cookie], done: &Rc<Last>) {
    for cookie in cookies {
        let done = done.clone();
        let params = cookies::set_params(cookie);
        cdp::call(view, "Network.setCookie", params, move |answer| {
            if !answer.is_ok_and(|answer| answer["success"] == true) {
                eprintln!("a sign-in could not be put back");
            }
            drop(done);
        });
    }
}
