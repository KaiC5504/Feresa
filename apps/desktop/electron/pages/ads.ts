import { net, type OnBeforeRequestListenerDetails, type WebFrameMain, webFrameMain } from "electron";
import type { Life } from "../life";
import type { Commands } from "../shell";
import { type AdBlock, rust } from "./native";
import type { OpenPage } from "./page";

/** Not while Feresa starts. */
const FIRST_FETCH_AFTER = 2 * 60_000;
const LOOKS_EVERY = 60 * 60_000;
const FETCHED_WITHIN = 60_000;
/** What is blocked in a page comes in crowds. */
const HIDES_AFTER = 100;

/** What the lists call it. */
const KINDS: Record<string, string> = {
  subFrame: "subdocument",
  stylesheet: "stylesheet",
  script: "script",
  image: "image",
  font: "font",
  object: "object",
  xhr: "xmlhttprequest",
  ping: "ping",
  media: "media",
  webSocket: "websocket",
};

/** Takes the empty space away that something blocked would leave. */
const COLLAPSE = `(blocked) => {
  const gone = new Set(blocked);
  for (const one of document.querySelectorAll("iframe, img, embed, object"))
    if (gone.has((one.currentSrc || one.src || one.data || "").split("#")[0])) one.style.setProperty("display", "none", "important");
}`;
/** A frame takes no CSS from outside, and one of a strict site no <style>. */
const DRESS = `(style) => {
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(style);
  document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
}`;

const isWeb = (address: string) => /^https?:/i.test(address);

/** With its lists, once they are read: this program starts again when the update after it fails. */
let read: AdBlock | undefined;

/** Runs in the document of a frame, which may be gone by then. */
function runIn(frame: WebFrameMain, script: string, given: unknown) {
  if (!frame.isDestroyed()) void frame.executeJavaScript(`(${script})(${JSON.stringify(given)}); 0`).catch(() => {});
}

/** Keeps ads out of the pages. */
export class Ads {
  private readonly rules: AdBlock;
  private isReady = false;
  private ready: Promise<void> = Promise.resolve();
  private readonly blocked = new Map<WebFrameMain, Set<string>>();

  constructor(
    folder: string,
    private readonly life: Life,
  ) {
    this.rules = read ?? new rust.AdBlock(folder);
    this.isReady = read !== undefined;
  }

  start() {
    if (!this.isReady) this.ready = this.reads();
    this.life.after(FIRST_FETCH_AFTER, () => void this.refresh());
    this.life.every(LOOKS_EVERY, () => void this.refresh());
  }

  private reads(): Promise<void> {
    return new Promise((done) => {
      const end = () => {
        this.isReady = true;
        done();
      };
      // A page's request that waits is to be answered also when an update ends this program first.
      this.life.then(end);
      // Not at once: a program that breaks off while it starts has no use for the lists.
      this.life.after(0, () => {
        void this.rules
          .load()
          .then(() => (read = this.rules))
          .catch((error: Error) => console.error(`ads are not blocked: ${error.message}`))
          .then(end);
      });
    });
  }

  private async refresh() {
    let isNew = false;
    for (const [name, address] of this.rules.due()) {
      try {
        const answer = await net.fetch(address, { signal: AbortSignal.timeout(FETCHED_WITHIN), credentials: "omit" });
        if (answer.ok && (await this.rules.keep(name, await answer.text()))) isNew = true;
      } catch (error) {
        console.error(`the ad list ${name} was not fetched: ${(error as Error).message}`);
      }
    }
    if (isNew && !this.life.isOver) await this.rules.load().catch((error: Error) => console.error(`the new ad lists were not read: ${error.message}`));
  }

  /** Whether a request is to be cancelled. The address the owner opens never is. */
  judge(request: OnBeforeRequestListenerDetails, page: OpenPage | undefined, answer: (cancel: boolean) => void) {
    const { url, resourceType, referrer } = request;
    // What a site's worker asks for in the background belongs to no page.
    const top = page?.shown || referrer;
    if (resourceType === "mainFrame" || !this.rules.isOn(top)) return answer(false);
    const decide = () => {
      const own = request.frame;
      const frame = resourceType === "subFrame" ? own?.parent : own;
      const from = frame && !frame.isDestroyed() && isWeb(frame.url) ? frame.url : top;
      const isAd = this.rules.blocks(url, top, from, KINDS[resourceType] ?? "other");
      answer(isAd);
      if (isAd && frame && (resourceType === "subFrame" || resourceType === "image" || resourceType === "object")) this.collapse(frame, url);
    };
    if (this.isReady) decide();
    else void this.ready.then(decide);
  }

  private collapse(frame: WebFrameMain, url: string) {
    const waiting = this.blocked.get(frame);
    if (waiting !== undefined) return void waiting.add(url);
    const all = new Set([url]);
    this.blocked.set(frame, all);
    this.life.after(HIDES_AFTER, () => {
      this.blocked.delete(frame);
      runIn(frame, COLLAPSE, [...all]);
    });
  }

  listen(page: OpenPage) {
    page.life.to(page.contents).on("did-frame-navigate", (_event, url, _code, _status, isMainFrame, process, routing) => {
      if (!isWeb(url)) return;
      void this.ready.then(() => {
        if (!page.alive) return;
        const { shown, contents } = page;
        // The page may have gone on to another document while the lists were read.
        if (isMainFrame && url !== shown) return;
        const style = this.rules.style(url, shown);
        if (!style) return;
        if (isMainFrame) return void contents.insertCSS(style, { cssOrigin: "user" }).catch(() => {});
        const frame = webFrameMain.fromId(process, routing);
        if (frame) runIn(frame, DRESS, style);
      });
    });
  }

  readonly commands: Commands = {
    browser_blocks_ads: ({ site }: { site: string }) => this.rules.isOn(site),
    browser_set_blocks_ads: ({ site, on }: { site: string; on: boolean }) => this.rules.set(site, on),
  };
}
