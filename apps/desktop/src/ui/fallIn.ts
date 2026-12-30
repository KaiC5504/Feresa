/** One step of every endless animation, in ms: 20 a second. */
const STEP = 50;

/**
 * Moves the element's steps onto the same moments as those of every other mark that never stops moving, so that the
 * window is drawn once for all of them. Each keeps its own place in its round.
 */
export async function fallIn(element: Element) {
  for (const animation of element.getAnimations()) {
    // Cancelled while it was still starting, when the element is gone again.
    const started = await animation.ready.catch(() => undefined);
    const at = started?.startTime;
    // Never forward: a start still to come fires `animationend`, which a status mark takes for the end of its easing in.
    if (typeof at === "number") animation.startTime = Math.floor(at / STEP) * STEP;
  }
}
