import type { Cdp } from "../cdp";
import { MARK } from "./mark";
import { rust } from "./native";
import { HEARS_FILES, PICKERS } from "./pickers";

export type Watched = {
  typed: boolean;
  /** Some of it cannot be handed to another window. */
  stuck: boolean;
  playing: boolean;
  /** How far down the page itself is, not a frame in it. */
  scroll: number;
  /** It did something of its own on the last key. */
  took: boolean;
};

export const WORLD = "feresa";

/**
 * Electron says "denied" of whatever the owner has not decided yet, and a site that reads that never asks. One he
 * did deny is refused when it asks.
 */
const UNDECIDED = `(() => {
  const asked = new Set(["camera", "microphone", "video_capture", "audio_capture", "geolocation", "notifications", "clipboard-read", "clipboard_read"]);
  const over = (of, name, become) => {
    const own = of && Object.getOwnPropertyDescriptor(of, name);
    if (own?.get) Object.defineProperty(of, name, { ...own, get() { return become(this, own.get.call(this)); } });
  };
  over(globalThis.PermissionStatus?.prototype, "state", (status, state) => (state === "denied" && asked.has(status.name) ? "prompt" : state));
  over(globalThis.Notification, "permission", (_, state) => (state === "denied" ? "default" : state));
})()`;

/** The mouse's back and forward buttons, which Electron leaves to the page. One that uses them itself keeps them. */
const SIDE_BUTTONS = `(() => {
  if (globalThis.feresaSide) return;
  globalThis.feresaSide = true;
  addEventListener("mouseup", (event) => {
    const way = { 3: -1, 4: 1 }[event.button];
    if (way !== undefined && event.isTrusted) setTimeout(() => event.defaultPrevented || history.go(way));
  }, true);
})()`;

const PRINTS = `feresa-prints-${MARK}`;

/**
 * Says when the page stands still for the print dialog, which only the page itself hears of. A question is the one word
 * that gets out before it does; it is answered at once and never shown.
 */
const PRINTING = `(() => {
  if (globalThis.feresaPrinting) return;
  globalThis.feresaPrinting = true;
  for (const name of ["beforeprint", "afterprint"])
    addEventListener(name, (event) => event.isTrusted && prompt("${PRINTS}", name === "beforeprint" ? "1" : ""), true);
})()`;

/**
 * Electron takes `prompt` away in the page's own world and leaves Chromium's in ours, which stops the page until it is
 * answered and knows when a frame may not ask. Whoever sends these events by hand asks a question and gets its answer.
 */
const ASK = "feresa-ask";
const ANSWER = "feresa-answer";
const ANSWERS = `(() => {
  if (globalThis.feresaAnswers) return;
  globalThis.feresaAnswers = true;
  addEventListener("${ASK}", ({ detail }) => {
    const [text, value] = JSON.parse(detail);
    dispatchEvent(new CustomEvent("${ANSWER}", { detail: prompt(text, value) }));
  });
})()`;
const PROMPT = `(() => {
  const { CustomEvent, JSON, String } = globalThis;
  const [listen, forget, send] = [addEventListener, removeEventListener, dispatchEvent].map((own) => own.bind(globalThis));
  const { value: own, ...as } = Object.getOwnPropertyDescriptor(globalThis, "prompt") ?? {};
  if (own === undefined) return;
  const { prompt } = {
    prompt(message = "", value = "") {
      let answer = null;
      const hear = (event) => (answer = event.detail);
      const asked = JSON.stringify([String(message), String(value)]);
      listen("${ANSWER}", hear);
      send(new CustomEvent("${ASK}", { detail: asked }));
      forget("${ANSWER}", hear);
      return answer;
    },
  };
  Object.defineProperty(globalThis, "prompt", { ...as, value: prompt });
})()`;

/** One that breaks again within this time is left, as nothing here can play sound. */
export const MENDS_AGAIN = 10_000;
/**
 * A video or a sound breaks when Chromium's sound process ends, and only one loaded again can be played. What streams
 * into a `blob:` is the site's own to load.
 */
export const MEND = `(one, played) => {
  if (!/AUDIO_RENDERER_ERROR/.test(one.error?.message) || !/^(https?|file|data):/.test(one.currentSrc)) return false;
  const { currentTime, playbackRate } = one;
  const goesOn = played || !one.paused;
  one.load();
  Object.assign(one, { currentTime, playbackRate });
  if (goesOn) one.play().catch(() => {});
  // Loaded again, an autoplaying one would start.
  else one.pause();
  return true;
}`;

