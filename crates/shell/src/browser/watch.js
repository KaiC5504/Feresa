(() => {
  const watch = (globalThis.feresa ??= (() => {
    const typed = new Set();
    const chosen = new Set();
    const were = new WeakMap();
    const picks = ["checkbox", "radio", "range", "color", "date", "datetime-local", "month", "time", "week"];
    const other = ["button", "file", "hidden", "image", "reset", "submit"];
    const isText = (at) => at.isContentEditable || at instanceof HTMLTextAreaElement || (at instanceof HTMLInputElement && !other.includes(at.type) && !picks.slice(0, 4).includes(at.type));
    const textOf = (field) => field.value ?? field.textContent;
    // A framework may keep a field's default the same as its value, so only what stood there first tells what was typed.
    addEventListener("focusin", (event) => {
      const at = event.composedPath()[0];
      if (at instanceof HTMLElement && isText(at) && !were.has(at)) were.set(at, textOf(at));
    }, true);
    addEventListener("input", (event) => {
      const at = event.composedPath()[0];
      if (!event.isTrusted || !(at instanceof HTMLElement)) return;
      if (isText(at)) typed.add(at);
      else if (at instanceof HTMLSelectElement || picks.includes(at.type)) chosen.add(at);
    }, true);
    addEventListener("submit", (event) => {
      for (const field of event.target.elements ?? []) {
        typed.delete(field);
        chosen.delete(field);
      }
    }, true);
    const keys = { typed, chosen, were, textOf, took: false };
    // Only once the page has had the key is it known whether it took it.
    addEventListener("keydown", (event) => {
      keys.took = false;
      setTimeout(() => (keys.took = event.defaultPrevented));
    }, true);
    return keys;
  })());
  const holds = (field) => field.isConnected && watch.textOf(field) !== (watch.were.get(field) ?? field.defaultValue ?? "");
  /** A secret is not written down, and the rest is found again only in the page's own document. */
  const stays = (field) =>
    window !== top ||
    field.getRootNode() !== document ||
    field.isContentEditable ||
    field.type === "password" ||
    /password|one-time-code|(^|\s)cc-/.test(field.autocomplete);
  const allHeld = () => [...watch.typed].filter(holds);
  watch.fields = () => {
    const only = (selector) => (document.querySelectorAll(selector).length === 1 ? selector : undefined);
    const pathOf = (field) => {
      if (field === document.documentElement) return "html";
      const name = field.localName;
      const known = (field.id && only(`#${CSS.escape(field.id)}`)) || (field.name && only(`${name}[name="${CSS.escape(field.name)}"]`));
      if (known) return known;
      const alike = [...field.parentElement.children].filter((one) => one.localName === name);
      return `${pathOf(field.parentElement)} > ${name}:nth-of-type(${alike.indexOf(field) + 1})`;
    };
    const chosen = [...watch.chosen].filter((field) => field.isConnected);
    return [
      ...allHeld().map((field) => ({ path: pathOf(field), value: field.value })),
      ...chosen.map((field) => ({
        path: pathOf(field),
        ...(field.type === "checkbox" || field.type === "radio" ? { checked: field.checked } : field.multiple ? { picked: [...field.selectedOptions].map((one) => one.value) } : { value: field.value }),
      })),
    ].filter(({ path }) => !stays(document.querySelector(path)));
  };
  const held = allHeld();
  return {
    typed: held.length > 0,
    stuck: held.some(stays),
    playing: [...document.querySelectorAll("video")].some((video) => !video.paused && !video.ended),
    scroll: scrollY,
    took: watch.took,
  };
})()
