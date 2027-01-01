import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { app, type Input, session, type Session, type WebContents, webContents, type WebPreferences } from "electron";
import type { Area, PageAction, Rect, Settled } from "../src/browser/shell";
import { Downloads } from "./downloads";
import type { KeptPage, KeptPages, Matches } from "./kept";
import { native } from "./native";
import { Ads } from "./pages/ads";
import { Asking } from "./pages/asking";
import { Boxes } from "./pages/boxes";
import { Carried, type Kept } from "./pages/carried";
import { contextMenu, savePage } from "./pages/menu";
import { isFeresas, rust, type SiteZooms } from "./pages/native";
import { OpenPage } from "./pages/page";
import { Popups } from "./pages/popups";
import { Stores } from "./pages/stores";
import type { Commands, Shell } from "./shell";
import { openChromiumsTools } from "./tools";
import { trueColours } from "./trueColours";

export const PARTITION = "persist:pages";
/** A page that hangs gives no picture. */
export const STILL_WITHIN = 300;
const TICK = 2_000;
/** Pages nobody sees are looked at on every so many ticks. */
const HIDDEN_EVERY = 5;
const ZOOMS_EVERY = 2;
/** Often enough that a save shows at once. */
const FILES_EVERY = 400;
const SETTLES_WITHIN = 1_500;
/** One whose process has ended never answers. */
const TAKES_IN_WITHIN = 5_000;
const FINDS_WITHIN = 1_500;
const SOUND_PROCESS = "audio.mojom.AudioService";
/** The page has had the key by then. */
const KEY_WITHIN = 100;
const INTERFACE_GONE_WITHIN = 1_000;

/** What a page may be made with, whatever the interface asked for. */
export function guard(preferences: WebPreferences): WebPreferences {
  delete preferences.preload;
  return Object.assign(preferences, {
    nodeIntegration: false,
    nodeIntegrationInSubFrames: false,
    nodeIntegrationInWorker: false,
    contextIsolation: true,
    sandbox: true,
    webSecurity: true,
    webviewTag: false,
    // One without a background of its own is drawn on what Chrome has there, dark for a dark page, and not on nothing.
    transparent: false,
    // A file dropped on a page opens in a tab of its own, unless the page takes it.
    navigateOnDragDrop: true,
    // Full screen is the page's area, and the interface decides how large that is.
    disableHtmlFullscreenWindowResize: true,
  });
}

/** As Chrome names itself: some sites refuse a browser they do not know. */
function plainUserAgent(own: string): string {
  const [system] = own.match(/\([^)]*\)/) ?? ["(Windows NT 10.0; Win64; x64)"];
  return `Mozilla/5.0 ${system} AppleWebKit/537.36 (KHTML, like Gecko) Chrome/${process.versions.chrome.split(".")[0]}.0.0.0 Safari/537.36`;
}

/** Google's sign-in refuses a browser that says it is Chrome and is not, and takes one that says it is Electron. */
const GOOGLES_SIGN_IN = "https://accounts.google.com/*";
const asElectron = (userAgent: string) => userAgent.replace(" Safari/", ` Electron/${process.versions.electron} Safari/`);

type Search = { text: string; found: Matches; turn: Promise<unknown> };

/** The page tabs. The interface makes each as a part of its own document; this drives what is in them. */
export class Pages {
  /** What Claude hears of in its next answer, if it works in that page. */
  toClaude: (page: OpenPage, text: string) => void = () => {};
  private readonly pages = new Map<string, OpenPage>();
  private readonly byNumber = new Map<number, OpenPage>();
  private readonly searches = new WeakMap<OpenPage, Search>();
  private readonly ads: Ads;
  readonly asking: Asking;
  readonly boxes: Boxes;
  readonly popups: Popups;
  readonly downloads: Downloads;
  readonly stores: Stores;
  private readonly carried: Carried;
  private kept: SiteZooms | undefined;
  readonly folder: string;
  private front: string | undefined;
  private ticks = 0;
  private started = false;
  private isEnding = false;

