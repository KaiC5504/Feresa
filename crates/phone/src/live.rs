//! The one thing the phone looks at live, a terminal or a web page, as the PC tells of it.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_phone_protocol::{Event, Look, Request, TerminalPage, TerminalTab, WebPages};

use crate::link::What;
use crate::state::{Due, State};
use crate::{PagePicture, PagesView, PhoneError, TerminalsView};

pub struct Live {
    pub look: Look,
    pub due: Due,
    pub view: View,
    pub trouble: Option<PhoneError>,
}

pub enum View {
    Terminals {
        tabs: Option<Vec<TerminalTab>>,
        shown: Option<TerminalPage>,
    },
    Pages {
        pages: Option<WebPages>,
        picture: Option<PagePicture>,
    },
}

/// What of it the listener has not been told.
#[derive(Default, PartialEq)]
pub struct LiveNews {
    pub view: bool,
    pub picture: bool,
}

impl Live {
    fn new(look: Look) -> Self {
        let view = match &look {
            Look::Terminal { .. } => View::Terminals {
                tabs: None,
                shown: None,
            },
            Look::Page { .. } => View::Pages {
                pages: None,
                picture: None,
            },
        };
        Self {
            look,
            due: Due::Now,
            view,
            trouble: None,
        }
    }

    /// The same list goes on when another of its things is looked at.
    fn turn_to(&mut self, look: Look) {
        let same_place = self.look.thread_id() == look.thread_id()
            && matches!(
                (&self.look, &look),
                (Look::Terminal { .. }, Look::Terminal { .. })
                    | (Look::Page { .. }, Look::Page { .. })
            );
        let mut next = Self::new(look);
        if same_place {
            match (&mut next.view, std::mem::replace(&mut self.view, no_view())) {
                (
                    View::Terminals { tabs, shown },
                    View::Terminals {
                        tabs: had,
                        shown: page,
                    },
                ) => {
                    let wanted = match &next.look {
                        Look::Terminal { terminal_id, .. } => terminal_id.clone(),
                        Look::Page { .. } => None,
                    };
                    *tabs = had;
                    *shown = page.filter(|page| wanted.is_none_or(|id| id == page.terminal_id));
                }
                (
                    View::Pages { pages, picture },
                    View::Pages {
                        pages: had,
                        picture: last,
                    },
                ) => {
                    let wanted = match &next.look {
                        Look::Page { page_id, .. } => page_id.clone(),
                        Look::Terminal { .. } => None,
                    };
                    *pages = had;
                    *picture = last.filter(|last| wanted.is_none_or(|id| id == last.page_id));
                }
                _ => {}
            }
        }
        *self = next;
    }

    pub fn terminals(&self) -> Option<TerminalsView> {
        let View::Terminals { tabs, shown } = &self.view else {
            return None;
        };
        Some(TerminalsView {
            thread_id: self.look.thread_id().to_owned(),
            tabs: tabs.clone(),
            shown: shown.clone(),
            trouble: self.trouble.clone(),
        })
    }

    pub fn pages(&self) -> Option<PagesView> {
        let View::Pages { pages, .. } = &self.view else {
            return None;
        };
        Some(PagesView {
            thread_id: self.look.thread_id().to_owned(),
            pages: pages.clone(),
            trouble: self.trouble.clone(),
        })
    }

    pub fn picture(&self) -> Option<PagePicture> {
        match &self.view {
            View::Pages { picture, .. } => picture.clone(),
            View::Terminals { .. } => None,
        }
    }
}

fn no_view() -> View {
    View::Pages {
        pages: None,
        picture: None,
    }
}

impl State {
    pub fn look(&mut self, look: Option<Look>) {
        match (&mut self.live, look) {
            (Some(live), Some(look)) if live.look == look && live.trouble.is_none() => return,
            (Some(live), Some(look)) => live.turn_to(look),
            (live, Some(look)) => *live = Some(Live::new(look)),
            (Some(_), None) => {
                self.live = None;
                self.ask(Request::Look { at: None }, What::Nothing);
                return;
            }
            (None, None) => return,
        }
        self.news.live.view = true;
        self.send_due();
    }

    /// The app left the front: nothing is told until it is back.
    pub fn look_away(&mut self) {
        if let Some(live) = &mut self.live {
            live.due = Due::Now;
            self.ask(Request::Look { at: None }, What::Nothing);
        }
    }

    /// An answer that comes once it is due again, as after a moment out of the app, settles nothing.
    pub fn look_replied(&mut self, look: &Look, due: Option<Due>, error: Option<PhoneError>) {
        let asked = |live: &&mut Live| live.look == *look && live.due == Due::Sent;
        let Some(live) = self.live.as_mut().filter(asked) else {
            return;
        };
        live.due = due.unwrap_or(Due::Done);
        if due.is_none() && live.trouble != error {
            live.trouble = error;
            self.news.live.view = true;
        }
    }

    /// Passes over what is told of something no longer looked at.
    pub fn take_live(&mut self, event: Event) {
        let Some(live) = &mut self.live else { return };
        let at = live.look.thread_id();
        match (&mut live.view, event) {
            (
                View::Terminals { tabs, shown },
                Event::Terminals {
                    thread_id,
                    terminals,
                },
            ) if thread_id == at => {
                let is_there = |id: &str| terminals.iter().any(|tab| tab.id == id);
                *shown = shown.take().filter(|page| is_there(&page.terminal_id));
                *tabs = Some(terminals);
            }
            (View::Terminals { shown, .. }, Event::Terminal { thread_id, page })
                if thread_id == at =>
            {
                *shown = Some(page);
            }
            (View::Terminals { shown, .. }, event) => {
                let Some(shown) = shown else { return };
                match event {
                    Event::Commands {
                        terminal_id,
                        after,
                        commands,
                        folder,
                    } if terminal_id == shown.terminal_id => {
                        shown.take_commands(after, commands);
                        if folder.is_some() {
                            shown.folder = folder;
                        }
                    }
                    Event::CommandLines {
                        terminal_id,
                        number,
                        from,
                        lines,
                    } if terminal_id == shown.terminal_id => {
                        if !shown.take_lines(number, from, lines) {
                            // Out of step: the PC sends all of it again.
                            live.due = Due::Now;
                            self.send_due();
                            return;
                        }
                    }
                    Event::TerminalScreen {
                        terminal_id,
                        screen,
                    } if terminal_id == shown.terminal_id => shown.screen = screen,
                    _ => return,
                }
            }
            (
                View::Pages { pages, picture },
                Event::WebPages {
                    thread_id,
                    pages: now,
                },
            ) if thread_id == at => {
                if picture.as_ref().map(|it| &it.page_id) != now.shown.as_ref() {
                    *picture = None;
                    self.news.live.picture = true;
                }
                *pages = Some(now);
            }
            (
                View::Pages { picture, .. },
                Event::PagePicture {
                    page_id,
                    number,
                    width,
                    height,
                    data,
                },
            ) => {
                let seen = Request::PictureSeen {
                    page_id: page_id.clone(),
                    number,
                };
                if let Ok(data) = BASE64.decode(data) {
                    *picture = Some(PagePicture {
                        page_id,
                        width,
                        height,
                        data,
                    });
                    self.news.live.picture = true;
                }
                self.ask(seen, What::Nothing);
                return;
            }
            _ => return,
        }
        self.news.live.view = true;
    }
}
