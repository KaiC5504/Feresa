import { randomUUID } from "node:crypto";
import { type NativeImage, nativeImage } from "electron";
import type { LookedAsk } from "../src/protocol/LookedAsk";
import type { PageSpot } from "../src/protocol/PageSpot";
import type { OwnerReply } from "../src/protocol/OwnerReply";
import type { LiveDrawn, LiveTold, LiveView, OwnerTouch } from "../src/browser/shell";
import type { PageBox } from "../src/shell/pageBox";
import type { Focus } from "./claude/focus";
import { press } from "./claude/keyboard";
import { IS_ELSEWHERE, typeElsewhere } from "./claude/typing";
import { native } from "./claude/work";
import type { Life } from "./life";
import { type Chooser, Choosers } from "./live/choosers";
import { late } from "./live/everywhere";
import { type Caught, catchFields, caughtField, giveField } from "./live/fields";
import { frameAt } from "./live/frames";
import type { Pages } from "./pages";
import type { OpenPage } from "./pages/page";
import { inPage } from "./pages/watch";
import type { Commands, Shell } from "./shell";
import type { Tools } from "./tools";

/** The least between two pictures. */
const EVERY = 100;
/** Between looks at a page that stands still, which take longer and longer up to the second. */
const [STILL, STILL_LONG] = [60, 400];
const FIELD_EVERY = 300;
/** The first of a hidden window can be lost, and is asked for again. */
const PICTURE_WITHIN = 500;
const WAKES_AFTER = 3;
/** The page may take this long to be drawn at its new size; whatever size it has then is sent. */
const SIZES_WITHIN = 1_500;
/** A page that nobody sees takes in no new size: it is kept going until it has its own again. */
const SIZES_BACK_WITHIN = 800;
/** A dialog of the page or a page that hangs would hold up what comes after. */
const TOUCH_WITHIN = 3_000;
const FRAME_WITHIN = 500;
/** The phone looks anew when its keyboard comes or it was away for a moment, and what a tap opened is still there. */
const OPENED_FOR = 120_000;
/** Of what a page asks. */
const [LONGEST_TITLE, LONGEST_TEXT] = [200, 4_000];

const FITS = 150_000;
const MOST = 1_000_000;
/** Quality and size, tried in turn until a picture is small enough for a phone's connection. */
const STEPS: readonly (readonly [quality: number, size: number])[] = [[75, 1], [60, 1], [45, 1], [40, 0.75], [35, 0.6], [30, 0.45], [20, 0.3]];

/** What is typed into, however deep it lies; "elsewhere" when it is in a frame of another site. */
const FIELD = `(() => {
  let at = document.activeElement;
  for (;;) {
    if (!at) return null;
    if (at.shadowRoot?.activeElement) at = at.shadowRoot.activeElement;
    else if (at.localName === "iframe" || at.localName === "frame") {
      let own;
      try {
        own = at.contentDocument;
      } catch {}
      if (!own) return "elsewhere";
      at = own.activeElement;
    } else break;
  }
  if (at.disabled || at.readOnly) return null;
  if (at.isContentEditable || at.localName === "textarea") return "lines";
  if (at.localName !== "input") return null;
  const kinds = { password: "secret", number: "number", tel: "number", email: "email", url: "url", search: "search" };
  if (kinds[at.type]) return kinds[at.type];
  const modes = { numeric: "number", decimal: "number", tel: "number", email: "email", url: "url", search: "search" };
  return at.type === "text" ? (modes[at.inputMode] ?? "text") : null;
})()`;

type Shown = {
  page: OpenPage;
  view: LiveView;
  drawn: LiveDrawn;
  life: Life;
  since: number;
  /** The phone can take a picture. */
  owed: boolean;
  last?: Buffer;
  /** So many pictures in a row did not come. */
  missed: number;
  step: number;
  /** Something was done to it: it is looked at again at once. */
  hurry(): void;
  told: LiveTold;
  heard: string;
  choosers: Choosers;
  taps: number;
  /** The page asks something new. */
  asked: Set<() => void>;
};

type Opened = { id: string; life: Life } & ({ field: Caught } | { chooser: Chooser; from: Choosers });

function askOf(box: PageBox): LookedAsk {
  const id = `box-${box.id}`;
  const [title, text] = [box.title.slice(0, LONGEST_TITLE), box.text.slice(0, LONGEST_TEXT)];
  if (box.kind === "sign_in") return { id, what: { kind: "sign_in", title, text } };
  const { yes, no } = box;
  const value = box.kind === "prompt" ? { value: (box.value ?? "").slice(0, LONGEST_TEXT) } : {};
  return { id, what: { kind: "words", title, text, yes, ...(no === undefined ? {} : { no }), ...value } };
}

