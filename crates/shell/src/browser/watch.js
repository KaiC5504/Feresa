(() => {
  const watch = (globalThis.feresa ??= (() => {
    const typed = new Set();
    const chosen = new Set();
    const were = new WeakMap();
    const secret = new WeakSet();
    const picks = ["checkbox", "radio", "range", "color", "date", "datetime-local", "month", "time", "week"];
    const other = ["button", "file", "hidden", "image", "reset", "submit"];
    const isText = (at) => at.isContentEditable || at instanceof HTMLTextAreaElement || (at instanceof HTMLInputElement && !other.includes(at.type) && !picks.slice(0, 4).includes(at.type));
    const textOf = (field) => field.value ?? field.textContent;
    // A site may show a password as plain text later on.
    const learn = (at) => at.type === "password" && secret.add(at);
    // A framework may keep a field's default the same as its value, so only what stood there first tells what was typed.
    addEventListener("focusin", (event) => {
      const at = event.composedPath()[0];
      if (!(at instanceof HTMLElement) || !isText(at)) return;
      learn(at);
      if (!were.has(at)) were.set(at, textOf(at));
    }, true);
    addEventListener("input", (event) => {
      const at = event.composedPath()[0];
      if (!event.isTrusted || !(at instanceof HTMLElement)) return;
      learn(at);
      if (isText(at)) typed.add(at);
      else if (at instanceof HTMLSelectElement || picks.includes(at.type)) chosen.add(at);
    }, true);
    addEventListener("submit", (event) => {
      for (const field of event.target.elements ?? []) {
        typed.delete(field);
        chosen.delete(field);
      }
    }, true);
    const keys = { typed, chosen, were, secret, textOf, took: false };
    // Only once the page has had the key is it known whether it took it.
    addEventListener("keydown", (event) => {
      keys.took = false;
      setTimeout(() => (keys.took = event.defaultPrevented));
    }, true);
    return keys;
  })());
  const holds = (field) => field.isConnected && watch.textOf(field) !== (watch.were.get(field) ?? field.defaultValue ?? "");
  /** A secret is not written down, and what is in a frame or an editor cannot be filled in again. */
  const stays = (field) =>
    window !== top ||
    field.isContentEditable ||
    watch.secret.has(field) ||
    field.type === "password" ||
    /password|one-time-code|(^|\s)cc-/.test(field.autocomplete);
  const allHeld = () => [...watch.typed].filter(holds);
  const allChosen = () => [...watch.chosen].filter((field) => field.isConnected);
  watch.fields = () => {
    /** For each shadow root on the way a selector, and which of those that match. */
    const pathOf = (field) => {
      const root = field.getRootNode();
      const name = field.localName;
      const selector = field.id ? `#${CSS.escape(field.id)}` : field.name ? `${name}[name="${CSS.escape(field.name)}"]` : name;
      const step = [selector, [...root.querySelectorAll(selector)].indexOf(field)];
      return root instanceof ShadowRoot ? [...pathOf(root.host), step] : [step];
    };
    const stateOf = (field) => {
      if (field.type === "checkbox" || field.type === "radio") return { checked: field.checked };
      return field.multiple && field.options ? { picked: [...field.selectedOptions].map((one) => one.value) } : { value: field.value };
    };
    return [...allHeld(), ...allChosen()].filter((field) => !stays(field)).map((field) => ({ path: pathOf(field), ...stateOf(field) }));
  };
  const held = allHeld();
  return {
    typed: held.length > 0,
    stuck: held.some(stays) || allChosen().some(stays),
    playing: [...document.querySelectorAll("video")].some((video) => !video.paused && !video.ended),
    scroll: scrollY,
    took: watch.took,
  };
})()
