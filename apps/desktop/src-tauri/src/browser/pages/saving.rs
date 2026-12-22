//! What is looked at and saved while pages are open, and before an update or an exit.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2;

use super::{Browser, Pages, here};
use crate::browser::main_thread::{Last, Reply, after, aside};
use crate::browser::{cdp, cookies, watch, zoom};

const TICK: Duration = Duration::from_secs(2);
/// Pages nobody sees are looked at on every so many ticks.
const HIDDEN_EVERY: u32 = 5;
/// With the tick this keeps a new sign-in within 5 seconds.
const COOKIES_EVERY: u32 = 2;
/// Starting the browser again takes a moment, so it outlives its last page for a while.
const KEEP_IDLE: Duration = Duration::from_secs(60);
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
        if self.pages.is_empty() && self.idle_since.elapsed() >= KEEP_IDLE {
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
        if !self.is_on() && host.is_none() && !self.folder.exists() {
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
                Some(host) => {
                    let core = keeper.clone();
                    cdp::call(&keeper, "Network.getAllCookies", json!({}), move |listed| {
                        delete_cookies(&core, listed, &host, move |deleted| {
                            here(move |pages| {
                                pages.save_sign_ins(true, move |saved| answer(saved && deleted));
                            });
                        });
                    });
                }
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

/// Deletes every cookie `host` is sent and gives `then` whether that worked for each.
fn delete_cookies(
    view: &ICoreWebView2,
    listed: Result<Value, String>,
    host: &str,
    then: impl FnOnce(bool) + 'static,
) {
    let Ok(cookies) = listed.and_then(|all| cookies::listed(&all).map_err(|_| String::new()))
    else {
        then(false);
        return;
    };
    let failed = Rc::new(Cell::new(false));
    let any = failed.clone();
    let done = Last::new(move || then(!any.get()));
    let sent = |cookie: &&cookies::Cookie| cookies::is_sent_to(cookie, host);
    for cookie in cookies.iter().filter(sent) {
        let (done, failed) = (done.clone(), failed.clone());
        let params = cookies::delete_params(cookie);
        cdp::call(view, "Network.deleteCookies", params, move |deleted| {
            failed.set(failed.get() || deleted.is_err());
            drop(done);
        });
    }
}
