import { randomUUID } from "node:crypto";
import { type HandlerDetails, View, type WebContents, WebContentsView, type WindowOpenHandlerResponse } from "electron";
import type { Area, Rect } from "../../src/browser/shell";
import type { KeptPages } from "../kept";
import { guard, type Pages } from "../pages";
import type { Shell } from "../shell";
import type { OpenPage } from "./page";
import { rust } from "./native";

/** Chromium tells of a script's own window just before it asks for one. */
const TOLD_JUST_BEFORE = 1_000;

type Told = { url: string; userGesture: boolean; windowFeatures: string[]; at: number };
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
      return this.open(page, asked, script);
    });
  }

  private open(page: OpenPage, asked: HandlerDetails, script: Told | undefined): WindowOpenHandlerResponse {
    const { url, disposition, frameName, referrer, postBody } = asked;
    // Dropped on the page, or a link of a local one: no other page gets this far with a file, and a drop has no click.
    if (script === undefined && url.startsWith("file:")) {
      this.openTab(page, url, page.opensBehind());
      return { action: "deny" };
    }
    if (!(script?.userGesture ?? page.wasPressed())) {
      this.refused(page);
      return { action: "deny" };
    }
    if (!rust.showsInAWindow(url)) {
      this.pages.asking.program(page, url, page.contents.getURL());
      return { action: "deny" };
    }
    const behind = disposition === "background-tab" || page.opensBehind();
    // A link keeps its page only when it names the window; to `_blank` it does not.
    const cuts = script?.windowFeatures.some((feature) => /^no(opener|referrer)/.test(feature)) ?? (frameName === "" || frameName === "_blank");
    // What a form sends goes out only from Chromium's own window: sent by Feresa it would have the owner's cookies along.
    if (!postBody && (cuts || (behind && script === undefined))) {
      this.openTab(page, url, behind, referrer);
      return { action: "deny" };
    }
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
    this.views.delete(page);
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
      if (isFront) {
        const area = scaled(this.front!.area);
        const free = scaled(this.front!.free);
        clip.setBounds(free);
        view.setBounds({ ...area, x: area.x - free.x, y: area.y - free.y });
        view.setBorderRadius(Math.round(this.front!.area.radius * scale));
      } else if (this.live.has(page.id)) {
        const { width, height } = window.getContentBounds();
        clip.setBounds({ x: width + 10, y: 0, width, height });
        view.setBounds({ x: 0, y: 0, width, height });
      }
      clip.setVisible(isFront || this.live.has(page.id));
    }
  }
}
