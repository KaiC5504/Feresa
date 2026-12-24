import { readFile, stat } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import type { WebContents } from "electron";
import type { PageAction, PageState } from "../../src/browser/shell";
import { Cdp } from "../cdp";
import type { Page } from "../pages";
import { type Field, fieldsOf, fillFields, fillSession, type Kept } from "./carried";
import { type PageFiles, type PageTrips, rust } from "./native";
import { look, listen, scrollTo, type Watched } from "./watch";

const BLANK = "about:blank";
/** A page can change its title or address without end, thousands of times a second. */
const TELL_EVERY = 33;
/** It goes along with every state. */
const MAX_ICON = 200_000;
const ICON_WITHIN = 10_000;
const MAX_TITLE = 1024;
const SLEEPS_AFTER = 10 * 60_000;
/** A page that has not answered by then may have lost the question. */
const ANSWERS_WITHIN = 10_000;
const HANGS_AFTER = 15_000;
/** A click opens its page within this time. */
const CLICK_COUNTS_FOR = 1_000;

const isBlank = (url: string) => url === "" || url.split(/[?#]/)[0] === BLANK;
const whole = (url: string) => url.split("#")[0];

/** What a page tells of itself to whoever drives them all. */
export type Hears = {
  tell(state: PageState): void;
  act(page: OpenPage, action: PageAction): void;
  /** Words that the owner typed in the window before have no field any more. */
  lost(page: OpenPage, words: string[]): void;
};

export class OpenPage implements Page {
  readonly cdp: Cdp;
  claude = false;
  readonly work: Page["work"] = { turn: 0, nextRef: 1 };
  readonly files: PageFiles = new rust.PageFiles();
  readonly trips: PageTrips = new rust.PageTrips();
  /** Those whose path the owner typed here, the only ones it may load files from. */
  readonly servers = new Set<string>();
  opener: OpenPage | undefined;
  /** It can reach the page that opened it, which would end with the window. */
  isPopup = false;
  /** What it was asked to load, for as long as it is blank. */
  asked: string | undefined;
  /** It stayed blank instead of loading that. */
  leftBlank = false;
  scrollDown: number | undefined;
  /** What the owner had put into its fields in the window before this one. */
  private fields: Field[] | undefined;
  /** Whose they are: no other site may see them. */
  private fieldsOf: string | undefined;
  private isFilling = false;
  /** Since when it owes what it holds to an update. */
  private owesSince: number | undefined;
  private filled: (() => void) | undefined;
  /** Its history comes back, and the document may be one that can only be sent for again. */
  private comesBack: string | undefined;
  downloading = false;
  gone = false;
  hung = false;
  inFront = false;
  asleep = false;
  hiddenSince = Date.now();
  /** The owner said yes to leaving it, which holds for the next way out. */
  leaves = false;
  asksToLeave = false;
  /** Goes once more where it was last on its way to. */
  wentLast: (() => void) | undefined;
  /** The certificate that was refused last. */
  untrusted: string | undefined;
  /** Takes away the word that it did not open. */
  unfail: (() => void) | undefined;
  press: { button: string; ctrl: boolean; shift: boolean; at: number } | undefined;
  private keyAt = 0;
  private claudeAt = 0;
  private answers: NodeJS.Timeout | undefined;
  private failed = false;
  /** It stands still until the print dialog is closed. */
  prints = false;
  private fullScreen = false;
  private hasShown = false;
  private icon: string | undefined;
  private nextIcon: string | undefined;
  private fetchesIcon = false;
  private watched: Watched = { typed: false, stuck: false, playing: false, scroll: 0, took: false };
  private askedAt: number | undefined;
  private told = "";
  private toldAt = 0;
  private waits: NodeJS.Timeout | undefined;

  constructor(
    readonly id: string,
    readonly contents: WebContents,
    private readonly hears: Hears,
  ) {
    this.cdp = new Cdp(contents);
    this.cdp.turnOn("Page");
    listen(this.cdp);
    // The scripts for new documents went with the line.
    contents.debugger.on("detach", () => setTimeout(() => !contents.isDestroyed() && listen(this.cdp)));
    this.cdp.on((method, params: { sessionId: string; url: string; reason: string; frameId: string }) => {
      if (method === "Target.attachedToTarget") {
        // Only a frame of another site gets a process of its own.
        this.trips.hasGuest();
        listen(this.cdp, params.sessionId);
      } else if (method === "Page.frameRequestedNavigation") {
        const { url, reason } = params;
        // By the page again, so that it goes as the page's own.
        this.wentLast = () => (reason === "reload" ? contents.reload() : void contents.executeJavaScript(`location.href = ${JSON.stringify(url)}`).catch(() => {}));
      }
    });
  }

  get alive() {
    return !this.contents.isDestroyed();
  }

  /** The address of the document that shows, not of one on its way. */
  get shown(): string {
    return (this.alive && this.contents.mainFrame?.url) || "";
  }

  get isBlank() {
    return isBlank(this.contents.getURL());
  }

  /** With everything in it. Only what `addressTold` leaves of it may reach the interface. */
  get address(): string {
    return this.isBlank ? (this.asked ?? BLANK) : this.contents.getURL();
  }

  /** It was opened for an address and has shown nothing yet. */
  get isForAFile() {
    return !this.hasShown && isBlank(this.shown) && this.asked !== undefined && !isBlank(this.asked);
  }

  willLoad(url: string, scroll?: number) {
    this.asked = url;
    this.leftBlank = false;
    this.failed = false;
    this.scrollDown = scroll !== undefined && scroll > 0 ? scroll : undefined;
    this.gone = false;
  }

  load(url: string, options?: Electron.LoadURLOptions) {
    this.wentLast = () => this.load(url, options);
    // It resolves once loaded, and a page that fails says so by its own event.
    void this.contents.loadURL(url, options).catch(() => {});
  }

  /** Goes on where the page of the window before was. */
  async comeBack({ entries, index, fields, session }: Kept, url: string) {
    this.wentLast = () => this.load(url);
    this.fields = fields.length === 0 ? undefined : fields;
    this.fieldsOf = new URL(url).origin;
    this.comesBack = url;
    if (session !== undefined) this.filled = await fillSession(this.cdp, session).catch(() => undefined);
    await this.contents.navigationHistory.restore({ entries, index }).catch(() => {});
  }

  /** Whether it goes there afresh after all: what a form was answered with is not kept. */
  failedToComeBack(code: number): boolean {
    const CACHE_MISS = -400;
    const url = this.comesBack;
    this.comesBack = undefined;
    if (code !== CACHE_MISS || url === undefined) return false;
    this.load(url);
    return true;
  }

  /** Nothing for a page that holds nothing another window could go on from. Until it answers it holds up the update, unless it hangs. */
  async carries(): Promise<Kept | undefined> {
    if (!this.alive || this.isBlank) return undefined;
    const hangs = this.owesSince !== undefined && Date.now() - this.owesSince > HANGS_AFTER;
    this.owesSince ??= Date.now();
    // A sleeping page would not answer.
    if (this.asleep) this.wake();
    const held = this.gone || hangs ? undefined : await fieldsOf(this.cdp).catch(() => undefined);
    if (!this.alive) return undefined;
    if (!hangs) this.owesSince = undefined;
    const { navigationHistory: history } = this.contents;
    // Words on their way into their fields are not all there yet.
    const fields = this.fields ?? held?.fields ?? [];
    return { url: rust.addressTold(this.address), entries: history.getAllEntries(), index: history.getActiveIndex(), fields, session: held?.session };
  }

  private async fill() {
    const { fields } = this;
    if (fields === undefined || this.isFilling) return;
    let missing: Field[] | undefined = fields;
    if (new URL(this.shown).origin === this.fieldsOf) {
      this.isFilling = true;
      missing = await fillFields(this.cdp, fields).catch(() => undefined);
      this.isFilling = false;
      // The page went on to another document meanwhile, which is asked once it has loaded.
      if (missing === undefined) return;
    }
    this.fields = undefined;
    const words = missing.flatMap(({ value }) => (value ? [value] : []));
    if (words.length > 0) this.hears.lost(this, words);
  }

  /**
   * Loads what another page led to. Chromium takes a load by the program for one the owner typed, and sends every cookie
   * along; from the blank document here it is one from another site. Only the page's own site may have it the first way.
   */
  loadFrom(url: string, from: Electron.Referrer | undefined) {
    const { protocol } = new URL(url);
    if (!protocol.startsWith("http")) return this.load(url);
    if (from !== undefined && rust.areOneSite(from.url, url)) return this.load(url, { httpReferrer: from });
    void this.contents.executeJavaScript(`location.replace(${JSON.stringify(url)})`).catch(() => {});
  }

  /** Leaves it empty at the address it was asked for. */
  stayBlank(refused: boolean) {
    this.leftBlank = refused;
    this.failed = refused;
    if (!this.isBlank) this.load(BLANK);
    this.tell();
  }

  act(action: PageAction) {
    this.hears.act(this, action);
  }

  reload() {
    this.act("reload");
  }

  /** Whether the owner's own click or key can be what the page acts on. */
  byOwner() {
    return Date.now() - Math.max(this.press?.at ?? 0, this.keyAt) < CLICK_COUNTS_FOR;
  }

  /** The same, or Claude's: a pop-up may come of either. */
  wasPressed() {
    return this.byOwner() || Date.now() - this.claudeAt < CLICK_COUNTS_FOR;
  }

  pressedByClaude() {
    this.claudeAt = Date.now();
  }

  pressed(button: string, ctrl: boolean, shift: boolean) {
    this.press = { button, ctrl, shift, at: Date.now() };
  }

  keyPressed() {
    this.keyAt = Date.now();
  }

  /** Whether the click just now was one that opens its page behind this one. */
  opensBehind() {
    const { press } = this;
    return press !== undefined && Date.now() - press.at < CLICK_COUNTS_FOR && (press.button === "middle" || (press.ctrl && !press.shift));
  }

  navigationStarted(url: string) {
    if (whole(url) !== whole(this.shown)) this.files.leave();
    this.gone = false;
    this.stopWaiting();
    this.hung = false;
    this.unfail?.();
    this.changed();
  }

  /** A document has taken the page over, or the word that none came. */
  arrived(failed: boolean) {
    const blank = !failed && isBlank(this.contents.getURL());
    this.hasShown ||= !blank;
    this.failed = blank ? this.leftBlank : failed;
    this.icon = undefined;
    this.leaves = false;
    this.prints = false;
    this.watched = { typed: false, stuck: false, playing: false, scroll: 0, took: false };
    this.trips.newDocument();
    this.files.arrive();
  }

  stopped() {
    this.files.stay();
    if (!this.isBlank && !this.failed) {
      this.comesBack = undefined;
      this.filled?.();
      this.filled = undefined;
      void this.fill();
    }
    if (!this.isBlank && this.scrollDown !== undefined && !this.failed) {
      void scrollTo(this.cdp, this.scrollDown).catch(() => {});
      this.scrollDown = undefined;
    }
    this.tell();
  }

  /** The owner clicked or typed in it. Chromium says nothing of a page that hangs while Feresa's line to it is open. */
  wasUsed(hasQuestion: () => boolean) {
    if (this.answers !== undefined || this.gone || this.claude) return;
    const timer = setTimeout(() => {
      this.answers = undefined;
      if (this.alive && !this.gone && !this.claude && !this.prints && !hasQuestion() && !this.contents.isDevToolsOpened()) this.hangs();
    }, HANGS_AFTER);
    this.answers = timer;
    const over = () => {
      if (this.answers === timer) this.stopWaiting();
    };
    this.cdp.send("Runtime.evaluate", { expression: "0" }).then(() => {
      over();
      this.answersAgain();
    }, over);
  }

  private stopWaiting() {
    clearTimeout(this.answers);
    this.answers = undefined;
  }

  hangs() {
    this.failedToRun(true);
  }

  failedToRun(hung: boolean) {
    this.stopWaiting();
    this.scrollDown = this.scroll;
    this.gone = true;
    this.hung = hung;
    this.tell();
  }

  answersAgain() {
    if (!this.hung) return;
    this.gone = false;
    this.hung = false;
    this.scrollDown = undefined;
    this.tell();
  }

  isFullScreen(full: boolean) {
    this.fullScreen = full;
    this.tell();
  }

  /** How far down it is, or will be once it has loaded. */
  get scroll() {
    return this.scrollDown ?? this.watched.scroll;
  }

  /** Asks the page what an update would take from it: not a sleeping one, nor one that still owes an answer. */
  async look(): Promise<Watched | undefined> {
    if (!this.alive || this.gone || this.asleep || (this.askedAt !== undefined && Date.now() - this.askedAt < ANSWERS_WITHIN)) return undefined;
    this.askedAt = Date.now();
    const at = this.shown;
    const watched = await look(this.cdp).catch(() => undefined);
    this.askedAt = undefined;
    if (watched !== undefined && this.alive && this.shown === at) {
      this.watched = watched;
      this.tell();
    }
    return watched;
  }

  /** Typed text would be lost with the document, and Claude reloads what it works on itself. */
  async showChanges() {
    if (this.files.isEmpty || !(await this.files.haveChanged()) || !this.alive) return;
    const watched = await this.look();
    if (watched === undefined || watched.typed || this.claude || this.gone || this.contents.isLoading()) return;
    if (this.files.takeChanges()) this.contents.reload();
  }

  sleepIfForgotten() {
    const { playing } = this.watched;
    if (this.inFront || this.asleep || this.claude || this.gone || this.downloading || playing || this.contents.isCurrentlyAudible()) return;
    if (Date.now() - this.hiddenSince < SLEEPS_AFTER) return;
    this.asleep = true;
    this.cdp.tell("Page.setWebLifecycleState", { state: "frozen" });
  }

  wake() {
    this.hiddenSince = Date.now();
    if (!this.asleep) return;
    this.asleep = false;
    this.cdp.tell("Page.setWebLifecycleState", { state: "active" });
  }

  /** What another window could not go on from. A dead one has lost it; one that hangs may yet come back. */
  private get holds(): PageState["holds"] {
    if (this.gone && !this.hung) return undefined;
    if (this.claude) return "claude";
    if (this.downloading) return "downloading";
    if (this.watched.playing || this.contents.isCurrentlyAudible()) return "playing";
    if (this.watched.stuck) return "typed";
    return this.isPopup && this.opener?.alive ? "popup" : undefined;
  }

  state(): PageState {
    const { contents, holds } = this;
    const { navigationHistory: history } = contents;
    const waits = this.isBlank && this.asked !== undefined;
    return {
      id: this.id,
      url: rust.addressTold(this.address),
      title: this.failed || waits ? "" : contents.getTitle().slice(0, MAX_TITLE),
      ...(this.icon === undefined ? {} : { icon: this.icon }),
      loading: !this.gone && contents.isLoadingMainFrame(),
      can_go_back: history.canGoBack(),
      can_go_forward: history.canGoForward(),
      zoom: contents.getZoomFactor(),
      full_screen: this.fullScreen,
      gone: this.gone,
      ...(this.failed ? { failed: true as const } : {}),
      ...(holds === undefined ? {} : { holds }),
    };
  }

  /** Only what the interface has not heard yet. */
  tell() {
    clearTimeout(this.waits);
    this.waits = undefined;
    if (!this.alive) return;
    this.toldAt = Date.now();
    const state = this.state();
    const text = JSON.stringify(state);
    if (text === this.told) return;
    this.told = text;
    this.hears.tell(state);
  }

  /** `tell` for what a page can do without end: now, or soon if it was told just before. */
  changed() {
    if (this.waits !== undefined) return;
    const wait = this.toldAt + TELL_EVERY - Date.now();
    if (wait <= 0) this.tell();
    else this.waits = setTimeout(() => this.tell(), wait);
  }

  /** One at a time, and of those that came meanwhile only the newest: a page can name another without end. */
  async fetchIcon(address: string) {
    this.nextIcon = address;
    if (this.fetchesIcon) return;
    this.fetchesIcon = true;
    while (this.nextIcon !== undefined && this.alive) {
      const next = this.nextIcon;
      this.nextIcon = undefined;
      const at = this.shown;
      const icon = await this.iconOf(next).catch(() => undefined);
      if (!this.alive || this.shown !== at) continue;
      this.icon = icon;
      this.changed();
    }
    this.fetchesIcon = false;
  }

  private async iconOf(address: string): Promise<string | undefined> {
    let type = address.endsWith(".svg") ? "image/svg+xml" : "image/png";
    let bytes: Buffer;
    if (address.startsWith("data:image/")) return address.length > MAX_ICON ? undefined : address;
    if (address.startsWith("file:")) {
      if (!(await this.files.mayRead(address, [...this.servers]))) return undefined;
      const path = fileURLToPath(address);
      if ((await stat(path)).size > MAX_ICON) return undefined;
      bytes = await readFile(path);
    } else {
      // The answer may have no end of its own, and goes on until it is told to stop.
      const stop = new AbortController();
      const late = setTimeout(() => stop.abort(), ICON_WITHIN);
      try {
        const answer = await this.contents.session.fetch(address, { signal: stop.signal });
        type = answer.headers.get("content-type") ?? "";
        if (!answer.ok || !type.startsWith("image/")) return undefined;
        const parts: Uint8Array[] = [];
        let size = 0;
        for await (const part of answer.body ?? []) {
          size += part.length;
          if (size > MAX_ICON) return undefined;
          parts.push(part);
        }
        bytes = Buffer.concat(parts);
      } finally {
        clearTimeout(late);
        stop.abort();
      }
    }
    return bytes.length > MAX_ICON ? undefined : `data:${type};base64,${bytes.toString("base64")}`;
  }
}
