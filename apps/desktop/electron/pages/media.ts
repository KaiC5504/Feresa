import type { Cdp } from "../cdp";
import { framesOf, inFrames, MEND, ourWorld } from "./watch";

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

type Remote = { objectId: string };
type Logged = { at: number; event: string; pipeline_state?: string };
type Player = { session: string | undefined; node: number; broke: boolean; played: boolean };
type Told = { player?: { playerId: string; domNodeId?: number }; playerId: string; events?: { timestamp: number; value: string }[] };

/** Chromium itself pauses some of those that break, right after it has stopped them. */
function wasPlaying(log: Logged[]): boolean {
  const all = log.sort((a, b) => a.at - b.at);
  const end = all.findLastIndex(({ pipeline_state }) => pipeline_state === "kStopping");
  return all.slice(0, end < 0 ? undefined : end).findLast(({ event }) => event === "kPlay" || event === "kPause")?.event === "kPlay";
}

/**
 * Every video and sound of the page with what became of it, also those outside any document or in a shadow root.
 * Chromium keeps this log anyway and tells all of it when asked, so nothing has to listen while a page plays.
 */
async function playersOf(cdp: Cdp): Promise<Player[]> {
  const found = new Map<string, { session: string | undefined; node: number | undefined; broke: boolean; log: Logged[] }>();
  const forget = cdp.on((method, { player, playerId, events = [] }: Told, session) => {
    if (method === "Media.playerCreated" && player !== undefined) found.set(player.playerId, { session, node: player.domNodeId, broke: false, log: [] });
    const one = found.get(playerId);
    if (one === undefined) return;
    if (method === "Media.playerErrorsRaised") one.broke = true;
    if (method === "Media.playerEventsAdded") one.log.push(...events.map(({ timestamp, value }) => ({ ...JSON.parse(value), at: timestamp })));
  });
  await Promise.all(
    [undefined, ...cdp.frames].map(async (session) => {
      await cdp.send("Media.enable", {}, session).catch(() => {});
      cdp.tell("Media.disable", {}, session);
    }),
  );
  forget();
  return [...found.values()].flatMap(({ session, node, broke, log }) =>
    // One loaded again has a new player and still the log of the old one.
    node === undefined || log.some(({ event }) => event === "kWebMediaPlayerDestroyed") ? [] : [{ session, node, broke, played: wasPlaying(log) }],
  );
}

/** Runs `work` in our world on each of them that no script finds in its document. */
async function onLoose(cdp: Cdp, players: Player[], work: string) {
  const functionDeclaration = `function (played) { if (this.getRootNode() !== document) (${work})(this, played); }`;
  for (const { session, node, played } of players)
    for (const frame of await framesOf(cdp, session).catch(() => [])) {
      const executionContextId = await ourWorld(cdp, session, frame).catch(() => undefined);
      if (executionContextId === undefined) continue;
      // Only in the frame it belongs to.
      const found = await cdp.send<{ object: Remote }>("DOM.resolveNode", { backendNodeId: node, executionContextId }, session).catch(() => undefined);
      if (found === undefined) continue;
      const { objectId } = found.object;
      await cdp.send("Runtime.callFunctionOn", { objectId, functionDeclaration, arguments: [{ value: played }] }, session).catch(() => {});
      cdp.tell("Runtime.releaseObject", { objectId }, session);
      break;
    }
}

/** What sleep stops, Chromium does not start again. This pauses it before, frames included, and `goOnPlaying` starts just that. */
export async function stopPlaying(cdp: Cdp) {
  await inAll(cdp, STOP);
  await onLoose(cdp, await playersOf(cdp), `(one) => { if (!one.paused) (globalThis.feresaStopped ??= []).push(one), one.pause(); }`);
}
export const goOnPlaying = (cdp: Cdp) => inAll(cdp, GO_ON);

/** Web Audio that stood still when the sound stopped. What its page had suspended before stays so. */
const RESUME = `function (ago) {
  const stopped = performance.now() - ago;
  for (const one of this)
    if (one.state === "suspended" && Math.abs(one.getOutputTimestamp().performanceTime - stopped) < 1_000) one.resume().catch(() => {});
}`;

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

/** Those that broke with Chromium's sound process, and whose error `MENDS` did not hear. */
export const mendPlayers = async (cdp: Cdp) => onLoose(cdp, (await playersOf(cdp)).filter(({ broke }) => broke), MEND);

/** Chromium suspends all Web Audio when its sound process ends. It stood still `at` this time, by that or by sleep before it. */
export async function resumeContexts(cdp: Cdp, at: number) {
  for (const session of [undefined, ...cdp.frames])
    for (const frame of await framesOf(cdp, session).catch(() => [])) await resumeIn(cdp, session, frame, at).catch(() => {});
}