/** Hears only of those in the document itself; `mendPlayers` finds the others. */
const MENDS = `(() => {
  if (globalThis.feresaMends) return;
  const mended = globalThis.feresaMends = new WeakMap();
  addEventListener("error", ({ target: one }) => {
    if (!(one instanceof HTMLMediaElement) || !/AUDIO_RENDERER_ERROR/.test(one.error?.message) || performance.now() - mended.get(one) < ${MENDS_AGAIN}) return;
    // Chromium pauses one that was playing, right after this.
    let played = false;
    one.addEventListener("pause", () => (played = true), { once: true });
    setTimeout(() => {
      if ((${MEND})(one, played)) mended.set(one, performance.now());
    }, 1_000);
  }, true);
})()`;

/** Listens in every document from its start, of the page or of one frame by its session. */
export function listen(cdp: Cdp, session?: string) {
  const look = rust.watchScript();
  cdp.tell("Page.enable", {}, session);
  cdp.tell("Page.addScriptToEvaluateOnNewDocument", { source: look, worldName: WORLD }, session);
  cdp.tell("Page.addScriptToEvaluateOnNewDocument", { source: `${SIDE_BUTTONS};${PRINTING};${ANSWERS};${MENDS};${HEARS_FILES}`, worldName: WORLD }, session);
  cdp.tell("Page.addScriptToEvaluateOnNewDocument", { source: `${UNDECIDED};${PROMPT};${PICKERS}` }, session);
  // The document that is there already may have started before this.
  void inFrames(cdp, session, `${SIDE_BUTTONS};${PRINTING};${ANSWERS};${MENDS};${HEARS_FILES};${look}`).catch(() => {});
}

/** Whether a question is Feresa's own word that the page begins to print, or has printed. */
export const isOfPrinting = (question: string) => question === PRINTS;

/** Nothing when the page itself did not answer. */
export async function look(cdp: Cdp): Promise<Watched | undefined> {
  const script = rust.watchScript();
  const [page, ...others] = await Promise.all([undefined, ...cdp.frames].map((session) => inFrames(cdp, session, script).catch(() => [])));
  const own = page?.[0];
  if (own === undefined) return undefined;
  const all = [...page!, ...others.flat()].filter((one) => one !== undefined);
  const any = (of: "typed" | "stuck" | "playing" | "took") => all.some((one) => one[of]);
  return { typed: any("typed"), stuck: any("stuck"), playing: any("playing"), took: any("took"), scroll: own.scroll };
}

type Branch = { frame: { id: string }; childFrames?: Branch[] };

/** The frames of one process, the top one first. */
export async function framesOf(cdp: Cdp, session: string | undefined): Promise<string[]> {
  const { frameTree } = await cdp.send<{ frameTree: Branch }>("Page.getFrameTree", {}, session);
  const ids = (branch: Branch): string[] => [branch.frame.id, ...(branch.childFrames ?? []).flatMap(ids)];
  return ids(frameTree);
}

/** The value in every frame of one process, the top one's first. */
export async function inFrames(cdp: Cdp, session: string | undefined, script: string): Promise<(Watched | undefined)[]> {
  return Promise.all((await framesOf(cdp, session)).map((frame) => runIn<Watched>(cdp, session, frame, script).catch(() => undefined)));
}

/** Answers with the same world each time. */
export async function ourWorld(cdp: Cdp, session: string | undefined, frameId: string): Promise<number> {
  const { executionContextId } = await cdp.send<{ executionContextId: number }>("Page.createIsolatedWorld", { frameId, worldName: WORLD }, session);
  return executionContextId;
}

export async function runIn<T>(cdp: Cdp, session: string | undefined, frameId: string, expression: string): Promise<T | undefined> {
  const contextId = await ourWorld(cdp, session, frameId);
  const { result } = await cdp.send<{ result?: { value?: T } }>("Runtime.evaluate", { expression, contextId, returnByValue: true, awaitPromise: true }, session);
  return result?.value;
}

/** The value in the page itself, not in a frame of it. */
export async function inPage<T>(cdp: Cdp, script: string): Promise<T | undefined> {
  const { frameTree } = await cdp.send<{ frameTree: Branch }>("Page.getFrameTree");
  return runIn<T>(cdp, undefined, frameTree.frame.id, script);
}

/** Scrolls a page to where it was. One that is still growing gets a little time, unless the owner scrolls it meanwhile. */
export async function scrollTo(cdp: Cdp, down: number) {
  const script = `((down, tries) => {
    let last = scrollY;
    const go = () => {
      if (scrollY !== last) return;
      scrollTo({ top: down, behavior: "instant" });
      last = scrollY;
      if (Math.abs(last - down) > 1 && --tries > 0) setTimeout(go, 100);
    };
    go();
  })(${down}, 30)`;
  await inPage(cdp, script);
}
