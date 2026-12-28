import type { Cdp } from "../cdp";
import { framesOf, MEND, ourWorld } from "./watch";

/** Chromium tells its log of the players once a second. */
const LOGGED_WITHIN = 1_200;

type Remote = { objectId?: string };
/** Players of one frame that were playing, as Chromium holds them for us. */
export type Stopped = { session: string | undefined; objectId: string };

/** The page may hold some alone, so they are looked for among all the objects of the page's own world. */
async function onAllIn(cdp: Cdp, session: string | undefined, frame: string, kind: string, work: string, given: unknown[] = []): Promise<string | undefined> {
  const send = <T>(method: string, params: object) => cdp.send<T>(method, params, session);
  const contextId = await ourWorld(cdp, session, frame);
  const { result: ours } = await send<{ result: Remote }>("Runtime.evaluate", { expression: "document", contextId });
  const { node } = await send<{ node: { backendNodeId: number } }>("DOM.describeNode", ours);
  const { object: theirs } = await send<{ object: Remote }>("DOM.resolveNode", { backendNodeId: node.backendNodeId });
  const { result: of } = await send<{ result: Remote }>("Runtime.callFunctionOn", { objectId: theirs.objectId, functionDeclaration: `function () { return this.defaultView.${kind}.prototype }` });
  const { objects } = await send<{ objects: Remote }>("Runtime.queryObjects", { prototypeObjectId: of.objectId });
  // The prototypes of `<audio>` and `<video>` are found as well, and throw when asked anything.
  const functionDeclaration = `function (...given) { return (${work}).apply(this.filter((one) => !Object.hasOwn(one, "constructor")), given); }`;
  const { result } = await send<{ result: Remote }>("Runtime.callFunctionOn", { objectId: objects.objectId, functionDeclaration, arguments: given.map((value) => ({ value })) });
  for (const { objectId } of [ours, theirs, of, objects]) cdp.tell("Runtime.releaseObject", { objectId }, session);
  return result.objectId;
}

/** `work` gets all objects of that kind in a frame as `this`. */
async function onAll(cdp: Cdp, kind: "AudioContext" | "HTMLMediaElement", work: string, given?: unknown[]): Promise<Stopped[]> {
  const answers: Stopped[] = [];
  for (const session of [undefined, ...cdp.frames])
    for (const frame of await framesOf(cdp, session).catch(() => [])) {
      const objectId = await onAllIn(cdp, session, frame, kind, work, given).catch(() => undefined);
      if (objectId !== undefined) answers.push({ session, objectId });
    }
  return answers;
}

/** One that no script has touched is found in its document alone. */
const STOP = `function () {
  const playing = [...new Set([...this, ...document.querySelectorAll("video, audio")])].filter((one) => !one.paused);
  for (const one of playing) one.pause();
  return playing.length > 0 ? playing : undefined;
}`;
const GO_ON = `function () {
  for (const one of this) one.play().catch(() => {});
}`;

/** What sleep stops, Chromium does not start again. This pauses it before, frames included, and `goOnPlaying` starts just that. */
export const stopPlaying = (cdp: Cdp) => onAll(cdp, "HTMLMediaElement", STOP);

export async function goOnPlaying(cdp: Cdp, stopped: Stopped[]) {
  for (const { session, objectId } of stopped) {
    await cdp.send("Runtime.callFunctionOn", { objectId, functionDeclaration: GO_ON }, session).catch(() => {});
    cdp.tell("Runtime.releaseObject", { objectId }, session);
  }
}

type Told = { player?: { playerId: string; domNodeId?: number }; playerId: string; events?: { timestamp: number; value: string }[] };
export type CutOff = { session: string | undefined; node: number };
type Logged = { at: number; event: string; pipeline_state?: string };

/** Whether one that broke was playing until then. Chromium logs a pause for it afterwards even if it was paused already. */
function wasPlaying(log: Logged[]): boolean {
  const all = log.sort((a, b) => a.at - b.at);
  const broke = all.findLastIndex(({ pipeline_state }) => pipeline_state === "kStopping");
  // It was loaded again since, and has a new player.
  if (broke < 0 || all.some(({ event }) => event === "kWebMediaPlayerDestroyed")) return false;
  const before = all.slice(0, broke).map(({ event }) => event);
  // Of a long log the start is cut off, and only one that plays for long has such a log.
  const last = before.findLast((event) => event === "kPlay" || event === "kPause") ?? (before.includes("kWebMediaPlayerCreated") ? "" : "kPlay");
  return last === "kPlay";
}

/**
 * Chromium pauses one in a shadow root right after it has broken, and from then on only Chromium's log of the players
 * tells it from one that was paused before. The log is told when asked for, but only that of the page and of frames
 * with a process of their own, and with very many players not of all.
 */
export async function cutOff(cdp: Cdp): Promise<CutOff[]> {
  const found = new Map<string, { session: string | undefined; node: number | undefined; log: Logged[] }>();
  const forget = cdp.on((method, { player, playerId, events = [] }: Told, session) => {
    if (method === "Media.playerCreated" && player !== undefined) found.set(player.playerId, { session, node: player.domNodeId, log: [] });
    if (method === "Media.playerEventsAdded") found.get(playerId)?.log.push(...events.map(({ timestamp, value }) => ({ ...JSON.parse(value), at: timestamp })));
  });
  const sessions = [undefined, ...cdp.frames];
  for (const session of sessions) cdp.tell("Media.enable", {}, session);
  await new Promise((done) => setTimeout(done, LOGGED_WITHIN));
  for (const session of sessions) cdp.tell("Media.disable", {}, session);
  forget();
  return [...found.values()].flatMap(({ session, node, log }) => (node !== undefined && wasPlaying(log) ? [{ session, node }] : []));
}

const IS_LOOSE = "(one) => one.getRootNode() !== one.ownerDocument";

/** Those outside the document or in a shadow root, whose error `MENDS` does not hear. */
export async function mendPlayers(cdp: Cdp, cutOff: CutOff[]) {
  for (const { session, node } of cutOff) {
    const found = await cdp.send<{ object: Remote }>("DOM.resolveNode", { backendNodeId: node }, session).catch(() => undefined);
    if (found === undefined) continue;
    const { objectId } = found.object;
    await cdp.send("Runtime.callFunctionOn", { objectId, functionDeclaration: `function () { if ((${IS_LOOSE})(this)) (${MEND})(this, true); }` }, session).catch(() => {});
    cdp.tell("Runtime.releaseObject", { objectId }, session);
  }
  await onAll(cdp, "HTMLMediaElement", `function () { for (const one of this.filter(${IS_LOOSE})) (${MEND})(one, false); }`);
}

/** Web Audio that stood still when the sound stopped. What its page had suspended before stays so. */
const RESUME = `function (ago) {
  const stopped = performance.now() - ago;
  for (const one of this)
    if (one.state === "suspended" && Math.abs(one.getOutputTimestamp().performanceTime - stopped) < 1_000) one.resume().catch(() => {});
}`;

/** Chromium suspends all Web Audio when its sound process ends. It stood still `at` this time, by that or by sleep before it. */
export const resumeContexts = (cdp: Cdp, at: number) => onAll(cdp, "AudioContext", RESUME, [Date.now() - at]);
