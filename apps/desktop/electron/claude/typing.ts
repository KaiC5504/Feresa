import type { Cdp } from "../cdp";
import { inFrames } from "../pages/watch";

const BEGINS = "if (globalThis.feresa) feresa.before = new Set(feresa.typed); 0";
const ENDS = "for (const field of globalThis.feresa?.typed ?? []) if (!feresa.before?.has(field)) feresa.typed.delete(field); 0";

/** Around what Claude does in a page: what it types is no reason for an update to wait. */
export const claudeTypes = (cdp: Cdp, begins: boolean) =>
  Promise.allSettled([undefined, ...cdp.frames].map((session) => inFrames(cdp, session, begins ? BEGINS : ENDS)));

/** Whether the page's own focus is in a frame of another site, whose process no text for the page reaches. */
export const IS_ELSEWHERE = `(() => {
  for (let at = document.activeElement; at; ) {
    if (at.shadowRoot) at = at.shadowRoot.activeElement;
    else if (at.localName === "iframe" || at.localName === "frame") {
      let own;
      try {
        own = at.contentDocument;
      } catch {}
      if (!own) return true;
      at = own.activeElement;
    } else return false;
  }
  return false;
})()`;

/** Types into the frame of another site that has a field in focus. */
export async function typeElsewhere(cdp: Cdp, text: string) {
  const expression = `(() => {
    const at = document.activeElement;
    return !!at && (at.isContentEditable || at.matches("input, textarea")) && document.execCommand("insertText", false, ${JSON.stringify(text)});
  })()`;
  for (const session of cdp.frames) {
    const done = await cdp.send<{ result: { value?: unknown } }>("Runtime.evaluate", { expression, returnByValue: true }, session).catch(() => undefined);
    if (done?.result.value === true) return;
  }
}
