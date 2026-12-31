import { randomUUID } from "node:crypto";
import { BrowserWindow, type HandlerDetails, screen as screens, View, type WebContents, WebContentsView, type WindowOpenHandlerResponse } from "electron";
import type { Area, LiveDrawn, LiveView, Rect } from "../../src/browser/shell";
import type { KeptPages } from "../kept";
import type { Life } from "../life";
import { guard, type Pages } from "../pages";
import type { Shell } from "../shell";
import type { OpenPage } from "./page";
import { rust } from "./native";

/** Chromium tells of a script's own window just before it asks for one. */
const TOLD_JUST_BEFORE = 1_000;

/** Out of view a page takes in no new size, so one that a phone showed is drawn for this much longer. */
const SIZES_BACK_WITHIN = 800;

type Told = { url: string; userGesture: boolean; windowFeatures: string[]; at: number };
/**
 * `before` is its size out of view, and `ending` that the phone looks no more. Out of sight, as in a minimised window,
 * Chromium draws nothing of a new view or a new size, but does so in a window that was never shown: its `stage`, up to
 * the first picture.
 */
type Afar = { view: LiveView; before: Rect; life: Life; told: string; drawnAs(drawn: LiveDrawn): void; stage?: BrowserWindow; ending?: true };
/** A page that was asked for and has no contents of its own yet. `from`: the page that led to it. */
type Coming = { opener: OpenPage; url: string; from: Electron.Referrer | undefined };

/**
 * What pages open. One that keeps its opener, as a sign-in window does, is Chromium's own contents, which no element of
 * the interface can take in: it is a view over the interface. Every other is an element like the owner's own pages.
 */
export class Popups {
  readonly coming: Map<string, Coming>;
  private readonly views = new Map<OpenPage, { clip: View; view: WebContentsView }>();
  private readonly live: Set<string>;
  private front: { id: string; area: Area; free: Rect } | undefined;
  /** Those a phone sees. */
  private readonly afar = new Map<OpenPage, Afar>();

  constructor(
    private readonly shell: Shell,
    private readonly pages: Pages,
    kept?: KeptPages["popups"],
  ) {
    this.live = new Set(kept?.live);
    this.front = kept?.front;
    this.coming = new Map(
      kept?.coming.flatMap(([id, { opener: name, url, from }]) => {
        const opener = pages.find(name);
        return opener === undefined ? [] : [[id, { opener, url, from }]];
      }),
    );
    for (const { page: id, clip, view } of kept?.views ?? []) {
      const page = pages.find(id);
      if (page !== undefined) this.follow(page, clip, view);
    }
  }

  keep(): KeptPages["popups"] {
    const coming = [...this.coming].map(([id, { opener, url, from }]): KeptPages["popups"]["coming"][number] => [id, { opener: opener.id, url, from }]);
    const views = [...this.views].map(([page, { clip, view }]) => ({ page: page.id, clip, view }));
    return { coming, views, live: this.live, front: this.front };
  }

  listen(page: OpenPage) {
    let told: Told[] = [];
    page.cdp.on((method, params: Told) => {
      if (method === "Page.windowOpen") told = [...told.slice(-20), { ...params, at: Date.now() }];
    });
    page.contents.setWindowOpenHandler((asked) => {
      told = told.filter(({ at }) => Date.now() - at < TOLD_JUST_BEFORE);
      const at = told.findIndex(({ url }) => url === asked.url || url === "");
      const [script] = at < 0 ? [] : told.splice(at, 1);
      return this.open(page, asked, script) ?? { action: "deny" };
    });
  }

