import type { Cdp } from "../cdp";
import { framesOf, ourWorld } from "../pages/watch";

/** Goes down to the frame of another site at a place, and keeps it for `KEPT`. */
const FRAME_AT = `((x, y) => {
  for (let at = document; ; ) {
    let one = at.elementFromPoint(x, y);
    for (let inner = one; inner; ) {
      one = inner;
      inner = one.shadowRoot?.elementFromPoint(x, y);
      if (inner === one) break;
    }
    if (one?.localName !== "iframe" && one?.localName !== "frame") return null;
    const box = one.getBoundingClientRect();
    const { paddingLeft, paddingTop } = getComputedStyle(one);
    x = ((x - box.x) * one.offsetWidth) / box.width - one.clientLeft - parseFloat(paddingLeft);
    y = ((y - box.y) * one.offsetHeight) / box.height - one.clientTop - parseFloat(paddingTop);
    at = one.contentDocument;
    if (at === null) {
      globalThis.feresaFrame = one;
      return { x, y };
    }
  }
})`;
const KEPT = "(() => { const one = globalThis.feresaFrame; globalThis.feresaFrame = undefined; return one; })()";

export type Within = { session: string; x: number; y: number };

/**
 * The frame in a process of its own at a place, and the place in it, both in CSS pixels. Chromium brings no press there
 * in a page that is laid out for a phone, so it goes to the frame's own session.
 */
export async function frameAt(cdp: Cdp, x: number, y: number, session?: string): Promise<Within | undefined> {
  if (cdp.frames.size === 0) return undefined;
  const [top] = await framesOf(cdp, session);
  const contextId = await ourWorld(cdp, session, top!);
  const ask = <T>(expression: string, returnByValue: boolean) => cdp.send<{ result: T }>("Runtime.evaluate", { expression, contextId, returnByValue }, session);
  const { value: at } = (await ask<{ value?: { x: number; y: number } | null }>(`${FRAME_AT}(${x}, ${y})`, true)).result;
  if (at == null) return undefined;
  const { objectId } = (await ask<{ objectId: string }>(KEPT, false)).result;
  const { node } = await cdp.send<{ node: { frameId?: string } }>("DOM.describeNode", { objectId }, session);
  cdp.tell("Runtime.releaseObject", { objectId }, session);
  for (const own of cdp.frames) {
    const [first] = await framesOf(cdp, own).catch(() => []);
    if (first !== undefined && first === node.frameId) return (await frameAt(cdp, at.x, at.y, own)) ?? { session: own, ...at };
  }
  return undefined;
}
