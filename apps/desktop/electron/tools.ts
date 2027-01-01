import { BrowserWindow, type Rectangle, screen as screens, type WebContents } from "electron";
import type { Screen, ToolLevel } from "../src/browser/shell";
import type { KeptTools } from "./kept";
import type { Pages } from "./pages";
import type { OpenPage } from "./pages/page";
import type { Commands, Shell } from "./shell";
import { HEARD, isWanted, METHODS, withoutCookies } from "./toolTalk";
import { jpegOfShot, SHOT } from "./trueColours";

/** Before the browser tells every message it kept once more. */
const AGAIN = "console.again";
const CONSOLE = ["Runtime", "Log"];
/** Enough to look at what a page of the owner's own was sent. */
const KEEPS = { maxTotalBufferSize: 50 * 1024 * 1024, maxResourceBufferSize: 10 * 1024 * 1024 };

/** What each level listens to. CSS and Overlay need DOM, and an element is picked without the tools. */
const DOMAINS: Record<ToolLevel, string[]> = {
  off: [],
  errors: ["Page", "DOM", "Overlay", ...CONSOLE],
  all: ["Page", "DOM", "CSS", "Overlay", "Network", ...CONSOLE],
};

const LOOK_FOR_MOUSE_EVERY = 30;

type Drawn = { screen: Screen; scale: number };

type PageTools = {
  level: ToolLevel;
  /** Ends what `level` listens to. */
  ends: (() => void)[];
  screen?: Screen;
  /** The phone the owner sees the page on, which goes before `screen`, and how much larger the page is drawn for it. */
  live?: Drawn;
  /** In the window. The interface gives a phone's page an area of the phone's own shape. */
  area?: Rectangle;
  /** The screen the page has now, and how much smaller it is drawn. */
  drawn?: Drawn & { end(): void };
  /** The owner's next click there picks an element. */
  picks: boolean;
};

/** The developer tools the interface docks beside a page, and the screen it shows as. */
export class Tools {
  private readonly of = new WeakMap<OpenPage, PageTools>();
  /** The phone's page the owner's mouse is over. */
  private over: string | undefined;
  private looking: (() => void) | undefined;
  private front: string | undefined;

  constructor(
    private readonly shell: Shell,
    private readonly pages: Pages,
    kept?: KeptTools,
  ) {
    for (const { page: id, level, drawn, ...more } of kept?.of ?? []) {
      const page = pages.find(id);
      if (page === undefined) continue;
      const tools: PageTools = { ...more, level, ends: this.hear(page, level) };
      if (drawn !== undefined) tools.drawn = { ...drawn, end: page.cdp.hold() };
      this.of.set(page, tools);
    }
    this.over = kept?.over;
    if (kept?.front !== undefined) this.setFront(kept.front);
  }

  keep(): KeptTools {
    const of = this.pages.all().flatMap((page) => {
      const tools = this.of.get(page);
      if (tools === undefined) return [];
      const { ends: _, live: _live, drawn, ...more } = tools;
      return [{ page: page.id, ...more, ...(drawn === undefined ? {} : { drawn: { screen: drawn.screen, scale: drawn.scale } }) }];
    });
    return { of, front: this.front, over: this.over };
  }

  private get(id: string): { page: OpenPage; tools: PageTools } | undefined {
    const page = this.pages.find(id);
    if (page === undefined) return undefined;
    let tools = this.of.get(page);
    if (tools === undefined) {
      tools = { level: "off", ends: [], picks: false };
      this.of.set(page, tools);
    }
    return { page, tools };
  }

  private tell(id: string, event: string, told: unknown) {
    this.shell.emit("feresa://browser/tool", { page: id, event, told });
  }

  /** The console is about to be told from its start. */
  consoleAgain(id: string) {
    if (this.get(id)?.tools.level !== "off") this.tell(id, AGAIN, {});
  }

  /** How much smaller than its own size a phone's page is drawn. */
  scaleOf(id: string): number {
    return this.get(id)?.tools.drawn?.scale ?? 1;
  }

  /** The window has another zoom, and a screen shown in full keeps its area. */
  drawAgain() {
    for (const page of this.pages.all()) if (this.of.get(page)?.drawn !== undefined) this.draw(page.id);
  }

  setLive(id: string, live: Drawn | undefined) {
    const found = this.get(id);
    if (found === undefined) return;
    found.tools.live = live;
    this.draw(id);
  }

  private listen(id: string, level: ToolLevel) {
    const found = this.get(id);
    if (found === undefined || found.tools.level === level) return;
    const { page, tools } = found;
    tools.level = level;
    // The new ones first, so that what both listen to stays on.
    const before = tools.ends;
    tools.ends = this.hear(page, level);
    for (const end of before.reverse()) end();
    if (level === "off") this.tell(id, AGAIN, {});
    else void page.cdp.tellAgain(CONSOLE, () => this.tell(id, AGAIN, {})).catch(() => {});
  }

  /** What it gives back ends it. */
  private hear({ id, cdp }: OpenPage, level: ToolLevel): (() => void)[] {
    const ends = DOMAINS[level].map((domain) => cdp.turnOn(domain, domain === "Network" ? KEEPS : {}));
    if (level === "off") return ends;
    const heard = cdp.on((event, told, session) => {
      if (session !== undefined || !HEARD.has(event) || !isWanted(level, event, told)) return;
      this.tell(id, event, event.startsWith("Network.") ? withoutCookies(told) : told);
    });
    return [...ends, heard];
  }