  /** Nothing where Chromium is not to open it itself. */
  private open(page: OpenPage, asked: HandlerDetails, script: Told | undefined): WindowOpenHandlerResponse | void {
    const { url, disposition, frameName, referrer, postBody } = asked;
    // Dropped on the page, or a link of a local one: no other page gets this far with a file, and a drop has no click.
    if (script === undefined && url.startsWith("file:")) return this.openTab(page, url, page.opensBehind());
    if (!(script?.userGesture ?? page.wasPressed())) return this.refused(page);
    if (!rust.showsInAWindow(url)) return this.pages.asking.program(page, url, page.contents.getURL());
    const behind = disposition === "background-tab" || page.opensBehind();
    // A link keeps its page only when it names the window; to `_blank` it does not.
    const cuts = script?.windowFeatures.some((feature) => /^no(opener|referrer)/.test(feature)) ?? (frameName === "" || frameName === "_blank");
    // What a form sends goes out only from Chromium's own window: sent by Feresa it would have the owner's cookies along.
    if (!postBody && (cuts || (behind && script === undefined))) return this.openTab(page, url, behind, referrer);
    return {
      action: "allow",
      outlivesOpener: true,
      overrideBrowserWindowOptions: { webPreferences: guard({}) },
      createWindow: (options) => {
        const { webContents } = options as { webContents?: WebContents };
        // Without a window of Chromium's own the form could only be sent by Feresa.
        if (webContents === undefined && postBody) {
          this.refused(page);
          return page.contents;
        }
        const view = new WebContentsView({ ...options, webContents } as Electron.WebContentsViewConstructorOptions);
        this.adopt(page, view, url, behind);
        return view.webContents;
      },
    };
  }

  private refused({ contents }: OpenPage) {
    this.pages.asking.noticeNowAndThen(`${rust.addressName(contents.getURL())} tried to open a page.`);
  }

  private opened(id: string, opener: OpenPage, url: string, behind: boolean, more = {}) {
    const told = rust.addressTold(url || "about:blank");
    this.pages.toClaude(opener, `It opened a new page, ${id.slice(-4)}: ${told}`);
    this.shell.emit("feresa://browser/opened", { id, opener: opener.id, url: told, behind, ...more });
    this.pages.find(id)?.tell();
  }

  openTab(opener: OpenPage, url: string, behind: boolean, from?: Electron.Referrer) {
    const id = randomUUID();
    this.coming.set(id, { opener, url, from });
    this.opened(id, opener, url, behind);
  }

  private adopt(opener: OpenPage, view: WebContentsView, url: string, behind: boolean) {
    const id = randomUUID();
    const clip = new View();
    clip.addChildView(view);
    clip.setVisible(false);
    this.shell.window?.contentView.addChildView(clip);
    const page = this.pages.setUp(view.webContents, id, opener);
    page.isPopup = true;
    if (url !== "" && url !== "about:blank") page.asked = url;
    this.follow(page, clip, view);
    this.opened(id, opener, url, behind, { native: true });
  }

  private follow(page: OpenPage, clip: View, view: WebContentsView) {
    this.views.set(page, { clip, view });
    const heard = page.life.to(view.webContents);
    // A page could make its own area move Feresa's window.
    heard.on("did-navigate", () => void view.webContents.insertCSS("* { -webkit-app-region: no-drag !important }", { cssOrigin: "user" }).catch(() => {}));
    heard.once("destroyed", () => this.takeAway(page));
  }

  takeAway(page: OpenPage) {
    const view = this.views.get(page);
    if (view === undefined) return;
    const afar = this.afar.get(page);
    if (afar !== undefined && this.shell.window?.isDestroyed() === false) this.leaveStage(page, afar);
    this.views.delete(page);
    this.afar.delete(page);
    if (this.shell.window?.isDestroyed() === false) this.shell.window.contentView.removeChildView(view.clip);
  }

  has(page: OpenPage) {
    return this.views.has(page);
  }

  /** `free` is the part of the area that nothing of the interface lies over. */
  place(id: string | null, area?: Area, free?: Rect) {
    this.front = id !== null && area && free ? { id, area, free } : undefined;
    this.lay();
  }

  /** Claude works in it, so it must go on drawing though nobody sees it. */
  isLive(id: string, live: boolean) {
    if (live) this.live.add(id);
    else this.live.delete(id);
    this.lay();
  }

  /** Lays it out for a phone's picture, and says how it is drawn each time that changes. */
  showAfar(page: OpenPage, view: LiveView, drawnAs: (drawn: LiveDrawn) => void) {
    const kept = this.views.get(page);
    if (kept === undefined) return;
    const known = this.afar.get(page);
    const { before, life, stage } = known ?? { before: kept.view.getBounds(), life: page.life.part() };
    const one: Afar = { view, before, life, told: "", drawnAs, ...(stage && { stage }) };
    this.afar.set(page, one);
    if (known === undefined) {
      this.toStage(one, kept.clip);
      const heard = life.to(this.shell.window!);
      for (const event of ["show", "hide", "minimize", "restore"]) heard.on(event as "show", () => this.lay());
    }
    this.lay();
  }

