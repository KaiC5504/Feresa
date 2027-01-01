import type { WebviewTag } from "electron";
import { createSignal } from "solid-js";
import type { Area, BrowserShell, Hole, LiveDrawn, LiveView, OpenedPage, PageSound, PagesElsewhere } from "../browser/shell";
import { screenRatio, zoomedTo } from "../ui/pixelRatio";
import { setPagesFocused } from "./focus";
import { freeOf } from "./freeOf";
import { carry, takeCarried } from "./carry";
import type { Host } from "./host";
import { drawBox, type PageBox } from "./pageBox";
import { type Bridge, commandsOf, createShellBrowser, createShellHost } from "./shellHost";
import "./electronHost.css";

type Shell = Pick<Bridge, "invoke" | "listen" | "onFileDrag">;

/** What the preload script gives the page. */
export const electronShell = () => (window as unknown as { feresaShell?: Shell }).feresaShell;

/** How the window has its web pages. `since` is of an update whose window before still has them, and `carried` comes from there. */
let given: { mayStay?: boolean; since?: number; carried?: string } = {};

/** Before anything of the interface is made. */
export async function askForPages() {
  const shell = electronShell();
  if (shell === undefined) return;
  given = await shell.invoke("pages_given");
  if (given.carried !== undefined) takeCarried(given.carried);
}

const WAKES_WITHIN = 1_000;
/** Out of view a page takes in no new size, so one that a phone showed is drawn for this much longer. */
const SIZES_BACK_WITHIN = 800;

type Kept = { box: HTMLElement; /** None for a page in a view of its own. */ view?: WebviewTag; ready: Promise<void> };

/** An element that has loaded nothing hears that it is attached a moment before it knows to what. */
async function numberOf(view: WebviewTag): Promise<number> {
  for (;;) {
    try {
      return view.getWebContentsId();
    } catch (error) {
      if (!view.isConnected) throw error;
      await new Promise((resolve) => setTimeout(resolve, 5));
    }
  }
}

const CAPTURE_TRIES = 5;

/** A capture that has not begun yet is lost when the page gets a new document. One that has goes on through it. */
async function capture(sourceOf: () => Promise<string>): Promise<MediaStream> {
  for (let tries = 1; ; tries++) {
    try {
      // Chromium's own way to name what is captured, which the types do not know.
      const audio = { mandatory: { chromeMediaSource: "tab", chromeMediaSourceId: await sourceOf() } } as MediaTrackConstraints;
      return await navigator.mediaDevices.getUserMedia({ audio, video: false });
    } catch (error) {
      if (tries === CAPTURE_TRIES) throw error;
    }
  }
}

/** Chromium plays nothing more in a page that slept until it has been in view. */
function showUnseen({ classList }: HTMLElement) {
  classList.add("is-waking");
  setTimeout(() => classList.remove("is-waking"), WAKES_WITHIN);
}

/** A capture ends for good with Chromium's sound process. */
const isLive = ({ srcObject }: HTMLAudioElement) => (srcObject as MediaStream).getTracks().every(({ readyState }) => readyState === "live");

/** A capture goes on without its element, and keeps the page from being heard. */
function endCopy(box: HTMLElement) {
  const copy = box.querySelector("audio");
  if (copy === null) return;
  for (const track of (copy.srcObject as MediaStream).getTracks()) track.stop();
  copy.remove();
}

/**
 * Each page is an element over the island, in the interface's own document, so menus and cards simply lie over it. A
 * pop-up that keeps its opener is a view over the interface instead: it gives way to what lies over it, and its picture
 * shows in the rest of its place.
 */
