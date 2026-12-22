//! What is looked at and saved while pages are open, and before an update or an exit.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::json;
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2;

use super::{Browser, Pages, here};
use crate::browser::cookies::{self, Cookie};
use crate::browser::main_thread::{Last, Reply, after, aside};
use crate::browser::{cdp, tell_notice, watch, zoom};

const ONE_IS_LEFT: &str =
    "Cleared. One embedded page keeps a cookie of this site until the browser closes.";

const TICK: Duration = Duration::from_secs(2);
/// Pages nobody sees are looked at on every so many ticks.
const HIDDEN_EVERY: u32 = 5;
/// With the tick this keeps a new sign-in within 5 seconds.
const COOKIES_EVERY: u32 = 2;
/// Starting the browser again takes a moment, so it outlives its last page for a while.
pub(super) const KEEP_IDLE: Duration = Duration::from_secs(60);
const SETTLE_WITHIN: Duration = Duration::from_millis(1500);
const EXIT_WITHIN: Duration = Duration::from_secs(1);

impl Pages {
    pub(super) fn look(&mut self, id: &str) {
        if let Some(page) = self.pages.get_mut(id)
            && page.may_look()
            && let Some(core) = page.core()
        {
            let id = id.to_string();
            watch::look(&core, &page.frames, move |watched| {
                here(move |pages| {
                    if let Some(page) = pages.pages.get_mut(&id) {
                        page.looked(watched);
                    }
                    pages.refresh(&id);
                });
            });
        }
    }

    pub(super) fn tick_later(&self) {
        after(&self.app, TICK, || here(Self::tick));
    }

    fn tick(&mut self) {
        let Browser::On { .. } = self.browser else {
            // Starts again with the browser.
            self.ticking = false;
            return;
        };
        self.ticks = self.ticks.wrapping_add(1);
        let all = self.ticks.is_multiple_of(HIDDEN_EVERY);
        let ids: Vec<String> = self
            .pages
            .iter()
            .filter(|(_, page)| all || page.visible)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.look(&id);
            if let Some(page) = self.pages.get(&id) {
                page.suspend_if_forgotten();
            }
        }
        self.look_for_held();
        self.forget_gone();
        if self.downloads.needs_browser() {
            self.idle_since = Instant::now();
        }
        let app = self.app.clone();
        self.sign_ins.end_restoring(&app);
        let is_idle = self.pages.is_empty() && self.idle_since.elapsed() >= self.keep_idle;
        if is_idle && !self.sign_ins.is_restoring() {
            // What signs in without an end date ends with the browser, so it is saved first.
            self.save_sign_ins(false, |saved| {
                here(move |pages| {
                    let is_idle = pages.pages.is_empty() && !pages.downloads.needs_browser();
                    if saved && is_idle && pages.is_on() {
                        pages.browser = Browser::Off;
                    }
                });
            });
        } else if self.ticks.is_multiple_of(COOKIES_EVERY) {
            self.save_sign_ins(false, |_| ());
            self.save_zooms();
        }
        self.tick_later();
    }

    pub(super) fn zoom_file(&self) -> PathBuf {
        self.folder.join("zoom.json")
    }

    fn save_zooms(&mut self) {
        if let Some(text) = self.zooms.take_changes() {
            let path = self.zoom_file();
            aside(
                &self.app,
                move || zoom::write(&path, &text),
                |written| {
                    if let Err(err) = written {
                        eprintln!("the zoom of sites could not be saved: {err}");
                    }
                },
            );
        }
    }

    pub(super) fn save_sign_ins(&mut self, clearing: bool, then: impl FnOnce(bool) + 'static) {
        let Some(keeper) = self.keeper() else {
            then(true);
            return;
        };
        cdp::call(&keeper, "Network.getAllCookies", json!({}), move |answer| {
            here(move |pages| {
                let app = pages.app.clone();
                pages.sign_ins.save(&app, answer, clearing, then);
            });
        });
    }

    pub fn settle(&mut self, reply: Reply<HashMap<String, f64>>) {
        let ids: Vec<String> = self.pages.keys().cloned().collect();
        let answer = move || {
            here(move |pages| {
                // What was learned just now goes out first: an update looks once more after this.
                let ids: Vec<String> = pages.pages.keys().cloned().collect();
                for id in ids {
                    pages.refresh(&id);
                }
                let scrolls = pages
                    .pages
                    .iter()
                    .map(|(id, page)| (id.clone(), page.scroll()));
                reply.send(scrolls.collect());
            });
        };
        let late = answer.clone();
        after(&self.app, SETTLE_WITHIN, late);
        let done = Last::new(answer);
        for id in ids {
            let Some(page) = self.pages.get_mut(&id) else {
                continue;
            };
            if let (false, Some(core)) = (page.is_suspended(), page.core()) {
                let done = done.clone();
                watch::look(&core, &page.frames, move |watched| {
                    here(move |pages| {
                        if let Some(page) = pages.pages.get_mut(&id) {
                            page.looked(watched);
                        }
                        drop(done);
                    });
                });
            }
        }
        self.save_zooms();
        self.save_sign_ins(false, move |_| drop(done));
    }

    pub fn clear_cookies(&mut self, host: Option<String>, reply: Reply<Result<(), String>>) {
        let answer = move |cleared: bool| {
            reply.send(if cleared {
                Ok(())
            } else {
                Err("Not every cookie could be cleared.".into())
            });
        };
        if matches!(self.browser, Browser::Off) && host.is_none() && !self.folder.exists() {
            let app = self.app.clone();
            self.sign_ins.delete(&app, answer);
            return;
        }
        self.when_on(move |pages, on| {
            let Some(keeper) = pages.keeper().filter(|_| on.is_ok()) else {
                answer(false);
                return;
            };
            match host {
                None => cdp::call(
                    &keeper,
                    "Network.clearBrowserCookies",
                    json!({}),
                    move |cleared| {
                        here(move |pages| {
                            let app = pages.app.clone();
                            pages
                                .sign_ins
                                .delete(&app, move |deleted| answer(deleted && cleared.is_ok()));
                        });
                    },
                ),
                Some(host) => clear_site(&keeper, host, move |left| {
                    here(move |pages| {
                        let app = pages.app.clone();
                        pages.save_sign_ins(true, move |saved| {
                            let cleared = saved && left != Left::Some;
                            if cleared && left == Left::Nameless {
                                tell_notice(&app, ONE_IS_LEFT.into());
                            }
                            answer(cleared);
                        });
                    });
                }),
            }
        });
    }

    pub(super) fn finish(&mut self, code: i32) -> bool {
        if self.exiting || !(self.is_on() || self.is_downloading()) {
            return false;
        }
        self.exiting = true;
        self.save_zooms();
        self.downloads.leave();
        let (app, late) = (self.app.clone(), self.app.clone());
        let done = Last::new(move || app.exit(code));
        self.rest(done.clone());
        self.save_sign_ins(false, move |_| drop(done));
        after(&self.app, EXIT_WITHIN, move || late.exit(code));
        true
    }
}