  constructor(
    readonly shell: Shell,
    from?: KeptPages,
  ) {
    const { life } = shell;
    app.userAgentFallback = plainUserAgent(app.userAgentFallback);
    this.folder = join(shell.program.data, "browser");
    mkdirSync(this.folder, { recursive: true });
    const there = from?.pages.filter(({ contents }) => !contents.isDestroyed()) ?? [];
    for (const one of there) this.make(one.contents, one.id, one);
    for (const { id, opener } of there) this.pages.get(id)!.opener = opener === undefined ? undefined : this.pages.get(opener);
    this.front = from?.front;
    this.asking = new Asking(shell, this, from?.asking);
    this.ads = new Ads(this.folder, life);
    this.stores = new Stores(join(this.folder, "local-storage.json"), () => this.pages.values(), life, from?.stored);
    this.carried = new Carried(join(this.folder, "carried"), from?.carried);
    this.boxes = new Boxes(shell, this, from?.boxes);
    this.downloads = new Downloads(shell, this, from?.downloads);
    this.popups = new Popups(shell, this, from?.popups);
    this.commands = {
      ...this.own,
      ...this.ads.commands,
      ...this.asking.commands,
      ...this.boxes.commands,
      ...this.downloads.commands,
    };
    life.to(app).on("before-quit", () => {
      this.isEnding = true;
    });
    life.to(app).on("child-process-gone", (_event, { serviceName }) => {
      if (serviceName !== SOUND_PROCESS) return;
      const at = Date.now();
      shell.emit("feresa://browser/sound-lost", null);
      for (const page of this.pages.values()) page.soundEnded(at);
    });
    shell.beforeExit(() => Promise.all([this.stores.save(), this.zooms.save(), this.downloads.rest()]));
    // Without an update after all, only the tabs not shown yet still wait for theirs.
    shell.beforeExit(() => shell.isReplaced || this.carried.save());
    if (from?.started) this.start(session.fromPartition(PARTITION));
    for (const one of there) {
      const page = this.pages.get(one.id)!;
      this.drive(page, one);
      page.goOn();
    }
  }

  get isSettled() {
    return this.stores.isSettled && this.asking.files.isSettled && ![...this.pages.values()].some((page) => (page.isHalfway || page.soundSteps > 0) && page.alive);
  }

  keep(): KeptPages {
    this.saveZooms();
    const pages = [...this.pages.values()].filter((page) => page.alive);
    return {
      started: this.started,
      front: this.front,
      pages: pages.map((page) => {
        const { text, found } = this.searches.get(page) ?? {};
        return { ...page.keep(), search: text === undefined ? undefined : { text, found: found! }, stored: this.stores.ofTab(page) };
      }),
      carried: this.carried.read,
      stored: this.stores.keep(),
      asking: this.asking.keep(),
      boxes: this.boxes.keep(),
      popups: this.popups.keep(),
      downloads: this.downloads.keep(),
    };
  }

  all(): OpenPage[] {
    return [...this.pages.values()];
  }

  private get zooms() {
    return (this.kept ??= new rust.SiteZooms(this.folder));
  }

  pageOf(contents: WebContents | null | undefined): OpenPage | undefined {
    return contents?.id === undefined ? undefined : this.byNumber.get(contents.id);
  }

  find(id: string): OpenPage | undefined {
    const page = this.pages.get(id);
    return page?.alive ? page : undefined;
  }

  get(id: string): OpenPage {
    const page = this.find(id);
    if (page === undefined) throw new Error("This page is closed.");
    return page;
  }

  private start(pages: Session) {
    if (this.started) return;
    this.started = true;
    this.asking.guard(pages);
    this.downloads.listen(pages);
    this.ads.start();
    // Every file a page asks for comes by here before the disk is touched: Windows would send the owner's sign-in to
    // the server of one that is not on this computer.
    pages.webRequest.onBeforeRequest((request, answer) => {
      const { id, url, method, resourceType, webContentsId } = request;
      const page = webContentsId === undefined ? undefined : this.byNumber.get(webContentsId);
      const isTop = resourceType === "mainFrame";
      if (isTop || resourceType === "subFrame") page?.trips.went(id, url, method === "POST", !isTop, page.shown);
      if (!/^file:/i.test(url)) return this.ads.judge(request, page, (cancel) => answer({ cancel }));
      if (page === undefined) return answer({ cancel: true });
      page.files.mayRead(url, [...page.servers]).then(
        (may) => answer({ cancel: !may }),
        () => answer({ cancel: true }),
      );
    });
    const userAgent = asElectron(pages.getUserAgent());
    pages.webRequest.onBeforeSendHeaders({ urls: [GOOGLES_SIGN_IN] }, ({ requestHeaders }, answer) =>
      answer({ requestHeaders: { ...requestHeaders, "User-Agent": userAgent } }),
    );
    this.shell.life.every(TICK, () => this.tick());
    this.shell.life.every(FILES_EVERY, () => {
      const page = this.front === undefined ? undefined : this.find(this.front);
      void page?.showChanges().catch(() => {});
    });
  }

