const typesText = (target: EventTarget | null) =>
  target instanceof HTMLTextAreaElement || (target instanceof HTMLInputElement && target.type !== "checkbox");

/**
 * With Windows set to hide the pointer while typing, the page hides it too until it moves.
 * Windows shows the pointer again at any change of cursor, and the cursor under a resting pointer
 * changes whenever content moves beneath it: a reply streaming in, the message box growing a line.
 */
export function hidePointerWhileTyping(systemHides: () => Promise<boolean>): () => void {
  const root = document.documentElement;
  let hides = false;
  let at = "";
  const check = () => void systemHides().then((on) => (hides = on));
  const show = () => root.removeAttribute("data-typing");
  const onKeyDown = (event: KeyboardEvent) => {
    if (!hides || event.ctrlKey || event.altKey || event.metaKey || !typesText(event.target)) return;
    root.setAttribute("data-typing", "");
  };
  const onPointerMove = (event: PointerEvent) => {
    // Windows also sends a mouse move without movement whenever a window changes under the pointer.
    const now = `${event.screenX},${event.screenY}`;
    if (now === at) return;
    at = now;
    show();
  };
  check();
  window.addEventListener("focus", check);
  window.addEventListener("keydown", onKeyDown, true);
  window.addEventListener("pointermove", onPointerMove, true);
  window.addEventListener("pointerdown", show, true);
  return () => {
    window.removeEventListener("focus", check);
    window.removeEventListener("keydown", onKeyDown, true);
    window.removeEventListener("pointermove", onPointerMove, true);
    window.removeEventListener("pointerdown", show, true);
    show();
  };
}
