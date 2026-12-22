use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2, ICoreWebView2_28, ICoreWebView2Environment, ICoreWebView2Environment15,
    ICoreWebView2Find,
};
use webview2_com::{FindActiveMatchIndexChangedEventHandler, FindStartCompletedHandler};
use windows::core::{HSTRING, Interface, Result};

use super::Matches;
use super::main_thread::Reply;

/// Find in one page. WebView2 answers a step with an event, one for each in the order they were
/// asked. A new search first says that it is complete and then sends such an event too.
pub struct Finder {
    find: ICoreWebView2Find,
    text: String,
    waiting: Rc<RefCell<VecDeque<Reply<Matches>>>>,
    /// The next event is the search's own and answers no step.
    is_own_next: Rc<Cell<bool>>,
    /// Counts the searches.
    search: u64,
    /// Who asked for a new search that has not begun.
    asked: Option<Reply<Matches>>,
    /// The steps asked before a new search is complete, which would lead it astray.
    held: Option<Vec<(bool, Reply<Matches>)>>,
}

impl Finder {
    pub fn new(view: &ICoreWebView2) -> Result<Self> {
        let waiting = Rc::new(RefCell::new(VecDeque::<Reply<Matches>>::new()));
        let is_own_next = Rc::new(Cell::new(false));
        let (asked, is_own) = (waiting.clone(), is_own_next.clone());
        // SAFETY: a live page, called on the main thread, as in the rest of this file.
        let find = unsafe { view.cast::<ICoreWebView2_28>()?.Find()? };
        let stepped = FindActiveMatchIndexChangedEventHandler::create(Box::new(move |find, _| {
            if !is_own.replace(false)
                && let (Some(find), Some(reply)) = (find, asked.borrow_mut().pop_front())
            {
                reply.send(matches(&find));
            }
            Ok(())
        }));
        unsafe { find.add_ActiveMatchIndexChanged(&stepped, &mut 0)? };
        Ok(Self {
            find,
            text: String::new(),
            waiting,
            is_own_next,
            search: 0,
            asked: None,
            held: None,
        })
    }

    /// Steps on when it is the same text again. A new one gives the number of its search, for
    /// `begin`.
    pub fn look_for(
        &mut self,
        text: &str,
        back: bool,
        reply: Reply<Matches>,
    ) -> Result<Option<u64>> {
        if text.is_empty() {
            self.stop();
            reply.send(Matches::default());
            return Ok(None);
        }
        if text == self.text {
            if let Some(held) = &mut self.held {
                held.push((back, reply));
                return Ok(None);
            }
            return self.step(back, reply).map(|()| None);
        }
        self.answer_waiting();
        self.text = text.into();
        self.search += 1;
        self.asked = Some(reply);
        self.held = Some(Vec::new());
        Ok(Some(self.search))
    }

    /// Marks every match and goes to the first, unless the text cannot be there. `started` is told
    /// when the search is complete.
    pub fn begin(
        &mut self,
        env: &ICoreWebView2Environment,
        search: u64,
        may_be_there: bool,
        started: impl FnOnce() + 'static,
    ) -> Result<()> {
        if search != self.search {
            return Ok(());
        }
        let Some(reply) = self.asked.take() else {
            return Ok(());
        };
        if !may_be_there {
            let held = self.held.take().into_iter().flatten();
            for reply in [reply].into_iter().chain(held.map(|(_, reply)| reply)) {
                reply.send(Matches::default());
            }
            self.stop();
            return Ok(());
        }
        unsafe {
            let options = env
                .cast::<ICoreWebView2Environment15>()?
                .CreateFindOptions()?;
            options.SetFindTerm(&HSTRING::from(&self.text))?;
            options.SetShouldHighlightAllMatches(true)?;
            options.SetSuppressDefaultFindDialog(true)?;
            let (find, is_own_next) = (self.find.clone(), self.is_own_next.clone());
            let completed = FindStartCompletedHandler::create(Box::new(move |_| {
                let found = matches(&find);
                is_own_next.set(found.of > 0);
                reply.send(found);
                started();
                Ok(())
            }));
            self.find.Start(&options, &completed)
        }
    }

    fn step(&self, back: bool, reply: Reply<Matches>) -> Result<()> {
        self.waiting.borrow_mut().push_back(reply);
        // SAFETY: as above.
        unsafe {
            if back {
                self.find.FindPrevious()
            } else {
                self.find.FindNext()
            }
        }
    }

    /// Takes the steps that waited for this search.
    pub fn started(&mut self, search: u64) {
        if search != self.search {
            return;
        }
        let now = matches(&self.find);
        let held = self.held.take().into_iter().flatten();
        if now.of == 0 {
            // No step is answered where there is nothing to step to.
            held.for_each(|(_, reply)| reply.send(now));
            self.text.clear();
            return;
        }
        for (back, reply) in held {
            if let Err(err) = self.step(back, reply) {
                eprintln!("a page could not be searched: {err}");
            }
        }
    }

    /// Answers those still waiting with where the page is now.
    pub fn answer_waiting(&mut self) {
        self.is_own_next.set(false);
        for (_, reply) in self.held.iter_mut().flat_map(|held| held.drain(..)) {
            reply.send(matches(&self.find));
        }
        for reply in self.waiting.borrow_mut().drain(..) {
            reply.send(matches(&self.find));
        }
    }

    pub fn now(&self) -> Matches {
        matches(&self.find)
    }

    /// The page is another document now, where the text has to be looked for anew.
    pub fn forget(&mut self) {
        self.text.clear();
        self.asked = None;
        self.held = None;
    }

    pub fn stop(&mut self) {
        self.forget();
        let _ = unsafe { self.find.Stop() };
    }
}

fn matches(find: &ICoreWebView2Find) -> Matches {
    let (mut at, mut of) = (0, 0);
    unsafe {
        let _ = find.ActiveMatchIndex(&mut at);
        let _ = find.MatchCount(&mut of);
    }
    Matches {
        at: if of > 0 { at.max(0) } else { 0 },
        of: of.max(0),
    }
}
