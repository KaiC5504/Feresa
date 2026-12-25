import { batch, createEffect, createRoot, createSignal, getOwner, on, onCleanup, untrack } from "solid-js";
import { carry } from "../shell/carry";
import type { AppState } from "../state/app";
import type { Pages } from "./pages";
import type { BrowserShell, Screen, ToolLevel } from "./shell";
import { isLocal, siteOf } from "./site";
import { type Ask, createConsole } from "./tools/console";
import { createElements, HIGHLIGHT } from "./tools/elements";
import { createNetwork } from "./tools/network";

export type ToolTab = "elements" | "console" | "network";
export type Side = "right" | "bottom";
export type Device = "phone" | "tablet";

const DEVICES: Record<Device, Screen> = {
  phone: { width: 390, height: 844, density: 3 },
  tablet: { width: 820, height: 1180, density: 2 },
};
const SIDE_KEY = "feresa.tools.side";
/** The browser tells what it kept at once; this is ample for it to arrive. */
const KEPT_MS = 400;

/** Who gets the element the owner picks. */
type Picked = (backendNodeId: number) => void;

function createPageTools(shell: BrowserShell, id: string) {
  let listening: Promise<unknown> = Promise.resolve();
  const ask: Ask = async (method, params) => {
    await listening;
    return shell.tool(id, method, params) as Promise<never>;
  };
  const [open, setOpen] = createSignal(false);
  const [tab, setTab] = createSignal<ToolTab>("elements");
  /** The site whose errors or element the owner asked for here, which is listened to from then on. */
  const [heeded, setHeeded] = createSignal<string>();
  const [device, setDevice] = createSignal<Device>();
  const [turned, setTurned] = createSignal(false);
  const [picking, setPicking] = createSignal<Picked>();
  const elements = createElements(ask);
  return {
    ask,
    /** What is asked next waits for this, or the browser would not know the page's nodes yet. */
    listen(level: ToolLevel) {
      listening = shell.tools(id, level).catch(() => {});
      if (level === "all") elements.retry();
    },
    open,
    setOpen,
    tab,
    setTab,
    heeded,
    setHeeded,
    device,
    setDevice,
    turned,
    setTurned,
    picking,
    setPicking,
    level: "off" as ToolLevel,
    console: createConsole(ask),
    network: createNetwork(ask),
    elements,
  };
}

export type PageTools = ReturnType<typeof createPageTools>;

/** How the tools of a page stand, for the interface after this one. */
type Kept = { open: boolean; tab: ToolTab; heeded?: string; device?: Device; turned: boolean };

