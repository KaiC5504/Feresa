import { readFile, stat } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import type { WebContents } from "electron";
import type { PageAction, PageState } from "../../src/browser/shell";
import { Cdp } from "../cdp";
import type { KeptPage, PagePlain } from "../kept";
import type { Life } from "../life";
import type { Pages } from "../pages";
import { type Field, fieldsOf, fillFields, fillSession, type Kept } from "./carried";
import { cutOff, goOnPlaying, mendPlayers, resumeContexts, type Stopped, stopPlaying } from "./media";
import { type PageFiles, type PageTrips, rust } from "./native";
import { look, listen, MENDS_AGAIN, scrollTo, type Watched } from "./watch";

const BLANK = "about:blank";
/** A page can change its title or address without end, thousands of times a second. */
const TELL_EVERY = 33;
/** It goes along with every state. */
const MAX_ICON = 200_000;
const ICON_WITHIN = 10_000;
const MAX_TITLE = 1024;
/** Of words that found no field, as much as a notice can show. */
const MAX_LOST = 1_000;
const SLEEPS_AFTER = 10 * 60_000;
/** A page that has not answered by then may have lost the question. */
const ANSWERS_WITHIN = 10_000;
const HANGS_AFTER = 15_000;
/** A site may start its own sound again by then. */
const SITES_WITHIN = 1_000;
/** A click opens its page within this time. */
const CLICK_COUNTS_FOR = 1_000;