  private tick() {
    const all = ++this.ticks % HIDDEN_EVERY === 0;
    for (const page of this.pages.values()) {
      if (!page.alive) continue;
      if (all || page.inFront || page.claude) void page.look();
      page.sleepIfForgotten();
    }
    if (this.ticks % ZOOMS_EVERY === 0) this.saveZooms();
  }

  private saveZooms() {
    try {
      this.zooms.save();
    } catch (error) {
      console.error(`the zoom of sites could not be saved: ${(error as Error).message}`);
    }
  }

  private async attach(id: string, number: number) {
    const contents = webContents.fromId(number);
    if (contents?.getType() !== "webview" || contents.hostWebContents !== this.shell.window?.webContents) throw new Error("That is not a page.");
    const coming = this.popups.coming.get(id);
    this.popups.coming.delete(id);
    const page = this.setUp(contents, id, coming?.opener);
    if (coming !== undefined) page.willLoad(coming.url);
    // Its first address brings a new process, where scripts still on their way come after the document's own. It
    // answers in order, so then it has them all.
    await Promise.race([page.cdp.send("Page.getFrameTree").catch(() => {}), sleep(TAKES_IN_WITHIN)]);
    if (coming !== undefined && page.alive && page.asked === coming.url) page.loadFrom(coming.url, coming.from);
  }

  setUp(contents: WebContents, id: string, opener?: OpenPage): OpenPage {
    this.start(session.fromPartition(PARTITION));
    const page = this.make(contents, id);
    page.opener = opener;
    this.drive(page);
    return page;
  }

  private make(contents: WebContents, id: string, kept?: KeptPage): OpenPage {
    const page = new OpenPage(id, contents, this, this.shell.life.part(), kept);
    this.pages.set(id, page);
    this.byNumber.set(contents.id, page);
    return page;
  }

  /** `kept`: it was open in the program before this one. */
  private drive(page: OpenPage, kept?: KeptPage) {
    const { shell } = this;
    const { contents, id, life } = page;
    const number = contents.id;
    const isInDocument = contents.getType() === "webview";
    const heard = life.to(contents);
    if (kept?.search !== undefined) this.searches.set(page, { ...kept.search, turn: Promise.resolve() });
    this.popups.listen(page);
    this.boxes.listen(page);
    this.ads.listen(page);
    this.stores.listen(page, kept !== undefined, kept?.stored);
    const arrived = (failed: boolean) => {
      this.asking.end(id);
      this.asking.files.left();
      page.arrived(failed);
      this.searches.delete(page);
      this.zoomForSite(page);
    };
    heard.on("did-start-navigation", ({ isMainFrame, isSameDocument, url }) => {
      if (isMainFrame && !isSameDocument) page.navigationStarted(url);
    });
    heard.on("did-navigate", () => {
      arrived(false);
      page.tell();
    });
    for (const event of ["did-navigate-in-page", "page-title-updated", "did-start-loading", "audio-state-changed"])
      heard.on(event as "did-start-loading", () => page.changed());
    heard.on("did-stop-loading", () => page.stopped());
    heard.on("did-fail-load", (_event, code, words, _url, isMainFrame) => {
      const ABORTED = -3;
      if (!isMainFrame || code === ABORTED || page.failedToComeBack(code)) return;
      arrived(true);
      this.boxes.failed(page, code, words);
      page.tell();
    });
    heard.on("render-process-gone", () => {
      this.asking.end(id);
      this.boxes.endAll(page);
      page.failedToRun(false);
    });
    heard.on("enter-html-full-screen", () => page.isFullScreen(true));
    heard.on("leave-html-full-screen", () => page.isFullScreen(false));
    heard.on("page-favicon-updated", (_event, [address]) => {
      if (address !== undefined) void page.fetchIcon(address);
    });
    heard.on("zoom-changed", (_event, direction) => this.act(page, direction === "in" ? "zoom_in" : "zoom_out"));
    heard.on("context-menu", (_event, at) => contextMenu(page, at, shell, (url, from) => this.popups.openTab(page, url, true, from)));
    heard.on("before-input-event", (event, input) => {
      if (input.type !== "keyDown") return;
      if (page.work.presses) page.claudeAt = Date.now();
      else if (this.key(page, input, event.defaultPrevented)) event.preventDefault();
    });
    heard.on("input-event", (_event, input) => {
      if (input.type !== "mouseDown" && input.type !== "keyDown" && input.type !== "rawKeyDown") return;
      page.wasUsed(() => this.boxes.has(page));
      if (input.type !== "mouseDown") return;
      if (page.work.clicks) {
        page.work.clicks = false;
        page.claudeAt = Date.now();
        return;
      }
      const { button, modifiers = [] } = input as Electron.MouseInputEvent;
      page.press = { button: button ?? "left", ctrl: modifiers.includes("control"), shift: modifiers.includes("shift"), at: Date.now() };
      if (page.pressedAfar) page.afarAt = Date.now();
      else shell.emit("feresa://browser/pressed", null);
      page.pressedAfar = false;
    });
    if (this.popups.has(page) || !isInDocument)
      heard.on("focus", () => {
        // A page that opens takes the keyboard for itself; it gets it by a click, or when the interface gives it.
        if (!page.inFront && shell.window?.isDestroyed() === false) shell.window.webContents.focus();
      });
    heard.once("destroyed", () => {
      this.byNumber.delete(number);
      this.asking.files.left();
      // The pages end with the window too, and their tabs are to be there next time.
      const closed = () => this.pages.get(id) === page && !this.isEnding && this.closedItself(page);
      // Those in the interface's document end a moment before the word that its process has, and their tabs are to stay.
      if (isInDocument) shell.life.after(INTERFACE_GONE_WITHIN, closed);
      else closed();
      life.end();
    });
  }

