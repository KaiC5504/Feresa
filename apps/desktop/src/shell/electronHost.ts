import type { WebviewTag } from "electron";
import { createSignal } from "solid-js";
import type { Area, BrowserShell, Hole, OpenedPage } from "../browser/shell";
import { freeOf } from "./freeOf";
import { carry } from "./carry";
import type { Host } from "./host";
import { drawBox, type PageBox } from "./pageBox";
import { type Bridge, createShellBrowser, createShellHost } from "./shellHost";
import "./electronHost.css";

type Shell = Pick<Bridge, "invoke" | "listen" | "onFileDrag">;

/** What the preload script gives the page. */
export const electronShell = () => (window as unknown as { feresaShell?: Shell }).feresaShell;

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
  bridge.listen<{ page: string; box: PageBox | null }>("feresa://browser/box", ({ page, box }) => {
    const kept = pages.get(page);
    if (kept === undefined) return;
    drawBox(kept.box, box, (answer) => void bridge.invoke("browser_box_answer", { id: box!.id, answer }));
    if (page === front) void tellPlace();
  });

  function remove(id: string) {
    pages.get(id)?.box.remove();
    pages.delete(id);
    onScreens.delete(id);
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

  function lay({ style }: HTMLElement, area: Area | undefined) {
    if (area === undefined) return;
    style.left = `${area.x}px`;
    style.top = `${area.y}px`;
    style.width = `${area.width}px`;
    style.height = `${area.height}px`;
    style.borderRadius = area.screen ? `${area.radius}px` : `0 0 ${area.joined ? 0 : area.radius}px ${area.radius}px`;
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
      await tellPlace();
      if (id !== null && area?.screen) {
        const { x, y, width, height } = area;
        await bridge.invoke("browser_area", { id, area: { x, y, width, height } });
      } else if (onScreens.size > 0) await bridge.invoke("browser_area", { id: null });
    },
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
    browser: createElectronBrowser(bridge),
    close: () => ends.forEach((end) => end()),
  };
}
