import "./Tooltip.css";

const SHOW_MS = 500;
/** Moving from one hint to the next within this long shows the next at once. */
const WARM_MS = 300;
const GAP = 6;
const EDGE = 8;

/**
 * Shows every `title` in the page's own colours instead of Chromium's white system box. The title
 * is lifted off the element while it is hovered, so the system box never opens, and put back after.
 * An element's `aria-keyshortcuts` shows after its title, as the keys are written on Windows.
 */
export function themeTooltips(): () => void {
  const tip = document.createElement("div");
  tip.className = "tooltip";
  tip.setAttribute("role", "tooltip");
  tip.hidden = true;
  document.body.append(tip);

  let owner: HTMLElement | undefined;
  let lifted = "";
  let timer: number | undefined;
  let hiddenAt = -Infinity;

  const place = (target: HTMLElement) => {
    const box = target.getBoundingClientRect();
    const width = tip.offsetWidth;
    const height = tip.offsetHeight;
    const left = Math.min(Math.max(box.left + box.width / 2 - width / 2, EDGE), innerWidth - width - EDGE);
    const below = box.bottom + GAP;
    const top = below + height + EDGE <= innerHeight ? below : Math.max(box.top - GAP - height, EDGE);
    tip.style.transform = `translate(${Math.round(left)}px, ${Math.round(top)}px)`;
  };

  const show = () => {
    if (owner === undefined || !owner.isConnected || lifted.trim() === "") return;
    tip.textContent = lifted;
    const keys = owner.getAttribute("aria-keyshortcuts");
    if (keys !== null) {
      const shown = document.createElement("span");
      shown.className = "tooltip-keys";
      shown.textContent = keys.replaceAll("Control+", "Ctrl+");
      tip.append(shown);
    }
    tip.hidden = false;
    place(owner);
  };

  // A row that redraws sets its title again under the pointer, which would open the system box too.
  const again = new MutationObserver(() => {
    const title = owner?.getAttribute("title") ?? null;
    if (owner === undefined || title === null) return;
    owner.removeAttribute("title");
    if (title === lifted) return;
    lifted = title;
    if (title.trim() === "") tip.hidden = true;
    else if (!tip.hidden) show();
  });

  const release = () => {
    clearTimeout(timer);
    again.disconnect();
    if (owner !== undefined && !owner.hasAttribute("title")) owner.setAttribute("title", lifted);
    if (!tip.hidden) hiddenAt = performance.now();
    tip.hidden = true;
    owner = undefined;
  };

  const onOver = (event: PointerEvent) => {
    const target = event.target instanceof Element ? event.target.closest<HTMLElement>("[title]") : null;
    if (target === null || target === owner) return;
    const title = target.getAttribute("title") ?? "";
    release();
    if (title.trim() === "") return;
    owner = target;
    lifted = title;
    target.removeAttribute("title");
    again.observe(target, { attributeFilter: ["title"] });
    if (performance.now() - hiddenAt < WARM_MS) show();
    else timer = window.setTimeout(show, SHOW_MS);
  };

  const onOut = (event: PointerEvent) => {
    if (owner === undefined) return;
    const next = event.relatedTarget;
    if (next instanceof Node && owner.contains(next)) return;
    release();
  };

  const onDismiss = () => {
    if (owner !== undefined) release();
  };

  // Lists scroll by themselves as replies stream; only a scroll that moves the element counts.
  const onScroll = (event: Event) => {
    if (owner !== undefined && event.target instanceof Node && event.target.contains(owner)) release();
  };

  document.addEventListener("pointerover", onOver, true);
  document.addEventListener("pointerout", onOut, true);
  document.addEventListener("pointerdown", onDismiss, true);
  document.addEventListener("keydown", onDismiss, true);
  document.addEventListener("scroll", onScroll, true);
  window.addEventListener("blur", onDismiss);
  return () => {
    release();
    document.removeEventListener("pointerover", onOver, true);
    document.removeEventListener("pointerout", onOut, true);
    document.removeEventListener("pointerdown", onDismiss, true);
    document.removeEventListener("keydown", onDismiss, true);
    document.removeEventListener("scroll", onScroll, true);
    window.removeEventListener("blur", onDismiss);
    tip.remove();
  };
}