  /** Whether the key is not for the page. `isKept`: it came while Claude pressed there, and goes on to where the owner types. */
  private key(page: OpenPage, input: Input, isKept: boolean): boolean {
    const { code, control, meta, shift, alt, isAutoRepeat } = input;
    const command = process.platform === "darwin" ? meta : control;
    if (!isKept) page.keyAt = Date.now();
    if (isFeresas(input)) {
      if (!isAutoRepeat) this.shell.emit("feresa://browser/key", { page: page.id, code, ctrl: control, shift, alt });
      return true;
    }
    if (isKept) return true;
    if (command && !alt && !shift && !isAutoRepeat && (code === "KeyP" || code === "KeyS")) {
      // The page's own first, as an editor saves with it.
      void sleep(KEY_WITHIN)
        .then(() => page.look())
        .then((watched) => {
          if (watched?.took !== false || !page.alive) return;
          if (code === "KeyP") page.contents.print();
          else void savePage(page, this.shell);
        });
      return false;
    }
    const action = pageAction(code, command, shift, alt);
    if (action === undefined) return false;
    if (!isAutoRepeat || action.startsWith("zoom")) this.act(page, action);
    return true;
  }

  /** `typed`: the owner typed or picked this address, which may then be a file on a server. */
  private async open(page: OpenPage, url: string, typed: boolean, scroll?: number) {
    page.wake();
    page.willLoad(url, scroll);
    const kept = this.carried.take(page.id);
    const isFile = url.startsWith("file:");
    const { host } = new URL(url);
    if (isFile && typed && host !== "") page.servers.add(host);
    if (!isFile || typed || (await rust.staysHere(url))) {
      if (page.alive && page.asked === url) this.afresh(page, () => (!typed && kept?.url === rust.addressTold(url) ? void page.comeBack(kept, url) : page.load(url)));
    } else if (page.asked === url) {
      page.stayBlank(true);
      this.asking.notice(
        host === ""
          ? "This file was not opened: it is missing, or a link leads it off this computer."
          : `This page is on the server ${host}. Press Enter in its address to open it.`,
      );
    }
    page.tell();
  }

  act(page: OpenPage, action: PageAction) {
    const { contents } = page;
    const { navigationHistory: history } = contents;
    page.wake();
    const go = (work: () => void) => {
      page.wentLast = work;
      this.afresh(page, work);
    };
    switch (action) {
      case "back":
        page.scrollDown = undefined;
        return go(() => history.goBack());
      case "forward":
        page.scrollDown = undefined;
        return go(() => history.goForward());
      case "reload":
      case "hard_reload":
        if (page.isBlank && page.asked !== undefined) return void this.open(page, page.asked, false, page.scroll);
        return go(() => (action === "reload" ? contents.reload() : contents.reloadIgnoringCache()));
      case "stop":
        return contents.stop();
      case "devtools":
        return openChromiumsTools(contents, this.shell);
      case "zoom_in":
      case "zoom_out":
        this.zooms.step(page.address, action === "zoom_in");
        break;
      case "zoom_reset":
        this.zooms.reset(page.address);
    }
    // Every open page of a site zooms with it, as in any browser.
    for (const other of this.pages.values()) if (other.alive && rust.isSameSite(other.address, page.address)) this.zoomForSite(other);
  }

