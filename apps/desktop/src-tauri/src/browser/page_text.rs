//! Whether a text can be in a page at all. WebView2's own search plays the Windows alert sound for
//! one that is not, and has no way to turn that off.

use std::cell::Cell;
use std::rc::Rc;

use serde_json::Value;
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2;

use super::main_thread::Last;
use super::watch;

/// Finds too much rather than too little: without spaces, accents and the borders of elements, and
/// true for what no script sees into, like a PDF or an element of the page's own making that looks
/// empty.
const CAN_HOLD: &str = r#"((wanted) => {
  const letters = { "ß": "ss", "æ": "ae", "œ": "oe", "ø": "o", "đ": "d", "ð": "d", "ł": "l", "ı": "i", "þ": "th" };
  const plain = (text) => text.normalize("NFKD").toLowerCase()
    .replace(/[\s\p{M}\p{Cf}]/gu, "")
    .replace(/[‘’‚‛]/g, "'")
    .replace(/[“”„‟]/g, '"')
    .replace(/[ßæœøđðłıþ]/g, (letter) => letters[letter])
    .replace(/[\u30a1-\u30f6]/g, (kana) => String.fromCharCode(kana.charCodeAt(0) - 0x60));
  if (document.querySelector("embed, object")) return true;
  const texts = [];
  let closed = false;
  const read = (root) => {
    const nodes = document.createTreeWalker(root, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT);
    while (nodes.nextNode()) {
      const at = nodes.currentNode;
      if (at.nodeType === Node.TEXT_NODE) {
        if (!/^(script|style|noscript)$/i.test(at.parentNode.nodeName)) texts.push(at.data);
        continue;
      }
      if (at.shadowRoot) read(at.shadowRoot);
      else if (at.localName.includes("-") && !at.firstChild) closed = true;
      for (const said of [at.value, at.placeholder, at.alt]) if (typeof said === "string") texts.push(said);
    }
  };
  read(document);
  return closed || plain(texts.join("")).includes(plain(wanted));
})"#;

/// Gives `then` false only when no match is possible in the page or a frame of it.
pub fn may_hold(
    view: &ICoreWebView2,
    frames: &[String],
    text: &str,
    then: impl FnOnce(bool) + 'static,
) {
    let may = Rc::new(Cell::new(false));
    let found = may.clone();
    let done = Last::new(move || then(found.get()));
    let script = format!("{CAN_HOLD}({})", Value::from(text));
    for session in [""].into_iter().chain(frames.iter().map(String::as_str)) {
        let may = may.clone();
        let hear = move |_, answer: Option<Value>| {
            if answer != Some(false.into()) {
                may.set(true);
            }
        };
        watch::in_frames(view, session, &script, hear, &done);
    }
}