/** Pages as a phone sees them: laid out for its screen, drawn wherever they are, and touched from there. */
export class Live {
  private readonly shown = new Map<string, Shown>();
  /** What the last tap on a page opened. */
  private readonly opened = new Map<OpenPage, Opened>();

  constructor(
    private readonly shell: Shell,
    private readonly pages: Pages,
    private readonly tools: Tools,
    private readonly focus: Focus,
  ) {
    pages.boxes.changed = (page) => {
      const one = this.shown.get(page.id);
      if (one !== undefined) this.asksAnew(one);
    };
  }

  private show(id: string, view: LiveView, drawn: LiveDrawn) {
    const page = this.pages.get(id);
    const before = this.shown.get(id);
    this.tools.setLive(id, { screen: { width: view.width, height: view.height, density: view.scale }, scale: drawn.scale });
    if (before !== undefined && before.page === page && JSON.stringify(before.view) === JSON.stringify(view)) {
      if (before.drawn.pixels !== drawn.pixels) before.since = Date.now();
      before.drawn = drawn;
      return before.hurry();
    }
    before?.life.end();
    page.wake();
    page.staysLive("phone", true);
    const life = page.life.part();
    const one: Shown = {
      page,
      view,
      drawn,
      life,
      since: Date.now(),
      owed: true,
      step: 0,
      missed: 0,
      hurry: () => {},
      told: { id },
      heard: "",
      choosers: new Choosers(page, life, (chooser) => this.opens(one, { chooser, from: one.choosers })),
      taps: 0,
      asked: new Set(),
    };
    this.shown.set(id, one);
    one.life.to(page.contents).on("did-navigate", () => {
      one.told = { id };
      this.asksAnew(one);
    });
    this.asksAnew(one);
    void this.follow(one);
  }

  private end(id: string) {
    const one = this.shown.get(id);
    if (one === undefined) return;
    this.shown.delete(id);
    one.life.end();
    this.pages.popups.endAfar(one.page);
    if (!one.page.alive) return;
    this.tools.setLive(id, undefined);
    this.opened.get(one.page)?.life.after(OPENED_FOR, () => this.shown.has(id) || this.closes(one.page));
    one.page.life.after(SIZES_BACK_WITHIN, () => this.shown.has(id) || one.page.staysLive("phone", false));
  }

  /** For a program that ends: the one after it begins again, once the interface hears `live-over`. */
  endAll() {
    for (const [id, { page }] of [...this.shown]) {
      this.end(id);
      // What `end` leaves for later ends with the program.
      if (page.alive) page.staysLive("phone", false);
    }
  }

  /** Where Claude points, in the page's own pixels. */
  pointed(page: OpenPage, { x, y }: { x: number; y: number }) {
    const one = this.shown.get(page.id);
    if (one === undefined) return;
    const zoom = page.contents.getZoomFactor();
    this.tell(one, { ...one.told, pointer: { x: x * zoom, y: y * zoom } });
  }

  private tell(one: Shown, told: LiveTold) {
    one.told = told;
    const text = JSON.stringify(told);
    if (text === one.heard || one.life.isOver) return;
    one.heard = text;
    this.shell.emit("feresa://browser/live-told", told);
  }

  private asksAnew(one: Shown) {
    const box = this.pages.boxes.asks(one.page);
    const opened = this.opened.get(one.page);
    const ask = box !== undefined ? askOf(box) : opened === undefined ? undefined : { id: opened.id, what: "field" in opened ? opened.field.what : opened.chooser.what };
    const { ask: before, ...rest } = one.told;
    this.tell(one, ask === undefined ? rest : { ...rest, ask });
    if (ask !== undefined && ask.id !== before?.id) for (const heard of [...one.asked]) heard();
  }

  private opens(one: Shown, what: { field: Caught } | { chooser: Chooser; from: Choosers }) {
    const { page } = one;
    this.closes(page);
    const life = page.life.part();
    life.then(() => this.opened.delete(page));
    life.to(page.contents).on("did-navigate", () => this.closes(page));
    // The phone keeps the ids it answered, also when this program begins again.
    this.opened.set(page, { id: `opened-${randomUUID()}`, life, ...what });
    this.asksAnew(one);
  }

  private closes(page: OpenPage, isAnswered = false) {
    const opened = this.opened.get(page);
    if (opened === undefined) return;
    opened.life.end();
    if ("chooser" in opened && !isAnswered) void opened.from.cancel(opened.chooser);
    const one = this.shown.get(page.id);
    if (one !== undefined) this.asksAnew(one);
  }