  /** One that hangs takes in nothing new until its process has ended. */
  private afresh(page: OpenPage, work: () => void) {
    if (!page.hung) return work();
    const { scrollDown } = page;
    page.isHalfway = true;
    // The word that it ended would come after the new load began, and count against it.
    page.contents.once("render-process-gone", () =>
      setTimeout(() => {
        page.isHalfway = false;
        if (!page.alive) return;
        page.scrollDown = scrollDown;
        work();
      }),
    );
    page.contents.forcefullyCrashRenderer();
  }

  /** The window's own zoom takes the pages along, so each gets its site's back. */
  zoomWindow(factor: number) {
    this.shell.zoom(factor);
    for (const page of this.pages.values()) if (page.alive) this.zoomForSite(page);
  }

  private zoomForSite(page: OpenPage) {
    page.contents.setZoomFactor(this.zooms.of(page.address));
    page.changed();
  }

  /** One at a time: a step that comes before a search is complete would lead it astray. */
  private search(page: OpenPage, text: string, back: boolean): Promise<Matches> {
    const before = this.searches.get(page);
    const search: Search = before ?? { text: "", found: { at: 0, of: 0 }, turn: Promise.resolve() };
    this.searches.set(page, search);
    const turn = search.turn.then(async () => {
      if (!page.alive) return search.found;
      const isNew = search.text !== text;
      search.text = text;
      if (text === "") {
        page.contents.stopFindInPage("clearSelection");
        return (search.found = { at: 0, of: 0 });
      }
      const { contents } = page;
      let heard = (_event: unknown, _result: Electron.Result) => {};
      const found = new Promise<Matches>((resolve) => {
        const request = contents.findInPage(text, { forward: !back, findNext: isNew });
        heard = (_event, { requestId, finalUpdate, activeMatchOrdinal, matches }) => {
          if (requestId === request && finalUpdate) resolve({ at: activeMatchOrdinal, of: matches });
        };
        contents.on("found-in-page", heard);
      });
      const answer = await Promise.race([found, sleep(FINDS_WITHIN)]);
      if (!contents.isDestroyed()) contents.off("found-in-page", heard);
      return (search.found = answer ?? search.found);
    });
    search.turn = turn.catch(() => {});
    return turn;
  }

  private forget(page: OpenPage) {
    this.asking.end(page.id);
    this.boxes.endAll(page);
    this.pages.delete(page.id);
    if (this.front === page.id) this.front = undefined;
    const opened = [...this.pages.values()].filter(({ opener }) => opener === page);
    for (const other of opened) {
      other.opener = undefined;
      other.tell();
    }
  }

  private close(id: string) {
    const page = this.pages.get(id);
    if (page === undefined) return;
    this.forget(page);
    // An element of the interface takes its contents along; a view does not.
    if (page.alive && this.popups.has(page)) page.contents.close();
  }

  closedItself(page: OpenPage) {
    if (this.pages.get(page.id) !== page) return;
    this.close(page.id);
    this.shell.emit("feresa://browser/closed", page.id);
  }

  /** The pages in its document ended with it. A pop-up has a view of its own, which nothing would place or close any more. */
  interfaceGone() {
    for (const page of [...this.pages.values()]) {
      this.forget(page);
      this.popups.takeAway(page);
      if (page.alive) page.contents.close();
    }
  }

  /** Keeps what the pages hold for the window an update starts, and gives how far down each is and which did not answer. */
  private async settle(tabs: string[]): Promise<Settled> {
    this.saveZooms();
    const pages = [...this.pages.values()].filter((page) => page.alive);
    const kept = new Map<string, Kept>();
    const owing = new Set(pages);
    const keep = async (page: OpenPage) => {
      const looks = page.look();
      const held = await page.carries();
      if (held !== undefined) kept.set(page.id, held);
      owing.delete(page);
      await looks;
    };
    await Promise.race([Promise.allSettled(pages.map(keep)), sleep(SETTLES_WITHIN)]);
    this.carried.keep(kept, tabs);
    const scroll = Object.fromEntries(pages.filter((page) => page.alive).map((page) => [page.id, page.scroll]));
    return { scroll, owing: [...owing].filter((page) => page.alive).map(({ id }) => id) };
  }

