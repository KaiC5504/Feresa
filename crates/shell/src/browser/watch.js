(() => {
  const watch = (globalThis.feresa ??= (() => {
    const typed = new Set();
    const other = ["button", "checkbox", "color", "file", "hidden", "image", "radio", "range", "reset", "submit"];
    addEventListener("input", (event) => {
      const at = event.composedPath()[0];
      if (!event.isTrusted || !(at instanceof HTMLElement)) return;
      if (at.isContentEditable || at instanceof HTMLTextAreaElement || (at instanceof HTMLInputElement && !other.includes(at.type))) typed.add(at);
    }, true);
    addEventListener("submit", (event) => {
      for (const field of event.target.elements ?? []) typed.delete(field);
    }, true);
    const keys = { typed, took: false };
    // Only once the page has had the key is it known whether it took it.
    addEventListener("keydown", (event) => {
      keys.took = false;
      setTimeout(() => (keys.took = event.defaultPrevented));
    }, true);
    return keys;
  })());
  const holds = (field) => field.isConnected && (field.value ?? field.textContent) !== (field.defaultValue ?? "");
  return {
    typed: [...watch.typed].some(holds),
    playing: [...document.querySelectorAll("video")].some((video) => !video.paused && !video.ended),
    scroll: scrollY,
    took: watch.took,
  };
})()
