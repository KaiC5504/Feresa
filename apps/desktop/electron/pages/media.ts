import type { Cdp } from "../cdp";
import { framesOf, inFrames, ourWorld } from "./watch";

const STOP = `(() => {
  globalThis.feresaStopped = [...document.querySelectorAll("video, audio")].filter((one) => !one.paused);
  for (const one of globalThis.feresaStopped) one.pause();
})()`;
const GO_ON = `(() => {
  for (const one of globalThis.feresaStopped ?? []) one.play().catch(() => {});
  delete globalThis.feresaStopped;
})()`;

const inAll = (cdp: Cdp, script: string) =>
  Promise.all([undefined, ...cdp.frames].map((session) => inFrames(cdp, session, script).catch(() => {})));

/** What sleep stops, Chromium does not start again. This pauses it before, frames included, and `goOnPlaying` starts just that. */
export const stopPlaying = (cdp: Cdp) => inAll(cdp, STOP);
export const goOnPlaying = (cdp: Cdp) => inAll(cdp, GO_ON);

/** Web Audio that stood still when the sound stopped. What its page had suspended before stays so. */
const RESUME = `function (ago) {
  const stopped = performance.now() - ago;
  for (const one of this)
    if (one.state === "suspended" && Math.abs(one.getOutputTimestamp().performanceTime - stopped) < 1_000) one.resume().catch(() => {});
}`;

type Remote = { objectId: string };

/** The page alone holds its Web Audio, so it is looked for among all the objects of the page's own world. */
async function resumeIn(cdp: Cdp, session: string | undefined, frame: string, at: number) {
  const send = <T>(method: string, params: object) => cdp.send<T>(method, params, session);
  const contextId = await ourWorld(cdp, session, frame);
  const { result: ours } = await send<{ result: Remote }>("Runtime.evaluate", { expression: "document", contextId });
  const { node } = await send<{ node: { backendNodeId: number } }>("DOM.describeNode", ours);
  const { object: theirs } = await send<{ object: Remote }>("DOM.resolveNode", { backendNodeId: node.backendNodeId });
  const { result: kind } = await send<{ result: Remote }>("Runtime.callFunctionOn", { objectId: theirs.objectId, functionDeclaration: "function () { return this.defaultView.AudioContext.prototype }" });
  const { objects } = await send<{ objects: Remote }>("Runtime.queryObjects", { prototypeObjectId: kind.objectId });
  await send("Runtime.callFunctionOn", { objectId: objects.objectId, functionDeclaration: RESUME, arguments: [{ value: Date.now() - at }] });
  for (const { objectId } of [ours, theirs, kind, objects]) cdp.tell("Runtime.releaseObject", { objectId }, session);
}

/** Chromium suspends all Web Audio when its sound process ends, as it did `at` this time. */
export async function resumeContexts(cdp: Cdp, at: number) {
  for (const session of [undefined, ...cdp.frames])
    for (const frame of await framesOf(cdp, session).catch(() => [])) await resumeIn(cdp, session, frame, at).catch(() => {});
}