  private readonly own: Commands = {
    browser_attach: ({ id, contents }: { id: string; contents: number }) => this.attach(id, contents),
    browser_open: ({ id, address, scroll }: { id: string; address: string; scroll?: number }) => {
      const url = rust.addressOfPage(address);
      if (url === null) throw new Error(`${address} is not the address of a page.`);
      return this.open(this.get(id), url, false, scroll);
    },
    browser_go: async ({ id, typed }: { id: string; typed: string }) => this.open(this.get(id), await native.addressTyped(typed), true),
    browser_web_address: async ({ typed }: { typed: string }) => {
      const url = await native.addressTyped(typed);
      if (!/^https?:/i.test(url)) throw new Error("Only web addresses can be opened from the iPhone.");
      return url;
    },
    browser_act: ({ id, action }: { id: string; action: PageAction }) => {
      const page = this.find(id);
      if (page !== undefined) this.act(page, action);
    },
    /** `muted` is also one whose sound the interface plays, which `silent` is not. Answers how it was before. */
    browser_sound: ({ id, muted, silent }: { id: string; muted: boolean; silent: boolean }) => {
      const page = this.get(id);
      const before = { muted: page.contents.isAudioMuted(), silent: page.silent, slept: page.asleep };
      page.contents.setAudioMuted(muted);
      if (page.silent !== silent) {
        page.silent = silent;
        page.wake();
        page.tell();
      }
      return before;
    },
    /** For the interface alone, and only for a moment. */
    browser_sound_source: ({ id }: { id: string }) => this.get(id).contents.getMediaSourceId(this.shell.window!.webContents),
    browser_place: ({ id, area, free }: { id: string | null; area?: Area; free?: Rect }) => {
      this.front = id ?? undefined;
      for (const page of this.pages.values()) {
        if (!page.alive) continue;
        const inFront = page.id === id;
        if (inFront !== page.inFront) page.wake();
        page.inFront = inFront;
      }
      this.popups.place(id, area, free);
    },
    browser_live: ({ id, live }: { id: string; live: boolean }) => this.popups.isLive(id, live),
    browser_focus: ({ id }: { id: string | null }) => {
      const page = id === null ? undefined : this.find(id);
      if (page !== undefined && this.popups.has(page)) page.contents.focus();
      else if (this.shell.window?.webContents.isFocused() === false) this.shell.window.webContents.focus();
    },
    browser_find: ({ id, text, back }: { id: string; text: string; back: boolean }) => this.search(this.get(id), text, back),
    browser_end_find: ({ id }: { id: string }) => {
      const page = this.find(id);
      if (page !== undefined) void this.search(page, "", false);
    },
    browser_close: ({ id }: { id: string }) => this.close(id),
    /** The page asked for it by `window.close()`. */
    browser_closes: ({ id }: { id: string }) => {
      const page = this.pages.get(id);
      if (page !== undefined) this.closedItself(page);
    },
    browser_still: async ({ id }: { id: string }): Promise<string | null> => {
      const picture = this.get(id).contents.capturePage();
      const image = await Promise.race([picture.catch(() => undefined), sleep(STILL_WITHIN)]);
      return image === undefined || image.isEmpty() ? null : `data:image/jpeg;base64,${trueColours(image).toJPEG(80).toString("base64")}`;
    },
    browser_local_pages: ({ workdir, paths }: { workdir: string; paths: string[] }) => native.localPages(workdir, paths),
    browser_settle: ({ tabs }: { tabs: string[] }) => this.settle(tabs),
    /** Whether the page comes back with its history, which it can only do as the first thing it loads. */
    browser_carries: ({ id }: { id: string }) => this.carried.has(id),
  };
  readonly commands: Commands;
}

/** What a browser does by itself on these keys, and Electron does not. */
function pageAction(code: string, command: boolean, shift: boolean, alt: boolean): PageAction | undefined {
  if (alt && !command && !shift) return code === "ArrowLeft" ? "back" : code === "ArrowRight" ? "forward" : undefined;
  if (alt) return undefined;
  if (code === "F5") return command || shift ? "hard_reload" : "reload";
  if (!command) return undefined;
  if (code === "KeyR") return shift ? "hard_reload" : "reload";
  if (code === "Equal" || code === "NumpadAdd") return "zoom_in";
  if (shift) return undefined;
  if (code === "Minus" || code === "NumpadSubtract") return "zoom_out";
  return code === "Digit0" || code === "Numpad0" ? "zoom_reset" : undefined;
}