const isBlank = (url: string) => url === "" || url.split(/[?#]/)[0] === BLANK;
const whole = (url: string) => url.split("#")[0];

/** All of `PagePlain`, by the compiler's word. */
const PLAIN = Object.keys({
  claude: 0, work: 0, servers: 0, isPopup: 0, asked: 0, leftBlank: 0, scrollDown: 0, fields: 0, fieldsOf: 0, owesSince: 0, filled: 0, comesBack: 0,
  downloading: 0, gone: 0, hung: 0, inFront: 0, asleep: 0, frozenAt: 0, pausedPlayers: 0, lostSound: 0, silent: 0, hiddenSince: 0, leaves: 0, asksToLeave: 0, wentLast: 0, untrusted: 0, press: 0, keyAt: 0,
  claudeAt: 0, failed: 0, prints: 0, fullScreen: 0, hasShown: 0, icon: 0, iconOnWay: 0, watched: 0, told: 0, toldAt: 0,
} satisfies Record<keyof PagePlain, 0>) as (keyof PagePlain)[];

export class OpenPage implements PagePlain {
  readonly cdp: Cdp;
  /** Claude works in it. */
  claude = false;
  /** What Claude's tools keep of it. `presses`, `clicks`: the key or the press of the mouse that comes is Claude's. */
  work: PagePlain["work"] & { release?: () => void; presses?: boolean; clicks?: boolean } = { turn: 0, nextRef: 1 };
  /** Who has it go on wherever it is, as if it were in view. */
  private readonly live = new Set<"claude" | "phone">();
  /** The press of the mouse that comes is the owner's, from their phone. */
  pressedAfar = false;
  readonly files: PageFiles;
  readonly trips: PageTrips;
  /** Those whose path the owner typed here, the only ones it may load files from. */
  servers = new Set<string>();
  opener: OpenPage | undefined;
  /** It can reach the page that opened it, which would end with the window. */
  isPopup = false;
  /** What it was asked to load, for as long as it is blank. */
  asked: string | undefined;
  /** It stayed blank instead of loading that. */
  leftBlank = false;
  scrollDown: number | undefined;
  /** What the owner had put into its fields in the window before this one. */
  fields: Field[] | undefined;
  /** Whose they are: no other site may see them. */
  fieldsOf: string | undefined;
  private isFilling = false;
  /** Since when it owes what it holds to an update. */
  owesSince: number | undefined;
  filled: (() => void) | undefined;
  /** Something is under way in it that another program could not finish. */
  isHalfway = false;
  /** Its history comes back, and the document may be one that can only be sent for again. */
  comesBack: string | undefined;
  downloading = false;
  gone = false;
  hung = false;
  inFront = false;
  asleep = false;
  frozenAt = 0;
  /** What played as it fell asleep. */
  pausedPlayers: Stopped[] = [];
  /** Chromium's sound process ended while it slept. */
  lostSound = false;
  private mendedAt = 0;
  private sound: Promise<unknown> = Promise.resolve();
  /** So many steps with its sound are under way or wait, which another program could not finish. */
  soundSteps = 0;
  /** The owner hears nothing of it, whatever it plays. */
  silent = false;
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
  keyAt = 0;
  claudeAt = 0;
  /** When the phone pressed it. */
  afarAt = 0;
  private answers: (() => void) | undefined;
  failed = false;
  /** It stands still until the print dialog is closed. */
  prints = false;
  fullScreen = false;
  hasShown = false;
  icon: string | undefined;
  /** The newest one named, until it is there. */
  iconOnWay: string | undefined;
  private fetchesIcon = false;
  watched: Watched = { typed: false, stuck: false, playing: false, scroll: 0, took: false };
  private askedAt: number | undefined;
  told = "";
  toldAt = 0;
  private waits: (() => void) | undefined;

  constructor(
    readonly id: string,
    readonly contents: WebContents,
    private readonly pages: Pages,
    /** Ends with the page, or before it with this program. */
    readonly life: Life,
    kept?: KeptPage,
  ) {
    this.cdp = new Cdp(contents, life, kept?.frames);
    this.files = new rust.PageFiles(kept?.files);
    this.trips = new rust.PageTrips(kept?.trips);
    if (kept !== undefined) Object.assign(this, kept.plain);
    if (this.claude) this.live.add("claude");
    this.cdp.turnOn("Page");
    if (kept === undefined) listen(this.cdp);
    // The scripts for new documents went with the line.
    life.to(contents.debugger).on("detach", () => life.after(0, () => !contents.isDestroyed() && listen(this.cdp)));
    // Whatever Claude still does by the program that ends is over.
    life.then(() => this.work.turn++);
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

  keep(): Omit<KeptPage, "search" | "stored"> {
    const { turn, nextRef, pictureScale } = this.work;
    const plain = Object.fromEntries(PLAIN.map((name) => [name, this[name]])) as unknown as PagePlain;
    return {
      id: this.id,
      contents: this.contents,
      opener: this.opener?.id,
      plain: { ...plain, work: { turn, nextRef, ...(pictureScale === undefined ? {} : { pictureScale }) } },
      files: this.files.keep(),
      trips: this.trips.keep(),
      frames: [...this.cdp.frames],
    };
  }

  /** With what the program before had begun and not finished. */
  goOn() {
    if (this.iconOnWay !== undefined) void this.fetchIcon(this.iconOnWay);
    if (this.fields !== undefined && !this.contents.isLoading()) this.stopped();
    this.changed();
  }

  /** False too once another program has it. */
  get alive() {
    return !this.life.isOver && !this.contents.isDestroyed();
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
    if (session !== undefined) {
      this.isHalfway = true;
      this.filled = await fillSession(this.cdp, session).catch(() => undefined);
      this.isHalfway = false;
    }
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
    if (words.length > 0)
      this.pages.asking.notice(`${rust.addressName(this.contents.getURL())} has no place any more for what you typed there: ${words.join("\n").slice(0, MAX_LOST)}`);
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
    this.pages.act(this, action);
  }

  /** Whether the owner's own click or key can be what the page acts on. */
  byOwner() {
    return Date.now() - Math.max(this.press?.at ?? 0, this.keyAt) < CLICK_COUNTS_FOR;
  }

  /** Whether the last one was Claude's, or made on the phone. */
  wasPressedFromElsewhere() {
    const last = Math.max(this.press?.at ?? 0, this.keyAt);
    return (this.claude && this.claudeAt > last) || (this.afarAt > 0 && this.afarAt >= last);
  }

  /** The same, or Claude's: a pop-up may come of either. */
  wasPressed() {
    return this.byOwner() || Date.now() - this.claudeAt < CLICK_COUNTS_FOR;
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
    const timer = this.life.after(HANGS_AFTER, () => {
      this.answers = undefined;
      if (this.alive && !this.gone && !this.claude && !this.prints && !hasQuestion() && !this.contents.isDevToolsOpened()) this.failedToRun(true);
    });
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
    this.answers?.();
    this.answers = undefined;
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

  /** Something the owner would miss. */
  private get plays() {
    return !this.silent && (this.watched.playing || this.contents.isCurrentlyAudible());
  }

  staysLive(who: "claude" | "phone", on: boolean) {
    const before = this.live.size > 0;
    if (on) this.live.add(who);
    else this.live.delete(who);
    const now = this.live.size > 0;
    if (now === before) return;
    this.contents.setBackgroundThrottling(!now);
    this.cdp.tell("Emulation.setFocusEmulationEnabled", { enabled: now });
  }

  sleepIfForgotten() {
    if (this.inFront || this.asleep || this.live.size > 0 || this.gone || this.downloading || this.plays) return;
    if (Date.now() - this.hiddenSince < SLEEPS_AFTER) return;
    this.asleep = true;
    // Only a silent one can be playing.
    if (this.silent) this.inTurn(async () => void (this.pausedPlayers = await stopPlaying(this.cdp)));
    this.inTurn(async () => {
      if (!this.asleep) return;
      this.frozenAt = Date.now();
      this.cdp.tell("Page.setWebLifecycleState", { state: "frozen" });
    });
  }

  /** One step with its sound after another: it may wake while what plays is still being stopped. */
  private inTurn(step: () => Promise<unknown>) {
    this.soundSteps++;
    // One that hangs would hold up an update.
    const orLate = () => Promise.race([step(), new Promise<void>((late) => this.life.after(ANSWERS_WITHIN, late))]);
    this.sound = this.sound
      .then(orLate)
      .catch(() => {})
      .then(() => this.soundSteps--);
  }

  wake() {
    this.hiddenSince = Date.now();
    if (!this.asleep) return;
    this.asleep = false;
    this.cdp.tell("Page.setWebLifecycleState", { state: "active" });
    this.inTurn(() => goOnPlaying(this.cdp, this.pausedPlayers.splice(0)));
    if (this.lostSound) this.mendSound(this.frozenAt);
    this.lostSound = false;
  }

  /** Chromium's sound process did, `at` this time. A sleeping page hears of it once it wakes. */
  soundEnded(at: number) {
    if (this.asleep) this.lostSound = true;
    else this.mendSound(at);
  }

  private mendSound(stoodStillAt: number) {
    this.inTurn(async () => {
      const [players] = await Promise.all([cutOff(this.cdp), new Promise<void>((done) => this.life.after(SITES_WITHIN, done))]);
      if (!this.alive || this.gone) return;
      if (this.asleep) return void (this.lostSound = true);
      await resumeContexts(this.cdp, stoodStillAt);
      if (Date.now() - this.mendedAt < MENDS_AGAIN) return;
      this.mendedAt = Date.now();
      await mendPlayers(this.cdp, players);
    });
  }

  /** What another window could not go on from. A dead one has lost it; one that hangs may yet come back. */
  private get holds(): PageState["holds"] {
    if (this.gone && !this.hung) return undefined;
    if (this.claude) return "claude";
    if (this.downloading) return "downloading";
    if (this.plays) return "playing";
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
      ...(!this.gone && contents.isCurrentlyAudible() ? { audible: true as const } : {}),
      ...(holds === undefined ? {} : { holds }),
    };
  }

  /** Only what the interface has not heard yet. */
  tell() {
    this.waits?.();
    this.waits = undefined;
    if (!this.alive) return;
    this.toldAt = Date.now();
    const state = this.state();
    const text = JSON.stringify(state);
    if (text === this.told) return;
    this.told = text;
    this.pages.shell.emit("feresa://browser/state", state);
  }

  /** `tell` for what a page can do without end: now, or soon if it was told just before. */
  changed() {
    if (this.waits !== undefined) return;
    const wait = this.toldAt + TELL_EVERY - Date.now();
    if (wait <= 0) this.tell();
    else this.waits = this.life.after(wait, () => this.tell());
  }

  /** One at a time, and of those that came meanwhile only the newest: a page can name another without end. */
  async fetchIcon(address: string) {
    this.iconOnWay = address;
    if (this.fetchesIcon) return;
    this.fetchesIcon = true;
    while (this.iconOnWay !== undefined && this.alive) {
      const next: string = this.iconOnWay;
      const at = this.shown;
      const icon = await this.iconOf(next).catch(() => undefined);
      if (!this.alive) return;
      if (this.iconOnWay === next) this.iconOnWay = undefined;
      if (this.shown !== at) continue;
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