  private async follow(one: Shown) {
    let still = STILL;
    let lookedAt = 0;
    let sentAt = 0;
    let isHurried = false;
    let wakes = () => {};
    one.hurry = () => {
      isHurried = true;
      wakes();
    };
    while (!one.life.isOver) {
      isHurried = false;
      if (Date.now() - lookedAt >= FIELD_EVERY || still === STILL) {
        lookedAt = Date.now();
        const field = await late(FIELD_EVERY, this.fieldOf(one.page));
        const { field: _, ...rest } = one.told;
        this.tell(one, field == null ? rest : { ...rest, field });
      }
      const hasSent = one.owed && !one.life.isOver && (await this.picture(one).catch(() => false));
      if (hasSent) sentAt = Date.now();
      still = hasSent || isHurried ? STILL : Math.min(still * 1.5, STILL_LONG);
      const wait = Math.max(sentAt + EVERY - Date.now(), one.owed ? still : STILL_LONG);
      if (isHurried) continue;
      await new Promise<void>((resolve) => {
        const timer = setTimeout(resolve, wait);
        wakes = () => {
          clearTimeout(timer);
          setTimeout(resolve, Math.max(0, sentAt + EVERY - Date.now()));
        };
      });
    }
  }

  private async fieldOf({ cdp }: OpenPage): Promise<LiveTold["field"] | null> {
    const own = await inPage<string | null>(cdp, FIELD).catch(() => null);
    if (own !== "elsewhere") return own as LiveTold["field"] | null;
    for (const session of cdp.frames) {
      const there = await cdp.send<{ result: { value?: string } }>("Runtime.evaluate", { expression: FIELD, returnByValue: true }, session).catch(() => undefined);
      const kind = there?.result.value;
      if (kind && kind !== "elsewhere") return kind as LiveTold["field"];
    }
    return null;
  }

  /** Sends how the page looks, if that is new. Electron's own picture comes from a minimised and a hidden window too. */
  private async picture(one: Shown): Promise<boolean> {
    const { page, view } = one;
    const image = await late(PICTURE_WITHIN, page.contents.capturePage(undefined, { stayHidden: true }));
    if (one.life.isOver) return false;
    if (image === undefined || image.isEmpty()) {
      if (++one.missed % WAKES_AFTER === 0) this.wakeWindow();
      return false;
    }
    one.missed = 0;
    const { width, height } = image.getSize();
    // Rounded to the window's own measure, a side can be a little off.
    const pixels = one.drawn.pixels ?? view.scale;
    const isWhole = Math.abs(width - view.width * pixels) <= 4 && Math.abs(height - view.height * pixels) <= 4;
    if (!isWhole && Date.now() - one.since < SIZES_WITHIN) return false;
    this.pages.popups.hasDrawn(page);
    const bitmap = image.toBitmap();
    if (one.last?.equals(bitmap)) return false;
    // The bitmap is in sRGB, and the picture itself in the colours of the monitor's profile.
    const data = jpegOf(nativeImage.createFromBitmap(bitmap, { width, height }), one);
    if (data === undefined) return false;
    one.last = bitmap;
    one.owed = false;
    this.shell.emit("feresa://browser/live", {
      id: page.id,
      width: view.width,
      height: (height * view.width) / width,
      data: data.toString("base64"),
    });
    return true;
  }

  /** Chromium can leave a window asleep that came out of the tray behind others, though it is to be kept awake. */
  private wakeWindow() {
    const { window } = this.shell;
    if (window === undefined || window.isDestroyed()) return;
    window.webContents.setBackgroundThrottling(true);
    window.webContents.setBackgroundThrottling(false);
  }

  private async touch(id: string, touch: OwnerTouch) {
    const one = this.shown.get(id);
    if (one === undefined) throw new Error("The page is not shown on the iPhone.");
    const { page } = one;
    // It would hear of it only once its message is answered.
    if (touch.deed !== "answer" && this.pages.boxes.stops(page)) return;
    let heard = () => {};
    const asks = new Promise<void>((resolve) => (heard = resolve));
    one.asked.add(heard);
    try {
      // What makes the page ask something is done only once that is answered.
      await Promise.race([late(TOUCH_WITHIN, this.does(one, touch)), asks]);
    } finally {
      one.asked.delete(heard);
      page.pressedAfar = false;
      one.hurry();
    }
  }

