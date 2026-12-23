import type { WebviewTag } from "electron";
import { createSignal } from "solid-js";
import type { Area, BrowserShell, Hole, OpenedPage } from "../browser/shell";
import { freeOf } from "./freeOf";
import type { Host } from "./host";
import { drawBox, type PageBox } from "./pageBox";
import { type Bridge, createShellBrowser, createShellHost } from "./shellHost";
import "./electronHost.css";

type Shell = Pick<Bridge, "invoke" | "listen">;

/** What the preload script gives the page. */
export const electronShell = () => (window as unknown as { feresaShell?: Shell }).feresaShell;

type Kept = { box: HTMLElement; /** None for a page in a view of its own. */ view?: WebviewTag; ready: Promise<void> };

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

  bridge.listen<OpenedPage & { native?: true }>("feresa://browser/opened", ({ id, native }) => void made(id, native));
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
  }

  function made(id: string, native?: true): Promise<void> {
    const kept = pages.get(id);
    if (kept !== undefined) return kept.ready;
    const box = document.createElement("div");
    box.className = "web-page";
    if (native) {
      pages.set(id, { box, ready: Promise.resolve() });
      lay(box, last);
      document.body.append(box);
      return Promise.resolve();
    }
    const view = document.createElement("webview");
    view.setAttribute("partition", "persist:pages");
    view.setAttribute("allowpopups", "");
    view.src = "about:blank";
    // By its own `window.close()`.
    view.addEventListener("close", () => void bridge.invoke("browser_closes", { id }));
    box.append(view);
    const ready = new Promise<void>((resolve) => {
      const drawn = () => {
        view.removeEventListener("dom-ready", drawn);
        resolve();
      };
      view.addEventListener("dom-ready", drawn);
    }).then(() => bridge.invoke<void>("browser_attach", { id, contents: view.getWebContentsId() }));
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
        lay(box, last);
      }
      await tellPlace();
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

export function createElectronHost({ invoke, listen }: Shell): Host {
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
    onFileDrag: () => () => {},
  };
  return { ...createShellHost(bridge), browser: createElectronBrowser(bridge) };
}
