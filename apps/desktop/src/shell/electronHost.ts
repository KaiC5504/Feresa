import type { WebviewTag } from "electron";
import { createSignal } from "solid-js";
import type { Area, BrowserShell } from "../browser/shell";
import type { Host } from "./host";
import { type Bridge, createShellBrowser, createShellHost } from "./shellHost";
import "./electronHost.css";

type Shell = Pick<Bridge, "invoke" | "listen" | "onFileDrag">;

/** What the preload script gives the page. */
export const electronShell = () => (window as unknown as { feresaShell?: Shell }).feresaShell;

type Kept = { box: HTMLElement; view: WebviewTag; ready: Promise<void> };

/** Each page is an element over the island, in the interface's own document, so menus and cards simply lie over it. */
function createElectronBrowser(bridge: Bridge): BrowserShell {
  const shell = createShellBrowser(bridge);
  const pages = new Map<string, Kept>();
  let front: string | undefined;
  let last: Area | undefined;
  const onScreens = new Set<string>();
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

  function made(id: string): Promise<void> {
    const kept = pages.get(id);
    if (kept !== undefined) return kept.ready;
    const box = document.createElement("div");
    box.className = "web-page";
    const view = document.createElement("webview");
    view.setAttribute("partition", "persist:pages");
    view.setAttribute("allowpopups", "");
    view.src = "about:blank";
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
    engine: "Chromium",
    inDocument: true,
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
      if (id !== null && area?.screen) {
        const { x, y, width, height } = area;
        await bridge.invoke("browser_area", { id, area: { x, y, width, height } });
      } else if (onScreens.size > 0) await bridge.invoke("browser_area", { id: null });
    },
    async focus(id) {
      if (id !== null) pages.get(id)?.view.focus();
      else if (document.activeElement?.localName === "webview") (document.activeElement as HTMLElement).blur();
    },
    holes: async () => {},
    screen(id, screen) {
      if (screen === null) onScreens.delete(id);
      else onScreens.add(id);
      return shell.screen(id, screen);
    },
    async close(id) {
      pages.get(id)?.box.remove();
      pages.delete(id);
      onScreens.delete(id);
      await shell.close(id);
    },
    use(id, task) {
      pages.get(id)?.box.classList.add("is-live");
      return shell.use(id, task);
    },
    rest(id) {
      pages.get(id)?.box.classList.remove("is-live");
      return shell.rest(id);
    },
  };
}

export function createElectronHost({ invoke, listen, onFileDrag }: Shell): Host {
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
  return { ...createShellHost(bridge), browser: createElectronBrowser(bridge) };
}