function createElectronBrowser(bridge: Bridge): BrowserShell {
  const shell = createShellBrowser(bridge);
  const pages = new Map<string, Kept>();
  let front: string | undefined;
  let last: Area | undefined;
  let holes: Hole[] = [];
  let placed: string | undefined;
  const isNative = (id: string | undefined) => id !== undefined && pages.has(id) && pages.get(id)!.view === undefined;
  const onScreens = new Set<string>(carry("pages on screens", (): string[] => [...onScreens]));
  // Those an update left as they were when it changed the interface around them.
  for (const box of document.querySelectorAll<HTMLElement>(".web-page")) {
    const { page } = box.dataset;
    if (page !== undefined) pages.set(page, { box, view: box.querySelector("webview") ?? undefined, ready: Promise.resolve() });
  }
  /** The pages a phone sees, and what the shell last heard of how they are drawn. */
  const live = new Map<string, { view: LiveView; told: string }>();
  let isSeen = true;
  for (const [id, { box }] of pages) if (box.dataset.base !== undefined) void endLive(id).catch(() => {});
  let focused: Element | null = null;
  bridge.listen<{ ask: number; page: string; how: "look" | "give" | "check" }>("feresa://browser/focus", async ({ ask, page, how }) => {
    const view = pages.get(page)?.view;
    if (how === "look") focused = document.activeElement;
    // The press may be known here a little later than the word of it.
    for (let tries = how === "give" ? 40 : 1; tries > 0 && view !== undefined && focused !== view; tries--) {
      if (document.activeElement === view) {
        view.blur();
        if (focused?.isConnected) (focused as HTMLElement).focus({ preventScroll: true });
        break;
      }
      await new Promise((resolve) => setTimeout(resolve, 5));
    }
    const holder = [...pages].find(([, kept]) => kept.view === focused)?.[0] ?? "";
    await bridge.invoke("browser_focus_told", { ask, holder: view === undefined ? null : holder });
  });

  /** Where the page in front is, for the shell. It lays out only what is in a view of its own. */
  async function tellPlace() {
    const hasBox = front !== undefined && pages.get(front)?.box.querySelector(".page-box-over") != null;
    const area = isNative(front) && !hasBox ? last : undefined;
    const place = { id: front ?? null, area, free: area && freeOf(area, holes) };
    const text = JSON.stringify(place);
    if (text === placed) return;
    placed = text;
    await bridge.invoke("browser_place", place);
  }

  bridge.listen<OpenedPage>("feresa://browser/opened", ({ id, native }) => void made(id, native));
  bridge.listen<string>("feresa://browser/closed", (id) => remove(id));
  // The captures may not have heard of their end yet. Whoever set the volumes sets them again after this.
  bridge.listen<null>("feresa://browser/sound-lost", () => {
    for (const { box } of pages.values()) endCopy(box);
  });
  bridge.listen<{ page: string; box: PageBox | null }>("feresa://browser/box", ({ page, box }) => {
    const kept = pages.get(page);
    if (kept === undefined) return;
    drawBox(kept.box, box, (answer) => void bridge.invoke("browser_box_answer", { id: box!.id, answer }));
    if (page === front) void tellPlace();
  });

  function remove(id: string) {
    const box = pages.get(id)?.box;
    if (box !== undefined) endCopy(box);
    box?.remove();
    pages.delete(id);
    live.delete(id);
    onScreens.delete(id);
    sounds.delete(id);
  }

  /** The sound asked for last, and the work that gets there, one step at a time. */
  const sounds = new Map<string, { wanted: PageSound; turn: Promise<void> }>();

  /**
   * Chromium can mute a page but not make it quieter. One that is to be quieter is muted, and a copy of its whole sound
   * plays from its box instead, where an update of the interface leaves it alone.
   */
  async function setSound(id: string) {
    // Its tab may be closed by the time its turn comes.
    if (!sounds.has(id)) return;
    await made(id);
    const box = pages.get(id)?.box;
    const wanted = sounds.get(id)?.wanted;
    if (box === undefined || wanted === undefined) return;
    const silent = wanted.muted || wanted.volume === 0;
    const tell = async ({ muted, silent }: { muted: boolean; silent: boolean }) => {
      const { slept, ...before } = await bridge.invoke<{ muted: boolean; silent: boolean; slept: boolean }>("browser_sound", { id, muted, silent });
      if (slept) showUnseen(box);
      return before;
    };
    const playing = box.querySelector("audio");
    if (silent || wanted.volume === 100) {
      endCopy(box);
      await tell({ muted: silent, silent });
      return;
    }
    if (playing !== null && isLive(playing)) {
      playing.volume = wanted.volume / 100;
      return;
    }
    endCopy(box);
    const before = await tell({ muted: true, silent });
    try {
      const copy = new Audio();
      copy.srcObject = await capture(() => bridge.invoke<string>("browser_sound_source", { id }));
      copy.volume = wanted.volume / 100;
      box.append(copy);
      if (box.isConnected) await copy.play();
      else endCopy(box);
    } catch (error) {
      endCopy(box);
      if (!box.isConnected) return;
      await tell(before);
      throw error;
    }
  }

  function sound(id: string, wanted: PageSound): Promise<void> {
    const before = sounds.get(id)?.turn ?? Promise.resolve();
    const turn = before.catch(() => {}).then(() => setSound(id));
    sounds.set(id, { wanted, turn });
    return turn;
  }

  function made(id: string, native?: true): Promise<void> {
    const kept = pages.get(id);
    if (kept !== undefined) return kept.ready;
    const box = document.createElement("div");
    box.className = "web-page";
    box.dataset.page = id;
    if (native) {
      pages.set(id, { box, ready: Promise.resolve() });
      lay(box, last);
      document.body.append(box);
      return Promise.resolve();
    }
    const view = document.createElement("webview");
    view.setAttribute("partition", "persist:pages");
    view.setAttribute("allowpopups", "");
    // By its own `window.close()`.
    view.addEventListener("close", () => void bridge.invoke("browser_closes", { id }));
    /** One that comes back loads nothing of its own first, so it is there once it has its process. */
    const attached = (carries: boolean) =>
      new Promise<void>((resolve) => {
        const isThere = carries ? "did-attach" : "dom-ready";
        const there = () => {
          view.removeEventListener(isThere, there);
          resolve();
        };
        view.addEventListener(isThere, there);
        view.src = carries ? "about:blank#empty" : "about:blank";
        box.append(view);
      });
    const ready = bridge.invoke<boolean>("browser_carries", { id })
      .then(attached)
      .then(() => numberOf(view))
      .then((contents) => bridge.invoke<void>("browser_attach", { id, contents }));
    pages.set(id, { box, view, ready });
    lay(box, last ?? { x: 0, y: 0, width: innerWidth, height: innerHeight, radius: 0 });
    document.body.append(box);
    return ready;
  }

  /** One that a phone sees takes its place in the interface once that is over. */
  function lay(box: HTMLElement, area: Area | undefined) {
    if (area === undefined) return;
    const isLive = box.dataset.base !== undefined;
    const { style } = isLive ? document.createElement("div") : box;
    style.left = `${area.x}px`;
    style.top = `${area.y}px`;
    style.width = `${area.width}px`;
    style.height = `${area.height}px`;
    style.borderRadius = area.screen ? `${area.radius}px` : `0 0 ${area.joined ? 0 : area.radius}px ${area.radius}px`;
    if (isLive) box.dataset.base = style.cssText;
  }

  /**
   * A phone's page is laid out as many real pixels large as its picture has, however small it shows: Chromium draws a
   * page no larger than its element. In view it fills the phone's shape in its tab. Out of view it is as large as the
   * window lets Chromium draw it, which is nearly a third more than what fits.
   */
  async function layLive(id: string) {
    const kept = pages.get(id);
    const one = live.get(id);
    if (kept === undefined || one === undefined) return;
    const { style } = kept.box;
    const scale = one.view.scale / devicePixelRatio;
    const [width, height] = [one.view.width * scale, one.view.height * scale];
    const area = id === front && isSeen ? last : undefined;
    const shrinks = area === undefined
      ? Math.min(1, (1.25 * innerWidth) / width, (1.25 * innerHeight) / height)
      : Math.min(area.width / width, area.height / height);
    style.left = `${area?.x ?? 0}px`;
    style.top = `${area?.y ?? 0}px`;
    style.width = `${width}px`;
    style.height = `${height}px`;
    style.borderRadius = `${(area?.radius ?? 0) / shrinks}px`;
    style.transform = `scale(${shrinks})`;
    // The shell counts in the window's pixels, which its zoom leaves as they are.
    const drawn: LiveDrawn = { scale: one.view.scale / screenRatio(), shrinks };
    const told = JSON.stringify(drawn);
    if (told === one.told) return;
    one.told = told;
    await bridge.invoke("browser_live_view", { id, view: one.view, drawn });
  }
  const layAllLive = () => {
    for (const id of live.keys()) void layLive(id).catch(() => {});
  };
  window.addEventListener("resize", layAllLive);
  void bridge.invoke<boolean>("window_is_seen").then((seen) => {
    isSeen = seen;
  }, () => {});
  bridge.listen<boolean>("seen", (seen) => {
    isSeen = seen;
    layAllLive();
  });

  function endLive(id: string) {
    live.delete(id);
    const box = pages.get(id)?.box;
    if (box?.dataset.base !== undefined) {
      box.style.cssText = box.dataset.base;
      delete box.dataset.base;
      setTimeout(() => live.has(id) || box.classList.remove("is-afar"), SIZES_BACK_WITHIN);
    }
    return shell.live(id, null);
  }

  return {
    ...shell,
    engine: "Chromium",
    get inDocument() {
      return isNative(front) ? undefined : (true as const);
    },
    async open(id, address, scroll) {
      await made(id);
      await shell.open(id, address, scroll);
    },
    async go(id, typed) {
      await made(id);
      await shell.go(id, typed);
    },
    async place(id, area) {
      last = area ?? last;
      front = id ?? undefined;
      for (const [of, { box }] of pages) {
        box.classList.toggle("is-front", of === front);
        // One on a phone's screen keeps the size it is drawn in.
        if (of === front || !onScreens.has(of)) lay(box, last);
      }
      layAllLive();
      await tellPlace();
      if (id !== null && area?.screen) {
        const { x, y, width, height } = area;
        await bridge.invoke("browser_area", { id, area: { x, y, width, height } });
      } else if (onScreens.size > 0) await bridge.invoke("browser_area", { id: null });
    },
    sound,
    async focus(id) {
      await bridge.invoke("browser_focus", { id: isNative(id ?? undefined) ? id : null });
      if (id !== null) pages.get(id)?.view?.focus();
      else if (document.activeElement?.localName === "webview") (document.activeElement as HTMLElement).blur();
    },
    async holes(next) {
      holes = next;
      const native = isNative(front) ? front : undefined;
      const box = native === undefined ? undefined : pages.get(native)?.box;
      if (box !== undefined && next.length > 0 && box.style.backgroundImage === "") {
        const picture = await shell.still(native!).catch(() => undefined);
        if (picture !== undefined && holes.length > 0) box.style.backgroundImage = `url("${picture}")`;
      }
      await tellPlace();
      if (holes.length === 0 && box !== undefined) box.style.backgroundImage = "";
    },
    screen(id, screen) {
      if (screen === null) onScreens.delete(id);
      else onScreens.add(id);
      return shell.screen(id, screen);
    },
    async close(id) {
      remove(id);
      await shell.close(id);
    },
    async live(id, view) {
      if (view === null) return endLive(id);
      const box = pages.get(id)?.box;
      if (box === undefined) throw new Error("This page is closed.");
      if (isNative(id)) return shell.live(id, view);
      box.dataset.base ??= box.style.cssText;
      box.classList.add("is-afar");
      live.set(id, { view, told: "" });
      await layLive(id);
    },
    use(id, task) {
      pages.get(id)?.box.classList.add("is-live");
      if (isNative(id)) void bridge.invoke("browser_live", { id, live: true });
      return shell.use(id, task);
    },
    rest(id) {
      pages.get(id)?.box.classList.remove("is-live");
      if (isNative(id)) void bridge.invoke("browser_live", { id, live: false });
      return shell.rest(id);
    },
  };
}

