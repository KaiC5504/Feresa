/** As long as Windows' own text fields blink on after the last key. */
const BLINKS_FOR_MS = 5_000;

/** Each blink of the text cursor draws the whole window anew, so it stands still while nobody types. */
export function restCaret(): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let still: Element | undefined;
  const blink = () => {
    still?.removeAttribute("data-caret");
    still = undefined;
  };
  const stir = () => {
    blink();
    clearTimeout(timer);
    timer = setTimeout(() => {
      const { activeElement, body } = document;
      if (activeElement === null || activeElement === body) return;
      still = activeElement;
      still.setAttribute("data-caret", "still");
    }, BLINKS_FOR_MS);
  };
  stir();
  const listening = new AbortController();
  for (const event of ["keydown", "input", "pointerdown", "focusin", "focus"])
    window.addEventListener(event, stir, { signal: listening.signal, capture: true, passive: true });
  return () => {
    listening.abort();
    clearTimeout(timer);
    blink();
  };
}
