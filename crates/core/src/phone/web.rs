//! A session's web pages for a phone: the window draws them, the phone sees and uses them.

use std::sync::Arc;

use feresa_phone_protocol::{
    Event, Look, PageAct, PageAsk, PageAskKind, PageField, PageKey, PageMoment, PageOption,
    PagePoint, PageReply, PageTab, Reply, Request, WebPages,
};
use feresa_protocol::{
    BrowserLookedParams, BrowserPictureParams, LookedAsk, LookedAskKind, LookedPage, MomentKind,
    OwnerDeed, OwnerKey, OwnerReply, PageFieldKind, PageLook, RpcError, SessionId, ThreadId,
};
use futures_util::FutureExt;
use futures_util::future::{BoxFuture, ready};
use tokio::sync::{mpsc, watch};

use super::answers::refused;
use super::page_files;
use crate::Core;
use crate::browser_use::{self, Looked};

/// Of the phone's screen, whatever it says of itself.
const SIDES: std::ops::RangeInclusive<u32> = 100..=2000;
/// In base64, with room for the rest of its frame.
const MOST_PICTURE: usize = feresa_phone_protocol::MAX_FRAME - (64 << 10);

/// What of the pages is on its way to the phone.
#[derive(Default)]
struct Telling {
    pages: Option<WebPages>,
    /// The page last told as shown, whose pictures alone make sense to the phone.
    shown: Option<String>,
    picture: Option<BrowserPictureParams>,
    sent: u64,
    /// The page of the picture the phone has not taken yet.
    awaited: Option<String>,
    /// The page of a picture the phone never gets: the window waits for a word on it all the same.
    passed_over: Option<String>,
}

impl Telling {
    fn hear(&mut self, news: Looked) {
        match news {
            Looked::Window(true) => self.picture = None,
            Looked::Window(false) => {
                self.picture = None;
                self.pages = Some(WebPages::default());
            }
            Looked::Pages(pages) => self.pages = Some(pages_of(pages)),
            Looked::Picture(picture) if picture.data.len() <= MOST_PICTURE => {
                self.picture = Some(picture);
            }
            Looked::Picture(picture) => {
                tracing::warn!("a picture of a page is too big for a phone");
                self.passed_over = Some(picture.page);
            }
        }
    }

    fn has_news(&self) -> bool {
        self.pages.is_some() || (self.awaited.is_none() && self.picture.is_some())
    }

    fn next(&mut self, thread_id: &str) -> Option<Event> {
        if let Some(pages) = self.pages.take() {
            self.shown.clone_from(&pages.shown);
            let thread_id = thread_id.to_owned();
            return Some(Event::WebPages { thread_id, pages });
        }
        let picture = self.picture.take()?;
        if self.shown.as_ref() != Some(&picture.page) {
            self.passed_over = Some(picture.page);
            return None;
        }
        self.sent += 1;
        self.awaited = Some(picture.page.clone());
        Some(Event::PagePicture {
            page_id: picture.page,
            number: self.sent,
            width: picture.width,
            height: picture.height,
            data: picture.data,
        })
    }
}

/// Tells of the session's pages and shows one of them until it is dropped. `seen` is the number of
/// the last picture the phone has.
pub(super) async fn follow(
    core: Arc<Core>,
    session_id: SessionId,
    look: Look,
    tell: mpsc::Sender<Event>,
    mut seen: watch::Receiver<u64>,
) {
    let Look::Page {
        thread_id,
        page_id,
        width,
        height,
        scale,
    } = look
    else {
        return;
    };
    let side = |length: u32| length.clamp(*SIDES.start(), *SIDES.end());
    let mut pages = core.browser.look(PageLook {
        id: 0,
        session_id,
        page: page_id,
        width: side(width),
        height: side(height),
        scale: if scale.is_finite() {
            scale.clamp(1.0, 3.0)
        } else {
            1.0
        },
    });
    let mut telling = Telling::default();
    loop {
        if let Some(page) = telling.passed_over.take() {
            pages.seen(page);
        }
        tokio::select! {
            news = pages.next() => match news {
                Some(news) => telling.hear(news),
                None => return,
            },
            changed = seen.changed() => {
                if changed.is_err() {
                    return;
                }
                if *seen.borrow_and_update() >= telling.sent
                    && let Some(page) = telling.awaited.take()
                {
                    pages.seen(page);
                }
            }
            room = tell.reserve(), if telling.has_news() => {
                let Ok(room) = room else { return };
                if let Some(event) = telling.next(&thread_id) {
                    room.send(event);
                }
            }
        }
    }
}

fn pages_of(looked: BrowserLookedParams) -> WebPages {
    WebPages {
        window: true,
        tabs: looked.pages.into_iter().map(tab_of).collect(),
        shown: looked.shown,
    }
}

fn tab_of(page: LookedPage) -> PageTab {
    PageTab {
        id: page.id,
        title: page.title,
        url: page.url,
        loading: page.loading,
        can_back: page.can_back,
        can_forward: page.can_forward,
        claude: page.claude,
        taken: page.taken,
        pointer: page.pointer.map(|at| PagePoint { x: at.x, y: at.y }),
        field: page.field.map(|kind| match kind {
            PageFieldKind::Text => PageField::Text,
            PageFieldKind::Lines => PageField::Lines,
            PageFieldKind::Secret => PageField::Secret,
            PageFieldKind::Number => PageField::Number,
            PageFieldKind::Email => PageField::Email,
            PageFieldKind::Url => PageField::Url,
            PageFieldKind::Search => PageField::Search,
        }),
        ask: page.ask.map(ask_of),
        trouble: page.trouble,
    }
}

