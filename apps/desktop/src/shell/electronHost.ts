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
        lay(box, last);
      }
    },
    async focus(id) {
      if (id !== null) pages.get(id)?.view.focus();
      else if (document.activeElement?.localName === "webview") (document.activeElement as HTMLElement).blur();
    },
    holes: async () => {},
    async close(id) {
      pages.get(id)?.box.remove();
      pages.delete(id);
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
