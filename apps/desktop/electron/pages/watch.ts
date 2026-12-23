import type { Cdp } from "../cdp";
import { rust } from "./native";

export type Watched = {
  typed: boolean;
  playing: boolean;
  /** How far down the page itself is, not a frame in it. */
  scroll: number;
  /** It did something of its own on the last key. */
  took: boolean;
};

const WORLD = "feresa";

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

/** Listens in every document from its start, of the page or of one frame by its session. */
export function listen(cdp: Cdp, session?: string) {
  const look = rust.watchScript();
  cdp.tell("Page.enable", {}, session);
  cdp.tell("Page.addScriptToEvaluateOnNewDocument", { source: look, worldName: WORLD }, session);
  cdp.tell("Page.addScriptToEvaluateOnNewDocument", { source: SIDE_BUTTONS, worldName: WORLD }, session);
  cdp.tell("Page.addScriptToEvaluateOnNewDocument", { source: UNDECIDED }, session);
  // The document that is there already may have started before this.
  void inFrames(cdp, session, `${SIDE_BUTTONS};${look}`).catch(() => {});
}

/** Nothing when the page itself did not answer. */
export async function look(cdp: Cdp): Promise<Watched | undefined> {
  const script = rust.watchScript();
  const [page, ...others] = await Promise.all([undefined, ...cdp.frames].map((session) => inFrames(cdp, session, script).catch(() => [])));
  const own = page?.[0];
  if (own === undefined) return undefined;
  const all = [...page!, ...others.flat()].filter((one) => one !== undefined);
  const any = (of: "typed" | "playing" | "took") => all.some((one) => one[of]);
  return { typed: any("typed"), playing: any("playing"), took: any("took"), scroll: own.scroll };
}

type Branch = { frame: { id: string }; childFrames?: Branch[] };

/** The value in every frame of one process, the top one's first. */
async function inFrames(cdp: Cdp, session: string | undefined, script: string): Promise<(Watched | undefined)[]> {
  const { frameTree } = await cdp.send<{ frameTree: Branch }>("Page.getFrameTree", {}, session);
  const ids = (branch: Branch): string[] => [branch.frame.id, ...(branch.childFrames ?? []).flatMap(ids)];
  return Promise.all(ids(frameTree).map((frame) => runIn<Watched>(cdp, session, frame, script).catch(() => undefined)));
}

async function runIn<T>(cdp: Cdp, session: string | undefined, frameId: string, expression: string): Promise<T | undefined> {
  // Answers with the same world each time.
  const { executionContextId } = await cdp.send<{ executionContextId: number }>("Page.createIsolatedWorld", { frameId, worldName: WORLD }, session);
  const { result } = await cdp.send<{ result?: { value?: T } }>("Runtime.evaluate", { expression, contextId: executionContextId, returnByValue: true }, session);
  return result?.value;
}

/** Scrolls a page to where it was. One that is still growing gets a little time, unless the owner scrolls it meanwhile. */
export async function scrollTo(cdp: Cdp, down: number) {
  const { frameTree } = await cdp.send<{ frameTree: Branch }>("Page.getFrameTree");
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
  await runIn(cdp, undefined, frameTree.frame.id, script);
}