/** The pages are in the window from before an update. It lies over this one, so what shows over a page needs a hole there. */
function createBrowserElsewhere(bridge: Bridge): BrowserShell {
  const command = commandsOf(bridge);
  const shell = createShellBrowser(bridge);
  const far = Object.keys(shell).filter((name) => !name.startsWith("on") && name !== "engine");
  let front: string | null = null;
  let last: Area | undefined;
  let holes: Hole[] = [];
  const show = () => command<void>("pages_show", { id: front, area: last, holes });
  return {
    ...shell,
    ...Object.fromEntries(far.map((method) => [method, (...args: unknown[]) => command("pages_call", { method, args })])),
    engine: "Chromium",
    place(id, area) {
      front = id;
      last = area ?? last;
      return show();
    },
    holes(next) {
      holes = next;
      return show();
    },
    focus: (id) => command("pages_focus", { id }),
  };
}

function createBrowser(bridge: Bridge): BrowserShell {
  let now = given.since === undefined ? createElectronBrowser(bridge) : createBrowserElsewhere(bridge);
  let isElsewhere = given.since !== undefined;
  const heard = new Set<() => void>();
  bridge.listen<boolean>("feresa://pages/focused", setPagesFocused);
  bridge.listen<null>("feresa://pages/home", () => {
    if (!isElsewhere) return;
    isElsewhere = false;
    given.mayStay = true;
    setPagesFocused(false);
    now = createElectronBrowser(bridge);
    for (const handler of heard) handler();
  });
  const elsewhere: PagesElsewhere = {
    are: () => isElsewhere,
    mayStay: () => !isElsewhere && given.mayStay === true,
    since: given.since ?? 0,
    comeHome: () => commandsOf(bridge)("pages_come_home"),
    onHome(handler) {
      heard.add(handler);
      return () => void heard.delete(handler);
    },
  };
  // Whoever has it keeps it for good, while the pages move.
  return new Proxy({} as BrowserShell, {
    get: (_target, name) => (name === "elsewhere" ? elsewhere : (Reflect.get(now, name) as unknown)),
  });
}