  /** Shows the page as on its screen, drawn as large as its area, or as in any window. */
  private draw(id: string) {
    const found = this.get(id);
    if (found === undefined) return;
    const { page, tools } = found;
    const { cdp } = page;
    const { live, area, drawn } = tools;
    const screen = live?.screen ?? tools.screen;
    if (screen === undefined || (live === undefined && area === undefined)) {
      if (drawn === undefined) return;
      tools.drawn = undefined;
      cdp.tell("Emulation.clearDeviceMetricsOverride");
      if (page.isPopup) cdp.tell("Emulation.setScrollbarsHidden", { hidden: false });
      cdp.tell("Emulation.setTouchEmulationEnabled", { enabled: false });
      this.setMouse(id);
      return drawn.end();
    }
    const { width, height, density } = screen;
    // The area is in the interface's pixels, and Chromium counts in the window's.
    const zoom = this.shell.window?.webContents.getZoomFactor() ?? 1;
    const scale = live?.scale ?? Math.max(Math.min(area!.width / width, area!.height / height) * zoom, 0.01);
    if (drawn?.screen === screen && drawn.scale === scale) return;
    tools.drawn = { screen, scale, end: drawn?.end ?? cdp.hold() };
    cdp.tell("Emulation.setDeviceMetricsOverride", {
      width,
      height,
      screenWidth: width,
      screenHeight: height,
      deviceScaleFactor: density,
      mobile: true,
      scale,
      // Chromium would make a view of its own as small as the screen, however large that is drawn.
      dontSetVisibleSize: page.isPopup,
    });
    // In such a view the scroll bars of a phone's page never fade.
    if (page.isPopup) cdp.tell("Emulation.setScrollbarsHidden", { hidden: true });
    cdp.tell("Emulation.setTouchEmulationEnabled", { enabled: true });
    this.setMouse(id);
  }

  /**
   * Chromium turns the mouse of the whole window into touch, so only while it is over the phone's page.
   * The interface hears neither that it comes there nor that it leaves.
   */
  private setFront(id: string | undefined) {
    this.looking?.();
    this.front = id;
    const look = () => {
      if (id !== undefined && this.get(id)?.tools.screen === undefined) this.looking?.();
      const [before, now] = [this.over, id !== undefined && this.isMouseOver(id) ? id : undefined];
      if (before === now) return;
      this.over = now;
      for (const page of [before, now]) if (page !== undefined) this.setMouse(page);
    };
    look();
    if (id !== undefined) this.looking = this.shell.life.every(LOOK_FOR_MOUSE_EVERY, look);
  }

  private isMouseOver(id: string): boolean {
    const area = this.get(id)?.tools.area;
    const { window } = this.shell;
    if (area === undefined || window === undefined || window.isDestroyed()) return false;
    const mouse = screens.getCursorScreenPoint();
    const at = window.getContentBounds();
    const zoom = window.webContents.getZoomFactor();
    const [x, y] = [(mouse.x - at.x) / zoom - area.x, (mouse.y - at.y) / zoom - area.y];
    return x >= 0 && y >= 0 && x < area.width && y < area.height;
  }

  /**
   * The owner's mouse touches a phone's page. Not while Claude works there, whose clicks the
   * browser would never answer, nor to pick an element, which a touch does not.
   */
  setMouse(id: string) {
    const found = this.get(id);
    if (found === undefined) return;
    const { page, tools } = found;
    const enabled = tools.drawn !== undefined && tools.live === undefined && this.over === id && !page.claude && !tools.picks;
    page.cdp.tell("Emulation.setEmitTouchEventsForMouse", { enabled, configuration: enabled ? "mobile" : "desktop" });
  }

  readonly commands: Commands = {
    browser_tools: ({ id, level }: { id: string; level: ToolLevel }) => this.listen(id, level),
    browser_tool: async ({ id, method, params }: { id: string; method: string; params: { mode?: string; quality?: number } }) => {
      if (!METHODS.has(method)) throw new Error(`${method} is not one of the tools.`);
      const { page, tools } = this.get(id) ?? { page: this.pages.get(id) };
      if (method === "Overlay.setInspectMode" && tools !== undefined) {
        tools.picks = params.mode !== "none";
        this.setMouse(id);
      }
      if (method !== "Page.captureScreenshot") return page.cdp.send(method, params);
      const shot = await page.cdp.send<{ data: string }>(method, { ...params, ...SHOT });
      return { data: await jpegOfShot(page.contents, shot, params.quality ?? 85) };
    },
    browser_screen: ({ id, screen }: { id: string; screen: Screen | null }) => {
      const found = this.get(id);
      if (found === undefined) return;
      const isReal = screen !== null && screen.width > 0 && screen.height > 0 && screen.density > 0;
      found.tools.screen = isReal ? screen : undefined;
      if (!isReal) found.tools.area = undefined;
      this.draw(id);
    },
    /** The phone's page that is in front, if one is, and its area in the interface. */
    browser_area: ({ id, area }: { id: string | null; area?: Rectangle }) => {
      const found = id === null ? undefined : this.get(id);
      if (found !== undefined) {
        found.tools.area = area;
        this.draw(found.page.id);
      }
      this.setFront(found?.page.id);
    },
  };
}

/** Chromium's own tools, in a window of theirs. They have a line of their own to the page. */
export function openChromiumsTools(contents: WebContents, { offScreen }: Shell) {
  if (offScreen && !contents.isDevToolsOpened()) {
    const window = new BrowserWindow({ x: -20_000, y: 100, show: false, focusable: false });
    contents.setDevToolsWebContents(window.webContents);
    contents.once("destroyed", () => window.destroy());
  }
  contents.openDevTools({ mode: "detach", activate: !offScreen });
}