  private async answer(one: Shown, ask: string, reply: OwnerReply) {
    const { page } = one;
    const opened = this.opened.get(page);
    const box = this.pages.boxes.asks(page);
    if (box !== undefined && ask === `box-${box.id}`) {
      const [accept, value] = [reply.reply !== "no", box.kind === "prompt" ? { text: box.value ?? "" } : {}];
      const given = reply.reply === "text" ? { text: reply.text } : reply.reply === "sign_in" ? { user: reply.user, password: reply.password } : value;
      // `if (confirm()) input.click()` opens its file dialog now.
      if (accept) one.choosers.expect();
      return this.pages.boxes.answer(box.id, { accept, ...given });
    }
    if (opened === undefined || ask !== opened.id) {
      if (reply.reply === "no" || reply.reply === "yes") return;
      throw new Error("The page does not ask for this any more.");
    }
    const isGiven = "chooser" in opened && reply.reply === "files" && reply.paths.length > 0;
    this.closes(page, isGiven);
    if (isGiven) return one.choosers.give(opened.chooser, reply.paths, one.drawn.scale);
    if ("field" in opened && (reply.reply === "pick" || reply.reply === "picks" || reply.reply === "text")) return giveField(page.cdp, opened.field, reply);
  }

  private async does(one: Shown, touch: OwnerTouch) {
    const { page, drawn } = one;
    const { cdp, contents } = page;
    switch (touch.deed) {
      case "answer":
        return this.answer(one, touch.ask, touch.reply);
      case "tap":
        return this.tap(one, touch);
      case "scroll": {
        const { x, y, session } = await this.placeOf(one, touch);
        // The place is taken on the page's drawing, and the way in the window's own pixels.
        await cdp.send("Input.dispatchMouseEvent", { type: "mouseWheel", x, y, deltaX: -touch.dx * drawn.shrinks, deltaY: -touch.dy * drawn.shrinks }, session);
        return;
      }
      case "type": {
        const isElsewhere = await inPage<boolean>(cdp, IS_ELSEWHERE);
        return isElsewhere ? typeElsewhere(cdp, touch.text) : contents.insertText(touch.text);
      }
      case "press": {
        const [down] = native.claudeKeys({ enter: "Enter", backspace: "Backspace", tab: "Tab", escape: "Escape" }[touch.key]);
        return press(contents, down);
      }
    }
  }

  /** Where to press, in the measure of whoever takes it: the page as it is drawn, or a frame of another site in it. */
  private async placeOf({ page, drawn }: Shown, { x, y }: PageSpot): Promise<PageSpot & { session?: string }> {
    const zoom = page.contents.getZoomFactor();
    const within = await late(FRAME_WITHIN, frameAt(page.cdp, x / zoom, y / zoom).catch(() => undefined));
    if (within === undefined) return { x: x * drawn.scale, y: y * drawn.scale };
    return { session: within.session, x: within.x * zoom, y: within.y * zoom };
  }

  /** By the mouse: Chromium puts the click of a touch elsewhere in a page that is drawn smaller. */
  private async tap(one: Shown, at: PageSpot) {
    const { page } = one;
    const { cdp } = page;
    const tap = ++one.taps;
    this.closes(page);
    const { x, y, session } = await this.placeOf(one, at);
    const mouse = (type: string, buttons: number) =>
      cdp.send<void>("Input.dispatchMouseEvent", { type, x, y, buttons, button: type === "mouseMoved" ? "none" : "left", clickCount: type === "mouseMoved" ? 0 : 1 }, session);
    await mouse("mouseMoved", 0);
    await catchFields(cdp);
    one.choosers.expect();
    page.pressedAfar = true;
    await this.focus.kept(
      page,
      () => mouse("mousePressed", 1),
      () => mouse("mouseReleased", 0),
    );
    const field = await caughtField(cdp);
    if (field !== undefined && tap === one.taps && !one.life.isOver) this.opens(one, { field });
  }

  readonly commands: Commands = {
    browser_live_view: ({ id, view, drawn }: { id: string; view: LiveView | null; drawn?: LiveDrawn }) => {
      if (view === null) return this.end(id);
      if (drawn !== undefined) return this.show(id, view, drawn);
      const page = this.pages.get(id);
      this.pages.popups.showAfar(page, view, (drawn) => this.show(id, view, drawn));
    },
    browser_live_seen: ({ id }: { id: string }) => {
      const one = this.shown.get(id);
      if (one === undefined) return;
      one.owed = true;
      one.hurry();
    },
    browser_touch: ({ id, touch }: { id: string; touch: OwnerTouch }) => this.touch(id, touch),
  };
}

function jpegOf(image: NativeImage, one: Pick<Shown, "step">): Buffer | undefined {
  const { width } = image.getSize();
  const at = (step: number) => {
    const [quality, size] = STEPS[step]!;
    return (size === 1 ? image : image.resize({ width: Math.round(width * size), quality: "good" })).toJPEG(quality);
  };
  let data = at(one.step);
  while (data.length > FITS && one.step < STEPS.length - 1) data = at(++one.step);
  // A calmer picture after it may take more again.
  if (data.length < FITS / 2 && one.step > 0) one.step--;
  return data.length > MOST ? undefined : data;
}
