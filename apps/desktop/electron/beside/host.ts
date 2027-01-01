import { randomUUID } from "node:crypto";
import { createServer, type Server } from "node:net";
import { setTimeout as sleep } from "node:timers/promises";
import { app, type BrowserWindow, type Event, type Input, webContents } from "electron";
import type { Hole, Rect } from "../../src/browser/shell";
import type { Cursor } from "../../src/shell/inPlace";
import { nativeAs } from "../native";
import type { Pages } from "../pages";
import type { Shell } from "../shell";
import { type Key, keyOf, press } from "./keys";
import { Line } from "./line";
import { type Call, type Given, PIPE, type Shows, type Switch, type Switched } from "./said";
import { isSame, storedOf } from "./stored";

interface Native {
  cutWindow(window: number, area: Rect, holes: Hole[]): boolean;
  cloakWindow(window: number, isCloaked: boolean): boolean;
  ownWindow(window: number, owner: number): void;
  followWindow(window: number, under: number): void;
  letFront(pid: number): void;
}

const native = nativeAs<Native>();
/** Only the interface here hears these. */
const OWN = new Set(["feresa://browser/focus", "feresa://browser/box"]);
/** A window that nobody sees may draw nothing. */
const LAID_WITHIN = 150;
/** A window that comes back from the taskbar gets its edges only after it is shown, and they move what it draws. */
const EDGES_WITHIN = [50, 200, 600];

/** The new window reads what is typed here in a pause of this length, and waits so long for one. */
const PAUSE = 300;
const PAUSES_WITHIN = 3_000;

const isAlike = (one: unknown, other: unknown) => JSON.stringify(one) === JSON.stringify(other);

function common(one: Rect, other: Rect): Rect {
  const [x, y] = [Math.max(one.x, other.x), Math.max(one.y, other.y)];
  return {
    x,
    y,
    width: Math.max(0, Math.min(one.x + one.width, other.x + other.width) - x),
    height: Math.max(0, Math.min(one.y + one.height, other.y + other.height) - y),
  };
}

/**
 * An update that replaces the window leaves the web pages here, as they are. This window then belongs to the new one, lies
 * over it, shows nothing but the page in front, and does what the new one asks of the pages.
 */
export class PagesHost {
  private readonly pipe = `feresa-pages-${randomUUID()}`;
  private readonly server: Server;
  private line: Line | undefined;
  private given: Given | undefined;
  private owner: number | undefined;
  private wanted: Shows = { id: null, holes: [] };
  private laid: Shows | undefined;
  private laying: Promise<void> | undefined;
  private scale = 1;
  private isSeen = true;
  /** The interface here was zoomed after it was laid. */
  private isZoomed = false;
  private isEnding = false;
  private again: ReturnType<typeof setTimeout> | undefined;
  private typedAt = 0;
  /** Keys that the interface here is not to take any more, until it is known whose they are. */
  private held: Key[] | undefined;
  private isLeft = false;
  /** The update has yet to say whether the new window is up. */
  private isStarting = true;
  private isGone = false;

  /** `onOwned` ends what the new window has of its own now. */
  constructor(
    private readonly shell: Shell,
    private readonly pages: Pages,
    private readonly onOwned: () => void,
  ) {
    this.server = createServer((socket) => {
      // One window only, the one that this one started and told the name.
      this.server.close();
      this.line = new Line(socket, shell.life, (name, args) => this.hears(name, args));
      void this.line.closed.then(() => {
        this.isGone = true;
        if (this.owner === undefined) this.giveBack();
        else if (!this.isStarting) this.end(false);
      });
    });
    shell.life.to(this.window.webContents).on("before-input-event", this.typed);
  }

  private readonly typed = (event: Event, input: Input) => {
    this.typedAt = Date.now();
    const key = this.held && keyOf(input);
    if (key === undefined) return;
    event.preventDefault();
    if (this.isLeft) this.line?.tell("typed", key);
    else this.held!.push(key);
  };

  private giveBack() {
    const { held } = this;
    if (held === undefined || this.isLeft) return;
    this.held = undefined;
    void press(this.window.webContents, held);
  }

  /** The update has put its programs in for good, or has taken them back. */
  settled() {
    this.isStarting = false;
    if (this.isGone) this.end(false);
  }

  /** The pages went with it, and open anew in the new window. */
  interfaceGone() {
    this.pages.interfaceGone();
    // The new one may still wait for an answer from here.
    this.line?.socket.destroy();
  }