/// What a site still has after it was cleared.
#[derive(Clone, Copy, PartialEq)]
enum Left {
    Nothing,
    /// Those of pages without an address of their own, which nothing deletes alone. They end with
    /// the browser.
    Nameless,
    Some,
}

/// Deletes every cookie `host` is sent that can be named, and gives `then` what is left.
fn clear_site(view: &ICoreWebView2, host: String, then: impl FnOnce(Left) + 'static) {
    let core = view.clone();
    sent_to(view, host.clone(), move |cookies| {
        let again = core.clone();
        let done = Last::new(move || {
            sent_to(&again, host, move |left| {
                then(match left {
                    Some(left) if left.is_empty() => Left::Nothing,
                    Some(left) if left.iter().all(cookies::is_nameless) => Left::Nameless,
                    _ => Left::Some,
                });
            });
        });
        let cookies = cookies.into_iter().flatten();
        for cookie in cookies.filter(|cookie| !cookies::is_nameless(cookie)) {
            let done = done.clone();
            let params = cookies::delete_params(&cookie);
            cdp::call(&core, "Network.deleteCookies", params, move |_| drop(done));
        }
    });
}

/// None when the browser does not say.
fn sent_to(view: &ICoreWebView2, host: String, then: impl FnOnce(Option<Vec<Cookie>>) + 'static) {
    cdp::call(view, "Network.getAllCookies", json!({}), move |answer| {
        let cookies = answer.ok().and_then(|all| cookies::every(&all).ok());
        then(cookies.map(|mut cookies| {
            cookies.retain(|cookie| cookies::is_sent_to(cookie, &host));
            cookies
        }));
    });
}
