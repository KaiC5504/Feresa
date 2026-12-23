//! No page may fetch a file from a server: Windows would send the owner's sign-in there.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use tauri::{AppHandle, Url};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT, COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
    ICoreWebView2, ICoreWebView2_11, ICoreWebView2_22, ICoreWebView2_25, ICoreWebView2Environment,
    ICoreWebView2WebResourceRequestedEventArgs,
};
use webview2_com::{
    ContextMenuRequestedEventHandler, SaveAsUIShowingEventHandler, WebResourceRequestedEventHandler,
};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::{HSTRING, Interface, Result};

use super::address;
use super::changes;
use super::main_thread::aside;
use super::pages::here;
use super::view::{Name, text};

const REFUSED: &[u8] = b"<!doctype html><meta charset=utf-8><title>Not opened</title>\
<style>:root{color-scheme:light dark}body{font:15px system-ui;margin:20vh auto;max-width:28em}</style>\
<p>Feresa did not open this file. It is missing, or it is a shortcut or a link that can lead to another computer.";

/// The servers a page may load files from: those whose path the owner typed there.
pub type Servers = Rc<RefCell<HashSet<String>>>;

/// Every request a page makes for a file comes by here before the disk is touched: the page itself,
/// frames, anything they load, the site icon and a shortcut's own file, before it is followed. What
/// the browser fetches by itself does not: see `forbid_saving`.
pub fn guard(
    app: &AppHandle,
    view: &ICoreWebView2,
    env: &ICoreWebView2Environment,
    name: &Name,
    servers: Servers,
) -> Result<()> {
    let app = app.clone();
    let (own, reader, env) = (name.clone(), name.clone(), env.clone());
    let refuse = move |args: &ICoreWebView2WebResourceRequestedEventArgs, url: Option<Url>| {
        refuse(&env, args);
        if let Some(url) = url
            && is_document(args)
        {
            let id = own.now();
            here(move |pages| pages.file_refused(&id, &url));
        }
    };
    let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        // SAFETY: the arguments of a running event.
        let request = unsafe { args.Request() };
        let address = request.map_or_else(|_| String::new(), |it| text(|to| unsafe { it.Uri(to) }));
        let Ok(url) = Url::parse(&address) else {
            refuse(&args, None);
            return Ok(());
        };
        // The parser drops the name `localhost`, which to the engine is a server like any other.
        if !address.starts_with("file:///") {
            let servers = servers.borrow();
            if !servers.iter().any(|server| address::is_on(server, &url)) {
                refuse(&args, Some(url));
            }
            return Ok(());
        }
        // SAFETY: as above; the deferral keeps the arguments alive until it is completed.
        let Ok(deferral) = (unsafe { args.GetDeferral() }) else {
            refuse(&args, Some(url));
            return Ok(());
        };
        let (refuse, asked, reader) = (refuse.clone(), url.clone(), reader.clone());
        aside(
            &app,
            move || {
                let path = asked.to_file_path().ok();
                let path = path.filter(|_| address::stays_on_this_pc(&asked));
                path.map(|path| (changes::stamp(&path), path))
            },
            move |file| {
                if let Some((stamp, path)) = file {
                    let id = reader.now();
                    here(move |pages| pages.file_read(&id, path, stamp));
                } else {
                    refuse(&args, Some(url));
                }
                let _ = unsafe { deferral.Complete() };
            },
        );
        Ok(())
    }));
    // SAFETY: a live page, called on the main thread.
    unsafe {
        view.cast::<ICoreWebView2_22>()?
            .AddWebResourceRequestedFilterWithRequestSourceKinds(
                &HSTRING::from("file:*"),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?;
        view.add_WebResourceRequested(&handler, &mut 0)
    }
}

/// Saves nothing of or from a local page: the browser itself then fetches the files, also those of a
/// server.
pub fn forbid_saving(view: &ICoreWebView2) -> Result<()> {
    let menu = ContextMenuRequestedEventHandler::create(Box::new(|_, args| {
        let Some(args) = args else { return Ok(()) };
        // SAFETY: the arguments of a running event.
        unsafe {
            let at = args.ContextMenuTarget()?;
            let concerned = [
                text(|to| at.FrameUri(to)),
                text(|to| at.LinkUri(to)),
                text(|to| at.SourceUri(to)),
            ];
            if may_save(&text(|to| at.PageUri(to)), &concerned) {
                return Ok(());
            }
            let items = args.MenuItems()?;
            let mut count = 0;
            items.Count(&mut count)?;
            for index in (0..count).rev() {
                let item = items.GetValueAtIndex(index)?;
                if text(|to| item.Name(to)).starts_with("save") {
                    items.RemoveValueAtIndex(index)?;
                }
            }
        }
        Ok(())
    }));
    let page = view.clone();
    // Its key comes here without any menu.
    let saving = SaveAsUIShowingEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        // SAFETY: a live page and the arguments of a running event.
        unsafe { args.SetCancel(!may_save(&text(|to| page.Source(to)), &[])) }
    }));
    // SAFETY: a live page, called on the main thread.
    unsafe {
        view.cast::<ICoreWebView2_11>()?
            .add_ContextMenuRequested(&menu, &mut 0)?;
        view.cast::<ICoreWebView2_25>()?
            .add_SaveAsUIShowing(&saving, &mut 0)
    }
}

/// `concerned`: the frame, link and picture, "" for none. A page without an address of its own can
/// be a local one's, and an address that the parser refuses can be a file to the engine.
fn may_save(page: &str, concerned: &[String]) -> bool {
    let scheme = |address: &str| Url::parse(address).ok().map(|url| url.scheme().to_string());
    matches!(scheme(page).as_deref(), Some("http" | "https"))
        && concerned.iter().all(|address| {
            address.is_empty() || scheme(address).is_some_and(|scheme| scheme != "file")
        })
}

fn refuse(env: &ICoreWebView2Environment, args: &ICoreWebView2WebResourceRequestedEventArgs) {
    if answer_refused(env, args).is_err() {
        // Without an answer the request would go through; a deferral nobody completes holds it.
        let _ = unsafe { args.GetDeferral() };
    }
}

/// The page itself or a frame.
fn is_document(args: &ICoreWebView2WebResourceRequestedEventArgs) -> bool {
    let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
    // SAFETY: the arguments of an event that is running or deferred.
    unsafe { args.ResourceContext(&mut context) }.is_ok()
        && context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT
}

fn answer_refused(
    env: &ICoreWebView2Environment,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
) -> Result<()> {
    // SAFETY: the arguments of an event that is running or deferred.
    unsafe {
        let words = is_document(args)
            .then(|| SHCreateMemStream(Some(REFUSED)))
            .flatten();
        let response = env.CreateWebResourceResponse(
            words.as_ref(),
            403,
            &HSTRING::from("Forbidden"),
            &HSTRING::from("Content-Type: text/html; charset=utf-8"),
        )?;
        args.SetResponse(&response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_web_page_can_be_saved_and_nothing_from_a_file_in_it() {
        let web = "https://a.example/";
        let file = "file:///D:/a.html";
        assert!(may_save(web, &["".into(), web.into(), "blob:x".into()]));
        assert!(!may_save(web, &["".into(), "FILE://server/a.png".into()]));
        assert!(!may_save(web, &["".into(), "file://xn--a/a.png".into()]));
        for page in [file, "about:blank", "", "blob:file:///x"] {
            assert!(!may_save(page, &[]), "{page}");
        }
    }
}