  async listen(): Promise<string> {
    await new Promise<void>((resolve, reject) => {
      this.server.once("error", reject);
      this.server.listen(`${PIPE}${this.pipe}`, resolve);
    });
    return this.pipe;
  }

  /** The new window has taken over, and the pages are still here. */
  get isHosting() {
    return this.owner !== undefined;
  }

  close() {
    this.window.webContents.off("before-input-event", this.typed);
    this.giveBack();
    this.server.close();
    this.line?.socket.destroy();
  }

  private get window(): BrowserWindow {
    const { window } = this.shell;
    if (window === undefined || window.isDestroyed()) throw new Error("The window with this page has closed.");
    return window;
  }

  private get handle() {
    return Number(this.window.getNativeWindowHandle().readBigInt64LE());
  }

  private inside<T>(work: string): Promise<T> {
    return this.window.webContents.executeJavaScript(work) as Promise<T>;
  }

  /** Asks the interface here, of which nothing but the pages is left. */
  private call<T>(method: string, args: unknown[]): Promise<T> {
    return this.inside<T>(`feresaInterface.pages(${JSON.stringify(method)}, ${JSON.stringify(args)})`);
  }

  private hears(name: string, args: never): unknown {
    switch (name) {
      case "given":
        return this.give();
      case "switch":
        return this.switch(args);
      case "shows":
        return this.show(args);
      case "call": {
        const { method, args: given }: Call = args;
        const done = this.call(method, given);
        return method === "zoomWindow" ? done.then(() => this.layAnew()) : done;
      }
      case "focus":
        return this.focus(args);
      case "follow":
        return this.follow(args);
      case "end":
        return this.end((args as { isReplaced: boolean }).isReplaced);
      default:
        throw new Error(`This window knows no ${name}.`);
    }
  }

  private async give(): Promise<Given> {
    await this.inside("feresaInterface.keepNow()");
    const [stored, [carried, typed]] = await Promise.all([
      storedOf(this.window.webContents),
      this.inside<[string, string]>("[feresaInterface.carried(), feresaInterface.typed()]"),
    ]);
    return (this.given = { stored, carried, typed });
  }

  private async switch(to: Switch): Promise<Switched> {
    const wereHeld = this.held !== undefined;
    for (const until = Date.now() + PAUSES_WITHIN; !wereHeld && Date.now() - this.typedAt < PAUSE && Date.now() < until; ) await sleep(20);
    this.held ??= [];
    try {
      const { given } = this;
      const again = wereHeld ? undefined : await this.give();
      if (again === undefined || (given?.typed === again.typed && isSame(given.stored, again.stored))) return await this.leave(to);
      // Without a pause nothing would ever be the same. What is typed while the new window starts for the last time
      // stays held, and goes there after the rest.
      if (!to.isLast) this.giveBack();
      return { again };
    } catch (error) {
      if (this.owner === undefined) this.giveBack();
      throw error;
    }
  }

  private async leave({ window: owner, pid, shows }: Switch): Promise<Switched> {
    const { window, handle } = this;
    const [scale, cursor] = await this.inside<[number, Cursor | null]>("[devicePixelRatio, feresaInterface.cursor() ?? null]");
    this.scale = scale;
    const isInFront = window.isFocused();
    const isInPage = webContents.getFocusedWebContents() !== window.webContents;
    native.ownWindow(handle, owner);
    this.owner = owner;
    this.wanted = shows;
    if (shows.id !== null && shows.area !== undefined) this.cut(shows.area, shows.holes);
    else native.cloakWindow(handle, true);
    window.setSkipTaskbar(true);
    // The new window keeps to its own, and the edges around the two can differ by a few pixels.
    window.setMinimumSize(0, 0);
    this.onOwned();
    this.shell.overheard = (event, payload) => {
      if (event.startsWith("feresa://browser/") && !OWN.has(event)) this.line?.tell("event", { event, payload });
    };
    const heard = this.shell.life.to(window);
    heard.on("focus", () => this.line?.tell("focused", { is: true }));
    heard.on("blur", () => this.line?.tell("focused", { is: false }));
    // The interface here ends only now that nobody sees it any more.
    await this.inside("feresaInterface.leavePages()");
    for (const page of this.pages.all()) if (page.alive) this.shell.emit("feresa://browser/state", page.state());
    // The new window may not have heard what the pages ask the owner.
    this.pages.asking.tellAgain();
    for (const key of this.held ?? []) this.line?.tell("typed", key);
    this.isLeft = true;
    if (isInFront) this.line?.tell("focused", { is: isInPage });
    if (isInFront && !isInPage) native.letFront(pid);
    void this.lay();
    return { takesFocus: isInFront && !isInPage, pid: process.pid, cursor };
  }