fn ask_of(LookedAsk { id, what }: LookedAsk) -> PageAsk {
    let what = match what {
        LookedAskKind::Words {
            title,
            text,
            yes,
            no,
            value,
        } => PageAskKind::Words {
            title,
            text,
            yes,
            no,
            value,
        },
        LookedAskKind::SignIn { title, text } => PageAskKind::SignIn { title, text },
        LookedAskKind::List {
            title,
            options,
            several,
        } => PageAskKind::List {
            title,
            several,
            options: options
                .into_iter()
                .map(|option| PageOption {
                    text: option.text,
                    group: option.group,
                    chosen: option.chosen,
                    disabled: option.disabled,
                })
                .collect(),
        },
        LookedAskKind::Files {
            several,
            accepts,
            folder,
        } => PageAskKind::Files {
            several,
            accepts,
            folder,
        },
        LookedAskKind::Moment {
            title,
            of,
            value,
            min,
            max,
            step,
            from,
            required,
        } => PageAskKind::Moment {
            title,
            of: match of {
                MomentKind::Date => PageMoment::Date,
                MomentKind::Time => PageMoment::Time,
                MomentKind::DateTime => PageMoment::DateTime,
                MomentKind::Month => PageMoment::Month,
                MomentKind::Week => PageMoment::Week,
            },
            value,
            min,
            max,
            step,
            from,
            required,
        },
        LookedAskKind::Color { title, value } => PageAskKind::Color { title, value },
    };
    PageAsk { id, what }
}

fn reply_of(core: &Core, phone: &str, reply: PageReply) -> Result<OwnerReply, RpcError> {
    Ok(match reply {
        PageReply::No {} => OwnerReply::No {},
        PageReply::Yes {} => OwnerReply::Yes {},
        PageReply::Text { text } => OwnerReply::Text { text },
        PageReply::SignIn { user, password } => OwnerReply::SignIn { user, password },
        PageReply::Pick { at } => OwnerReply::Pick { at },
        PageReply::Picks { at } => OwnerReply::Picks { at },
        PageReply::Files { files } => OwnerReply::Files {
            paths: page_files::paths(core, phone, &files)?,
        },
    })
}

fn deed_of(core: &Core, phone: &str, act: PageAct) -> Result<OwnerDeed, RpcError> {
    Ok(match act {
        PageAct::Tap { x, y } => OwnerDeed::Tap { x, y },
        PageAct::Scroll { x, y, dx, dy } => OwnerDeed::Scroll { x, y, dx, dy },
        PageAct::Type { text } => OwnerDeed::Type { text },
        PageAct::Press { key } => OwnerDeed::Press {
            key: match key {
                PageKey::Enter => OwnerKey::Enter,
                PageKey::Backspace => OwnerKey::Backspace,
                PageKey::Tab => OwnerKey::Tab,
                PageKey::Escape => OwnerKey::Escape,
            },
        },
        PageAct::Go { url } => OwnerDeed::Go { url },
        PageAct::Back {} => OwnerDeed::Back {},
        PageAct::Forward {} => OwnerDeed::Forward {},
        PageAct::Reload {} => OwnerDeed::Reload {},
        PageAct::Close {} => OwnerDeed::Close {},
        PageAct::TakeOver {} => OwnerDeed::TakeOver {},
        PageAct::GiveBack {} => OwnerDeed::GiveBack {},
        PageAct::Answer { ask, reply } => OwnerDeed::Answer {
            ask,
            reply: reply_of(core, phone, reply)?,
        },
    })
}

/// Does what the phone asks of a page, in the order it is asked; a request that is not about pages
/// comes back.
pub(super) fn ask(
    core: &Arc<Core>,
    phone: &str,
    request: Request,
) -> Result<BoxFuture<'static, Reply>, Request> {
    let (thread_id, page, deed) = match request {
        Request::OpenPage { thread_id, url } => (thread_id, None, OwnerDeed::Open { url }),
        Request::UsePage {
            thread_id,
            page_id,
            act,
        } => match deed_of(core, phone, *act) {
            Ok(deed) => (thread_id, Some(page_id), deed),
            Err(err) => return Ok(ready(refused(err)).boxed()),
        },
        Request::PageFilePart {
            file_id,
            folders,
            name,
            at,
            data,
        } => {
            let (core, phone) = (core.clone(), phone.to_owned());
            let taking = async move {
                let taken =
                    page_files::take_part(&core, &phone, file_id, folders, name, at, data).await;
                taken.map_or_else(refused, |()| Reply::Done {})
            };
            return Ok(taking.boxed());
        }
        other => return Err(other),
    };
    let opens = page.is_none();
    let done = browser_use::run_owners(core.clone(), ThreadId(thread_id), page, deed);
    Ok(async move {
        match done.await {
            Ok(page_id) if opens => Reply::Page { page_id },
            Ok(_) => Reply::Done {},
            Err(err) => refused(err),
        }
    }
    .boxed())
}
