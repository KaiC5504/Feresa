use std::cell::RefCell;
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
/// asked.
pub struct Finder {
    find: ICoreWebView2Find,
    text: String,
    waiting: Rc<RefCell<VecDeque<Reply<Matches>>>>,
}

impl Finder {
    pub fn new(view: &ICoreWebView2) -> Result<Self> {
        let waiting = Rc::new(RefCell::new(VecDeque::<Reply<Matches>>::new()));
        let asked = waiting.clone();
        // SAFETY: a live page, called on the main thread, as in the rest of this file.
        let find = unsafe { view.cast::<ICoreWebView2_28>()?.Find()? };
        let stepped = FindActiveMatchIndexChangedEventHandler::create(Box::new(move |find, _| {
            if let (Some(find), Some(reply)) = (find, asked.borrow_mut().pop_front()) {
                reply.send(matches(&find));
            }
            Ok(())
        }));
        unsafe { find.add_ActiveMatchIndexChanged(&stepped, &mut 0)? };
        Ok(Self {
            find,
            text: String::new(),
            waiting,
        })
    }

    /// Marks every match of a new text and goes to the first; the same text again steps on.
    pub fn look_for(
        &mut self,
        env: &ICoreWebView2Environment,
        text: &str,
        back: bool,
        reply: Reply<Matches>,
    ) -> Result<()> {
        if text.is_empty() {
            self.stop();
            reply.send(Matches::default());
            return Ok(());
        }
        if text == self.text {
            self.waiting.borrow_mut().push_back(reply);
            return unsafe {
                if back {
                    self.find.FindPrevious()
                } else {
                    self.find.FindNext()
                }
            };
        }
        self.answer_waiting();
        self.text = text.into();
        unsafe {
            let options = env
                .cast::<ICoreWebView2Environment15>()?
                .CreateFindOptions()?;
            options.SetFindTerm(&HSTRING::from(text))?;
            options.SetShouldHighlightAllMatches(true)?;
            options.SetSuppressDefaultFindDialog(true)?;
            let find = self.find.clone();
            let started = FindStartCompletedHandler::create(Box::new(move |_| {
                reply.send(matches(&find));
                Ok(())
            }));
            self.find.Start(&options, &started)
        }
    }

    /// Answers those still waiting with where the page is now.
    pub fn answer_waiting(&self) {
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