  private cut(area: Rect, holes: Hole[]) {
    const { scale } = this;
    const scaled = ({ x, y, width, height }: Rect) => {
      const [left, top] = [Math.round(x * scale), Math.round(y * scale)];
      return { x: left, y: top, width: Math.round((x + width) * scale) - left, height: Math.round((y + height) * scale) - top };
    };
    const over = holes.map((hole) => ({ ...scaled(hole), radius: Math.round(hole.radius * scale) }));
    native.cutWindow(this.handle, scaled(area), over);
  }

  private show(shows: Shows): Promise<void> {
    this.wanted = shows;
    return this.lay();
  }

  private layAnew() {
    this.isZoomed = true;
    return this.show({ ...this.wanted });
  }

  private lay(): Promise<void> {
    this.laying ??= this.layAll().finally(() => {
      this.laying = undefined;
    });
    return this.laying;
  }

  private async layAll() {
    while (this.wanted !== this.laid) {
      const [to, from] = [this.wanted, this.laid];
      await this.layOne(to, from);
      this.laid = to;
    }
  }

  private async layOne(to: Shows, from: Shows | undefined) {
    const { area } = to;
    if (to.id === null || area === undefined) {
      native.cloakWindow(this.handle, true);
      await this.call("place", [null]);
      return;
    }
    if (to.id !== from?.id || !isAlike(area, from.area) || this.isZoomed) {
      this.isZoomed = false;
      // What is no part of the page any more goes first, and what is new comes once the page is drawn there.
      if (from?.area !== undefined && from.id !== null) this.cut(common(from.area, area), to.holes);
      this.scale = await this.inside<number>(`feresaInterface.pages("place", ${JSON.stringify([to.id, area])}).then(() => new Promise((done) => {
        const drawn = () => done(devicePixelRatio);
        requestAnimationFrame(() => requestAnimationFrame(drawn));
        setTimeout(drawn, ${LAID_WITHIN});
      }))`);
    }
    this.cut(area, to.holes);
    if (this.isSeen && this.wanted.id !== null) native.cloakWindow(this.handle, false);
  }

  /** `isInFront`: Feresa has the keyboard, so the page may take it. */
  private async focus({ id, isInFront, pid }: { id: string | null; isInFront: boolean; pid: number }): Promise<{ hadFocus: boolean }> {
    const { window } = this;
    const hadFocus = window.isFocused();
    if (id !== null && isInFront && !hadFocus && !this.shell.noFocus) window.focus();
    await this.call("focus", [id]);
    if (id === null && hadFocus) native.letFront(pid);
    return { hadFocus };
  }

  /** The new window has moved, has another size, or is hidden or back. */
  private follow({ isSeen }: { isSeen: boolean }) {
    this.isSeen = isSeen;
    clearTimeout(this.again);
    if (this.owner === undefined) return;
    if (isSeen) this.align([...EDGES_WITHIN]);
    else native.cloakWindow(this.handle, true);
  }

  private align(later: number[]) {
    if (this.isEnding || this.window.isDestroyed()) return;
    native.followWindow(this.handle, this.owner!);
    const next = later.shift();
    if (next !== undefined) this.again = setTimeout(() => void this.alignScaled(later), next);
    // Chromium gives a window of another size its whole shape back.
    const { laid } = this;
    if (laid?.id == null || laid.area === undefined) return;
    this.cut(laid.area, laid.holes);
    if (this.wanted.id !== null) native.cloakWindow(this.handle, false);
  }

  /** It can have come to a screen with another scale. */
  private async alignScaled(later: number[]) {
    const { again } = this;
    const scale = await this.inside<number>("devicePixelRatio").catch(() => this.scale);
    // Another move aligns by itself.
    if (this.again !== again || !this.isSeen) return;
    this.scale = scale;
    this.align(later);
  }

  /** The owner closes the page's window by a key, and means Feresa's. */
  closes() {
    this.line?.tell("close");
  }

  /** `isReplaced`: the new window goes on with what the pages held. */
  private end(isReplaced: boolean) {
    if (this.isEnding) return;
    this.isEnding = true;
    this.shell.isReplaced = isReplaced;
    app.quit();
  }
}