  /** A picture of it has come, in its size. */
  hasDrawn(page: OpenPage) {
    const one = this.afar.get(page);
    if (one?.stage === undefined) return;
    this.leaveStage(page, one);
    this.lay();
  }

  private toStage(one: Afar, clip: View) {
    const { x, y } = this.shell.window!.getBounds();
    one.stage = new BrowserWindow({ x, y, show: false, focusable: false, skipTaskbar: true, frame: false });
    one.stage.contentView.addChildView(clip);
  }

  private leaveStage(page: OpenPage, one: Afar) {
    const kept = this.views.get(page);
    if (one.stage === undefined) return;
    if (kept !== undefined) this.shell.window?.contentView.addChildView(kept.clip);
    one.stage.destroy();
    one.stage = undefined;
  }

  endAfar(page: OpenPage) {
    const one = this.afar.get(page);
    if (one === undefined || one.ending) return;
    one.ending = true;
    this.leaveStage(page, one);
    this.lay();
    page.life.after(SIZES_BACK_WITHIN, () => {
      if (this.afar.get(page) !== one) return;
      this.afar.delete(page);
      one.life.end();
      this.lay();
    });
  }

  /** The phone's shape in the middle of the area, and in the window's own measure as large as the picture is at the most. */
  private layAfar(one: Afar, { clip, view }: { clip: View; view: WebContentsView }, front: { area: Rect; free: Rect; radius: number } | undefined) {
    const window = this.shell.window!;
    const { scaleFactor } = screens.getDisplayMatching(window.getBounds());
    const whole = one.view.scale / scaleFactor;
    const scale = front === undefined ? whole : Math.min(whole, front.area.width / one.view.width, front.area.height / one.view.height);
    const [width, height] = [Math.round(one.view.width * scale), Math.round(one.view.height * scale)];
    const drawn: LiveDrawn = { scale: width / one.view.width, shrinks: 1, pixels: (width / one.view.width) * scaleFactor };
    const told = JSON.stringify(drawn);
    const isNew = told !== one.told;
    one.told = told;
    if (isNew && front === undefined && one.stage === undefined) this.toStage(one, clip);
    if (front === undefined) {
      clip.setBounds({ x: one.stage ? 0 : window.getContentBounds().width + 10, y: 0, width, height });
      view.setBounds({ x: 0, y: 0, width, height });
      view.setBorderRadius(0);
    } else {
      const { area, free } = front;
      clip.setBounds(free);
      view.setBounds({ x: Math.round(area.x + (area.width - width) / 2) - free.x, y: Math.round(area.y + (area.height - height) / 2) - free.y, width, height });
      view.setBorderRadius(front.radius);
    }
    if (isNew) one.drawnAs(drawn);
  }

  private lay() {
    const { window } = this.shell;
    if (window === undefined || window.isDestroyed()) return;
    const scale = window.webContents.getZoomFactor();
    const scaled = ({ x, y, width, height }: Rect) => ({
      x: Math.round(x * scale),
      y: Math.round(y * scale),
      width: Math.round(width * scale),
      height: Math.round(height * scale),
    });
    for (const [page, { clip, view }] of this.views) {
      const isFront = page.id === this.front?.id;
      const afar = this.afar.get(page);
      const area = isFront ? scaled(this.front!.area) : undefined;
      const free = isFront ? scaled(this.front!.free) : undefined;
      if (afar !== undefined && !afar.ending) {
        const radius = Math.round((this.front?.area.radius ?? 0) * scale);
        this.layAfar(afar, { clip, view }, afar.stage === undefined && this.shell.isSeen && area && free ? { area, free, radius } : undefined);
      } else if (area && free) {
        clip.setBounds(free);
        view.setBounds({ ...area, x: area.x - free.x, y: area.y - free.y });
        view.setBorderRadius(Math.round(this.front!.area.radius * scale));
      } else if (afar !== undefined) {
        const { width, height } = afar.before;
        clip.setBounds({ x: window.getContentBounds().width + 10, y: 0, width, height });
        view.setBounds({ x: 0, y: 0, width, height });
      } else if (this.live.has(page.id)) {
        const { width, height } = window.getContentBounds();
        clip.setBounds({ x: width + 10, y: 0, width, height });
        view.setBounds({ x: 0, y: 0, width, height });
      }
      clip.setVisible(isFront || afar !== undefined || this.live.has(page.id));
    }
  }
}