/** In the window from before an update, which goes on for its pages alone: does what the new window asks of them. */
export function hostPages() {
  const { invoke, listen, onFileDrag } = electronShell()!;
  const nothing = () => {};
  const browser = createElectronBrowser({
    invoke,
    listen,
    onFileDrag,
    window: { minimize: nothing, toggleMaximize: nothing, close: nothing, isMaximized: () => false },
  });
  const zoomWindow = (factor: number) => {
    zoomedTo(factor);
    return invoke("window_zoom", { factor });
  };
  const all = { ...browser, zoomWindow };
  return async (method: string, args: unknown[]) => {
    const work = Reflect.get(all, method) as unknown;
    if (typeof work !== "function") throw new Error(`The window from before the update has no ${method}.`);
    return (work as (...all: unknown[]) => unknown)(...args);
  };
}

export function createElectronHost({ invoke, listen: hear, onFileDrag }: Shell): Host {
  const ends: (() => void)[] = [];
  const listen: Shell["listen"] = (event, handler) => {
    const end = hear(event, handler);
    ends.push(end);
    return end;
  };
  const [isMaximized, setMaximized] = createSignal(false);
  void invoke<boolean>("window_is_maximized").then(setMaximized);
  listen<boolean>("window", setMaximized);
  const bridge: Bridge = {
    invoke,
    listen,
    window: {
      minimize: () => void invoke("window_minimize"),
      toggleMaximize: () => void invoke("window_toggle_maximize"),
      close: () => void invoke("window_close"),
      isMaximized,
    },
    onFileDrag,
  };
  return {
    ...createShellHost(bridge),
    browser: createBrowser(bridge),
    close: () => ends.forEach((end) => end()),
  };
}
