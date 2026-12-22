//! Whether a text can be in a page at all. WebView2's own search plays the Windows alert sound for
//! one that is not, and has no way to turn that off.

use std::cell::Cell;
use std::rc::Rc;

use serde_json::Value;
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2;

use super::main_thread::Last;
use super::watch;

/// Finds too much rather than too little. The text is looked for in everything there is and in what
/// is shown alone, as what is hidden can stand in the middle of it, both without spaces, accents and
/// the borders of elements. True for what no script sees into, like a PDF or an element of the
/// page's own making that looks empty.
const CAN_HOLD: &str = r#"((wanted) => {
  const letters = { "ß": "ss", "æ": "ae", "œ": "oe", "ø": "o", "đ": "d", "ð": "d", "ħ": "h", "ł": "l", "ŧ": "t", "ı": "i", "þ": "th" };
  const plain = (text) => text.normalize("NFKD").toLowerCase()
    .replace(/[\s\p{M}\p{C}\p{DI}]/gu, "")
    .replace(/[‘’‚‛]/g, "'")
    .replace(/[“”„‟]/g, '"')
    .replace(/[ßæœøđðħłŧıþ]/g, (letter) => letters[letter])
    .replace(/[\u30a1-\u30f6]/g, (kana) => String.fromCharCode(kana.charCodeAt(0) - 0x60));
  const sought = plain(wanted);
  const isIn = (texts) => plain(texts.join("")).includes(sought);
  if (document.querySelector("embed, object")) return true;

  const all = [], fields = [];
  let closed = false;
  const read = (root) => {
    const nodes = document.createTreeWalker(root, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT);
    while (nodes.nextNode()) {
      const at = nodes.currentNode;
      if (at.nodeType === Node.TEXT_NODE) {
        if (!/^(script|style|noscript|title)$/i.test(at.parentNode.nodeName)) all.push(at.data);
        continue;
      }
      if (at.shadowRoot) read(at.shadowRoot);
      else if (at.localName.includes("-") && !at.firstChild) closed = true;
      const isInput = at instanceof HTMLInputElement && at.type !== "password";
      if (isInput || at instanceof HTMLTextAreaElement) fields.push(at.value, at.placeholder);
      if (isInput || at instanceof HTMLImageElement) fields.push(at.alt);
    }
  };
  read(document);
  if (closed || isIn(all) || isIn(fields)) return true;

  // Not by checkVisibility(): the search opens what is only folded away.
  const shown = [], apart = [];
  const show = (at, to) => {
    if (at.nodeType !== Node.ELEMENT_NODE) return;
    const { display, visibility } = getComputedStyle(at);
    if (display === "none") return;
    if (at.matches("audio, canvas, meter, progress, rp, rt, select, svg, textarea, video")) to = apart;
    const slotted = at instanceof HTMLSlotElement ? at.assignedNodes() : [];
    for (const node of slotted.length ? slotted : (at.shadowRoot ?? at).childNodes) {
      if (node.nodeType !== Node.TEXT_NODE) show(node, to);
      else if (visibility === "visible") to.push(node.data);
    }
  };
  show(document.documentElement, shown);
  return isIn(shown) || isIn(apart);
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
