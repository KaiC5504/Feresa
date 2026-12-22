// Reads a page for Claude and finds the places in it. Runs in Feresa's own script world, once per
// document, and is kept there with the refs it has given out.
(start) => {
  const hand = (globalThis.feresaHand ??= (() => {
    const refs = new Map();
    const names = new WeakMap();
    let seen = new Set();
    let typedBefore = new Set();
    let changedAt = performance.now();
    let pointer;

    const SKIPPED = new Set(["script", "style", "noscript", "template", "head", "link", "meta"]);
    const ROLES = new Set([
      "button", "checkbox", "combobox", "link", "listbox", "menuitem", "menuitemcheckbox", "menuitemradio",
      "option", "radio", "searchbox", "slider", "spinbutton", "switch", "tab", "textbox", "treeitem",
    ]);
    const NOT_TYPED = new Set(["button", "checkbox", "file", "hidden", "image", "radio", "reset", "submit"]);
    const SET_WHOLE = new Set(["color", "date", "datetime-local", "month", "range", "time", "week"]);
    const NAME_LENGTH = 120;

    new MutationObserver((changes) => {
      if (changes.some((change) => change.target !== pointer)) changedAt = performance.now();
    }).observe(document, { subtree: true, childList: true, characterData: true, attributes: true });

    const plain = (text) => (text ?? "").replace(/\s+/g, " ").trim();
    const short = (text, most = NAME_LENGTH) => {
      const all = plain(text);
      return all.length > most ? `${all.slice(0, most)}…` : all;
    };
    const quoted = (text) => (text ? ` "${text.replaceAll('"', "'")}"` : "");
    const styleOf = (el) => el.ownerDocument.defaultView.getComputedStyle(el);
    const isField = (el) => el.localName === "textarea" || (el.localName === "input" && !NOT_TYPED.has(el.type));
    const isEditor = (el) => el.isContentEditable && !el.parentElement?.isContentEditable;

    const kindOf = (el) => {
      const role = el.getAttribute("role");
      if (role && ROLES.has(role)) return role;
      switch (el.localName) {
        case "a":
          return el.hasAttribute("href") ? "link" : undefined;
        case "button":
        case "summary":
          return "button";
        case "select":
          return "select";
        case "textarea":
          return "textbox";
        case "input":
          if (el.type === "hidden") return undefined;
          if (["button", "image", "reset", "submit"].includes(el.type)) return "button";
          return ["checkbox", "file", "radio"].includes(el.type) || SET_WHOLE.has(el.type) ? el.type : "textbox";
      }
      if (isEditor(el)) return "textbox";
      if (el.hasAttribute("onclick") || el.tabIndex >= 0) return "clickable";
      const { parentElement } = el;
      const isPointed = styleOf(el).cursor === "pointer" && !el.closest("a, button, label, select, summary");
      return isPointed && !(parentElement && styleOf(parentElement).cursor === "pointer") ? "clickable" : undefined;
    };

    const labelOf = (el) => {
      const by = el.getAttribute("aria-labelledby");
      const root = el.getRootNode();
      const labelled = by && by.split(/\s+/).map((id) => root.getElementById?.(id)?.textContent ?? "").join(" ");
      const own = plain(el.getAttribute("aria-label")) || plain(labelled);
      if (own) return own;
      const labels = [...(el.labels ?? [])].map((label) => label.innerText).join(" ");
      if (isField(el) || el.localName === "select" || ["checkbox", "file", "radio"].includes(el.type)) {
        return plain(labels) || plain(el.placeholder) || plain(el.title) || plain(el.name);
      }
      if (el.localName === "input") return plain(el.value) || plain(el.alt) || plain(el.title);
      const pictured = [...el.querySelectorAll("img[alt], svg title")].map((at) => at.alt ?? at.textContent).join(" ");
      return plain(el.innerText) || plain(el.title) || plain(pictured) || plain(el.id);
    };

    const refOf = (el) => {
      let ref = names.get(el);
      if (!ref) {
        ref = `e${hand.next++}`;
        names.set(el, ref);
        refs.set(ref, new WeakRef(el));
      }
      return ref;
    };

    const valueOf = (el) => {
      if (el.localName === "select") {
        const chosen = short(el.selectedOptions[0]?.text, 60);
        const options = [...el.options].slice(0, 12).map((option) => short(option.text, 40));
        const more = el.options.length > options.length ? ", …" : "";
        return ` = "${chosen}" of: ${options.join(", ")}${more}`;
      }
      if (el.type === "file") return el.files.length ? ` = ${el.files.length} chosen` : "";
      if (el.type === "password") return el.value ? " = filled in" : "";
      if (isField(el)) return el.value ? ` = "${short(el.value, 200)}"` : "";
      return "";
    };

    const stateOf = (el) => {
      const states = [];
      const says = (name) => el.getAttribute(`aria-${name}`);
      if (el.disabled || says("disabled") === "true") states.push("disabled");
      if (el.checked || says("checked") === "true") states.push("checked");
      if (says("selected") === "true" || says("current") === "page") states.push("selected");
      if (says("pressed") === "true") states.push("pressed");
      const isOpen = el.localName === "summary" ? `${el.parentElement.open}` : says("expanded");
      if (isOpen) states.push(isOpen === "true" ? "open" : "closed");
      if (el.readOnly) states.push("read only");
      return states.length ? ` (${states.join(", ")})` : "";
    };

    const described = (el) => `${kindOf(el) ?? el.localName}${quoted(short(labelOf(el)))}`;
    const listed = (el, kind) => `[${refOf(el)} ${kind}${quoted(short(labelOf(el)))}${valueOf(el)}${stateOf(el)}]`;

    // Whether it holds more than a name can say.
    const isLarge = (el) =>
      !el.matches("select, input, textarea") &&
      (plain(el.innerText).length > NAME_LENGTH ||
        [...el.querySelectorAll("a[href], button, input, select, textarea, [role=button]")].some((at) => at !== el));

    const outline = () => {
      const lines = [];
      let line = "";
      const end = () => {
        const text = line.replace(/[ \t]+/g, " ").trim();
        if (text && !/^([-|]\s*)+$/.test(text)) lines.push(text);
        line = "";
      };
      const inside = (node) => {
        for (const child of node.childNodes) visit(child);
      };
      const visitFrame = (el) => {
        end();
        let own;
        try {
          own = el.contentDocument;
        } catch {}
        const name = quoted(short(el.title || el.name));
        if (own?.body) {
          lines.push(`frame${name}:`);
          visit(own.body);
        } else if (el.src && el.getBoundingClientRect().width > 1) {
          lines.push(`(a frame${name} of another site, ${short(el.src, 100)}: see it in a screenshot and click by x,y)`);
        }
        end();
      };
      const visit = (node) => {
        if (node.nodeType === Node.TEXT_NODE) {
          const style = styleOf(node.parentElement ?? node.getRootNode().host);
          if (style.visibility !== "visible") return;
          if (style.whiteSpace.startsWith("pre")) {
            node.data.split("\n").forEach((part, at) => {
              if (at) end();
              line += part;
            });
          } else line += node.data.replace(/\s+/g, " ");
          return;
        }
        if (node.nodeType !== Node.ELEMENT_NODE) return;
        const el = node;
        const tag = el.localName;
        if (SKIPPED.has(tag) || el === pointer) return;
        if (tag === "br") return end();
        const style = styleOf(el);
        if (style.display === "none" || style.contentVisibility === "hidden") return;
        const isShown = style.visibility === "visible";
        if (tag === "iframe" || tag === "frame") return isShown ? visitFrame(el) : undefined;
        if (style.display === "table-cell" && el.previousElementSibling) line += " | ";
        const isBlock = !/^(inline|contents|table-cell|ruby)/.test(style.display);
        if (isBlock) end();
        if (/^h[1-6]$/.test(tag)) line += `${"#".repeat(Number(tag[1]))} `;
        else if (style.display === "list-item") line += "- ";

        // A field is listed by its label's words, and one that only its label shows in the label's place.
        const { control } = el;
        if (tag === "label" && control?.localName && control.type !== "hidden" && !el.querySelector("a[href], button")) {
          if (holds(el, control) || styleOf(control).display === "none") line += ` ${listed(control, kindOf(control))} `;
          return isBlock ? end() : undefined;
        }

        const kind = isShown ? kindOf(el) : undefined;
        if (kind && !isLarge(el) && !isEditor(el)) line += ` ${listed(el, kind)} `;
        else {
          if (kind) line += ` [${refOf(el)} ${kind}${quoted(short(isEditor(el) ? el.getAttribute("aria-label") : ""))}${stateOf(el)}] `;
          if (tag === "img") {
            if (isShown && plain(el.alt) && el.width > 24) line += ` (image${quoted(short(el.alt))}) `;
          } else if (["canvas", "video", "audio", "embed", "object"].includes(tag)) {
            if (isShown) line += ` (${tag}${quoted(short(el.getAttribute("aria-label")))}) `;
          } else if (tag === "svg") {
            const title = plain(el.getAttribute("aria-label") || el.querySelector("title")?.textContent);
            if (isShown && title) line += ` (image${quoted(short(title))}) `;
          } else if (tag === "slot" && el.assignedNodes().length) el.assignedNodes().forEach(visit);
          else inside(el.shadowRoot ?? el);
        }
        if (isBlock) end();
      };
      if (document.body) visit(document.body);
      end();
      return lines;
    };

    // From `from`, as many whole lines as fit in `most` characters.
    const part = (lines, from, most) => {
      let length = 0;
      let to = from;
      while (to < lines.length && (length += lines[to].length + 1) <= most) to++;
      if (to === from && to < lines.length) return { text: lines[to].slice(0, most), to: to + 1 };
      return { text: lines.slice(from, to).join("\n"), to };
    };

    const found = (ref) => {
      const el = refs.get(ref.trim().replace(/^\[|\]$/g, ""))?.deref();
      if (!el?.isConnected) throw new Error(`${ref} is not on the page now. Read it again.`);
      return el;
    };

    const framesOver = (el) => {
      const over = [];
      for (let at = el.ownerDocument.defaultView.frameElement; at; at = at.ownerDocument.defaultView.frameElement) over.push(at);
      return over;
    };
    // A place in an element's own frame as one in the page.
    const inPage = (el, { x, y }) => {
      for (const frame of framesOver(el)) {
        const at = frame.getBoundingClientRect();
        x += at.left + frame.clientLeft;
        y += at.top + frame.clientTop;
      }
      return { x, y };
    };

    const deepest = (x, y) => {
      let root = document;
      let el;
      for (;;) {
        const at = root.elementFromPoint(x, y);
        if (!at || at === el) return el;
        el = at;
        if (at.shadowRoot) root = at.shadowRoot;
        else if (at.localName === "iframe") {
          let own;
          try {
            own = at.contentDocument;
          } catch {}
          if (!own) return at;
          const box = at.getBoundingClientRect();
          x -= box.left + at.clientLeft;
          y -= box.top + at.clientTop;
          root = own;
        } else return el;
      }
    };
    const holds = (outer, inner) => {
      for (let at = inner; at; at = at.parentNode ?? at.host) if (at === outer) return true;
      return false;
    };

    const boxOf = (el) => {
      const hasRoom = (box) => box.width > 1 && box.height > 1;
      const own = [...el.getClientRects()].find(hasRoom);
      // A checkbox drawn by its label is often hidden itself.
      const drawn = own && styleOf(el).opacity !== "0" ? undefined : el.labels?.[0];
      return drawn ? { el: drawn, box: [...drawn.getClientRects()].find(hasRoom) ?? own } : { el, box: own };
    };

    const place = (ref) => {
      const wanted = found(ref);
      const { el } = boxOf(wanted);
      el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
      const { box } = boxOf(wanted);
      const name = described(wanted);
      if (!box) throw new Error(`${ref} (${name}) is hidden on the page now.`);
      const view = el.ownerDocument.defaultView;
      const left = Math.max(box.left, 0);
      const top = Math.max(box.top, 0);
      const width = Math.min(box.right, view.innerWidth) - left;
      const height = Math.min(box.bottom, view.innerHeight) - top;
      let over;
      for (const [across, down] of [[0.5, 0.5], [0.5, 0.2], [0.5, 0.8], [0.1, 0.5], [0.9, 0.5]]) {
        const at = inPage(el, { x: left + width * across, y: top + height * down });
        const hit = deepest(at.x, at.y);
        if (hit && (holds(el, hit) || holds(wanted, hit) || hit.closest?.("label")?.control === wanted)) return { ...at, name };
        over ??= hit;
      }
      if (over) throw new Error(`${ref} (${name}) is covered by [${refOf(over)} ${described(over)}].`);
      throw new Error(`${ref} (${name}) cannot be brought into view.`);
    };

    const spot = (x, y) => {
      if (!(x >= 0 && y >= 0 && x < innerWidth && y < innerHeight)) throw new Error("That is outside the picture.");
      const hit = deepest(x, y);
      return { x, y, name: hit ? described(hit) : "the page" };
    };

    const tell = (el, ...events) => {
      const { Event } = el.ownerDocument.defaultView;
      for (const name of events) el.dispatchEvent(new Event(name, { bubbles: true, composed: true }));
    };
    const write = (el, value) => {
      const { HTMLInputElement, HTMLTextAreaElement } = el.ownerDocument.defaultView;
      const { prototype } = el.localName === "textarea" ? HTMLTextAreaElement : HTMLInputElement;
      Object.getOwnPropertyDescriptor(prototype, "value").set.call(el, value);
      tell(el, "input", "change");
    };

    const point = async (x, y) => {
      const { documentElement } = document;
      if (!pointer?.isConnected) {
        pointer = document.createElement("div");
        pointer.setAttribute("aria-hidden", "true");
        pointer.style.cssText =
          "all:initial;position:fixed;inset:0 auto auto 0;margin:0;border:0;padding:0;background:none;overflow:visible;width:0;height:0;pointer-events:none;z-index:2147483647";
        pointer.attachShadow({ mode: "closed" }).innerHTML =
          `<svg viewBox="0 0 24 24" width="24" height="24" style="position:absolute;left:-5px;top:-3px;filter:drop-shadow(0 1px 2px #0006)"><path d="M5 3l14 7.5-6.2 1.7L9.6 18z" fill="#d97757" stroke="#fff" stroke-width="1.6" stroke-linejoin="round"/></svg>`;
        pointer.style.transform = `translate(${innerWidth / 2}px, ${innerHeight / 2}px)`;
        documentElement.append(pointer);
      }
      // Dialogs lie above everything that is not in the top layer after them.
      pointer.popover = "manual";
      if (pointer.matches(":popover-open")) pointer.hidePopover();
      pointer.showPopover();
      const isStill = matchMedia("(prefers-reduced-motion: reduce)").matches;
      pointer.getBoundingClientRect();
      pointer.style.transition = isStill ? "none" : "transform 320ms cubic-bezier(.2, 0, 0, 1)";
      pointer.style.transform = `translate(${x}px, ${y}px)`;
      if (!isStill) await new Promise((done) => setTimeout(done, 340));
    };

    const scrollerAt = (at) => {
      const { scrollingElement } = document;
      for (let el = at; el; el = el.parentElement ?? el.getRootNode().host) {
        const isLong = el.scrollHeight > el.clientHeight + 1;
        if (isLong && el !== scrollingElement && /auto|scroll/.test(styleOf(el).overflowY)) return el;
      }
      return scrollingElement ?? document.documentElement;
    };

    return {
      next: 1,
      quiet: () => performance.now() - changedAt,
      read(from, most) {
        const lines = outline();
        seen = new Set(lines);
        return { ...part(lines, Math.min(from, lines.length), most), of: lines.length };
      },
      fresh(most) {
        const lines = outline();
        const news = lines.filter((line) => !seen.has(line));
        seen = new Set(lines);
        const { text, to } = part(news, 0, most);
        return { text, more: news.length - to, of: lines.length };
      },
      place,
      spot,
      point,
      hide(isHidden) {
        if (pointer) pointer.style.visibility = isHidden ? "hidden" : "visible";
        return new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done())));
      },
      rest: () => pointer?.remove(),
      // Those from before anyone listened. A site need not say how a request to it ended.
      requests: () =>
        [...performance.getEntriesByType("navigation"), ...performance.getEntriesByType("resource")]
          .map(({ name, initiatorType, responseStatus }) => {
            const kind = { navigation: "document", xmlhttprequest: "xhr" }[initiatorType] ?? initiatorType;
            return { url: name, kind, status: responseStatus };
          })
          .filter(({ kind, status }) => status >= 400 || ["document", "fetch", "xhr"].includes(kind)),
      size: () => ({ width: innerWidth, height: innerHeight }),
      begin() {
        typedBefore = new Set(globalThis.feresa?.typed);
      },
      // What Claude typed is no reason for an update to wait.
      end() {
        const typed = globalThis.feresa?.typed;
        for (const field of typed ?? []) if (!typedBefore.has(field)) typed.delete(field);
      },
      focus(ref) {
        const el = found(ref);
        const name = described(el);
        if (el.disabled || el.readOnly) throw new Error(`${ref} (${name}) takes no text now.`);
        if (el.localName === "input" && el.type === "file") return { kind: "file", name };
        const editor = el.isContentEditable;
        if (!isField(el) && !editor) throw new Error(`${ref} (${name}) is not a field to type in.`);
        el.focus({ preventScroll: true });
        if (SET_WHOLE.has(el.type)) return { kind: "whole", name };
        if (editor) el.ownerDocument.getSelection().selectAllChildren(el);
        else el.select();
        return { kind: "text", name };
      },
      element: found,
      focusOn: (ref) => found(ref).focus(),
      clear: () => void document.execCommand("delete"),
      write(ref, value) {
        const el = found(ref);
        write(el, value);
        if (el.value !== value) throw new Error(`${ref} did not take it; it holds "${short(el.value)}". A date is written like 2026-03-31.`);
      },
      written(ref, value) {
        const el = found(ref);
        if (el.isContentEditable || el.value === value.replaceAll("\r\n", "\n")) return "";
        return `The field now holds "${el.type === "password" ? "something else" : short(el.value, 200)}".`;
      },
      select(ref, wanted) {
        const el = found(ref);
        const name = described(el);
        if (el.localName !== "select") throw new Error(`${ref} (${name}) is not a plain list. Click it and then the option.`);
        const options = [...el.options];
        const is = (text) => plain(text).toLowerCase() === plain(wanted).toLowerCase();
        const option = options.find((at) => is(at.text)) ?? options.find((at) => is(at.value));
        if (!option) throw new Error(`${ref} has no option "${short(wanted)}". It has: ${short(options.map((at) => at.text).join(", "), 1500)}`);
        el.focus({ preventScroll: true });
        option.selected = true;
        tell(el, "input", "change");
        return { name };
      },
      scroll(ref, x, y, way) {
        const at = ref ? found(ref) : x === null ? deepest(innerWidth / 2, innerHeight / 2) : deepest(x, y);
        if (!way) {
          at?.scrollIntoView({ block: "center", behavior: "instant" });
          return `Brought ${at ? described(at) : "it"} into view.`;
        }
        const box = scrollerAt(at);
        const view = box === document.scrollingElement ? innerHeight : box.clientHeight;
        const to = { up: box.scrollTop - view * 0.85, down: box.scrollTop + view * 0.85, top: 0, bottom: box.scrollHeight }[way];
        if (to === undefined) throw new Error("Scroll up, down, top or bottom.");
        box.scrollTo({ top: to, behavior: "instant" });
        return `Scrolled ${way}, to ${Math.round(box.scrollTop)} of ${Math.max(0, box.scrollHeight - view)}.`;
      },
      has(wanted) {
        const sought = plain(wanted).toLowerCase();
        return outline().some((line) => line.toLowerCase().includes(sought)) || plain(document.body?.innerText).toLowerCase().includes(sought);
      },
      nameOf: (el) => `[${refOf(el)} ${described(el)}]`,
    };
  })());
  hand.next = Math.max(hand.next, start);
  return hand;
}
