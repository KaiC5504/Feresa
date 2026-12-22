//! The DevTools protocol through WebView2 itself, so no port is open for other programs.

use std::cell::Cell;
use std::rc::Rc;

use serde_json::Value;
use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2, ICoreWebView2_11};
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, DevToolsProtocolEventReceivedEventHandler,
};
use windows::core::{HSTRING, Interface, Result as WindowsResult};

use super::view::text;

/// Asks a page and gives `then` its answer. An error names the method and nothing more: the
/// protocol's own words can quote a cookie.
pub fn call(
    view: &ICoreWebView2,
    method: &str,
    params: Value,
    then: impl FnOnce(Result<Value, String>) + 'static,
) {
    call_in(view, "", method, params, then);
}

/// `call` for a frame of the page that runs in a process of its own, by its session; "" is the page.
pub fn call_in(
    view: &ICoreWebView2,
    session: &str,
    method: &str,
    params: Value,
    then: impl FnOnce(Result<Value, String>) + 'static,
) {
    let failed = format!("the page did not answer {method}");
    let then = Rc::new(Cell::new(Some(then)));
    let answered = then.clone();
    let why = failed.clone();
    let handler =
        CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, text| {
            if let Some(then) = answered.take() {
                let answer = serde_json::from_str(&text).ok().filter(|_| result.is_ok());
                then(answer.ok_or(why));
            }
            Ok(())
        }));
    let (method, params) = (HSTRING::from(method), HSTRING::from(params.to_string()));
    // SAFETY: a live page, called on the main thread.
    let asked = unsafe {
        if session.is_empty() {
            view.CallDevToolsProtocolMethod(&method, &params, &handler)
        } else {
            view.cast::<ICoreWebView2_11>().and_then(|view| {
                view.CallDevToolsProtocolMethodForSession(
                    &HSTRING::from(session),
                    &method,
                    &params,
                    &handler,
                )
            })
        }
    };
    if asked.is_err()
        && let Some(then) = then.take()
    {
        then(Err(failed));
    }
}

/// Gives `then` every event of this name, for as long as the page's window lives.
pub fn hear(
    view: &ICoreWebView2,
    event: &str,
    then: impl Fn(Value) + 'static,
) -> WindowsResult<()> {
    let handler = DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        // SAFETY: the arguments of a running event.
        let told = text(|to| unsafe { args.ParameterObjectAsJson(to) });
        then(serde_json::from_str(&told).unwrap_or_default());
        Ok(())
    }));
    // SAFETY: a live page, called on the main thread.
    unsafe {
        view.GetDevToolsProtocolEventReceiver(&HSTRING::from(event))?
            .add_DevToolsProtocolEventReceived(&handler, &mut 0)
    }
}