/** The developer tools beside each page, the screen it shows as, and picking something on it. Call inside a reactive root. */
export function createTools(shell: BrowserShell, state: AppState, pages: Pages) {
  const all = new Map<string, { tools: PageTools; end(): void }>();
  const owner = getOwner();
  const [side, setSide] = createSignal<Side>(localStorage.getItem(SIDE_KEY) === "bottom" ? "bottom" : "right");

  const kept = carry("page tools", (): Record<string, Kept> =>
    Object.fromEntries(
      [...all].map(([id, { tools }]) => [
        id,
        { open: tools.open(), tab: tools.tab(), heeded: tools.heeded(), device: tools.device(), turned: tools.turned() },
      ]),
    ),
  );
  for (const [id, { open, tab, heeded, device, turned }] of Object.entries(kept ?? {})) {
    const tools = of(id);
    tools.setOpen(open);
    tools.setTab(tab);
    tools.setHeeded(heeded);
    tools.setDevice(device);
    tools.setTurned(turned);
    // Listened to anew, a page tells all it kept once more.
    void shell.tools(id, "off").catch(() => {});
  }

  function of(id: string): PageTools {
    let found = all.get(id);
    if (found === undefined) {
      found = createRoot((end) => ({ tools: createPageTools(shell, id), end }), owner);
      all.set(id, found);
    }
    return found.tools;
  }

  function listen(id: string, level: ToolLevel) {
    const tools = of(id);
    if (tools.level === level) return;
    tools.level = level;
    tools.listen(level);
  }
  /** Errors are counted on the owner's own pages alone: another site can notice who listens. */
  function levelOf(id: string, url: string): ToolLevel {
    const tools = of(id);
    if (tools.open()) return "all";
    return isLocal(url) || (tools.heeded() !== undefined && tools.heeded() === siteOf(url)) ? "errors" : "off";
  }

  createEffect(() => {
    const id = pages.front();
    // The shell knows nothing of a page it has not made yet, and would not listen to it.
    const page = id === undefined || !pages.isOpen(id) ? undefined : pages.of(id);
    if (id !== undefined && page !== undefined) listen(id, levelOf(id, page.url));
  });
  createEffect(
    on(pages.front, (_, before) => {
      if (before !== undefined && all.has(before)) stopPicking(before);
      if (state.lists().state !== "ready") return;
      for (const [id, { end }] of all) {
        if (state.hasPage(id)) continue;
        end();
        all.delete(id);
      }
    }),
  );

  onCleanup(
    shell.elsewhere?.onHome(() => {
      // The pages open anew, and nobody listens to them yet.
      for (const { tools } of all.values())
        batch(() => {
          tools.level = "off";
          tools.setPicking();
          tools.setOpen(false);
          tools.setDevice(undefined);
          tools.setTurned(false);
        });
    }) ?? (() => {}),
  );
  onCleanup(
    shell.onTool(({ page, event, told }) => {
      const tools = all.get(page)?.tools;
      if (tools === undefined) return;
      if (event === "console.again") return tools.console.clear();
      if (event === "Page.frameNavigated") {
        const { frame } = told as { frame: { parentId?: string; loaderId: string } };
        if (frame.parentId !== undefined) return;
        tools.console.clear();
        tools.network.keepOnly(frame.loaderId);
      } else if (event === "Overlay.inspectNodeRequested") {
        const picked = tools.picking();
        stopPicking(page);
        picked?.((told as { backendNodeId: number }).backendNodeId);
      } else if (event === "Overlay.inspectModeCanceled") stopPicking(page);
      else if (event.startsWith("DOM.")) tools.elements.heard(event, told);
      else if (event.startsWith("Network.")) tools.network.heard(event, told);
      else tools.console.heard(event, told);
    }),
  );

  /** Has the browser tell of this page from its start, if nobody listens yet. */
  async function heed(id: string) {
    const tools = of(id);
    if (tools.level !== "off") return;
    tools.setHeeded(siteOf(pages.of(id)?.url ?? ""));
    await new Promise((resolve) => setTimeout(resolve, KEPT_MS));
  }

  function setPicker(id: string, picks: boolean) {
    return of(id).ask("Overlay.setInspectMode", { mode: picks ? "searchForNode" : "none", highlightConfig: picks ? HIGHLIGHT : {} });
  }
  function stopPicking(id: string) {
    const tools = of(id);
    if (untrack(tools.picking) === undefined) return;
    tools.setPicking();
    void setPicker(id, false).catch(() => {});
  }

  function setScreen(id: string, device: Device | undefined, turned: boolean) {
    const tools = of(id);
    batch(() => {
      tools.setDevice(device);
      tools.setTurned(turned);
    });
    return shell.screen(id, screenOf(id) ?? null);
  }
  function screenOf(id: string): Screen | undefined {
    const { device, turned } = of(id);
    const which = device();
    if (which === undefined) return undefined;
    const { width, height, density } = DEVICES[which];
    return turned() ? { width: height, height: width, density } : { width, height, density };
  }

  return {
    engine: shell.engine,
    of,
    side,
    move() {
      const next = side() === "right" ? "bottom" : "right";
      setSide(next);
      try {
        localStorage.setItem(SIDE_KEY, next);
      } catch {
        // A full or blocked storage only forgets the side for the next start.
      }
    },
    toggle(id: string) {
      const tools = of(id);
      if (pages.of(id) === undefined) return;
      if (tools.open()) {
        stopPicking(id);
        tools.elements.light(undefined);
        tools.elements.drop();
        tools.network.clear();
      }
      tools.setOpen((open) => !open);
    },
    heed,
    /** The owner's next click on the page picks what is under it. */
    async pick(id: string, picked: Picked) {
      await heed(id);
      of(id).setPicking(() => picked);
      pages.focusFront();
      await setPicker(id, true);
    },
    stopPicking,
    screenOf,
    show: (id: string, device: Device | undefined) => setScreen(id, device, false),
    turn: (id: string) => setScreen(id, of(id).device(), !of(id).turned()),
  };
}

export type Tools = ReturnType<typeof createTools>;
