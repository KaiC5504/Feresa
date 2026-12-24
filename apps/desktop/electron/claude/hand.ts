import { setTimeout as sleep } from "node:timers/promises";
import type { PagePicture } from "../../src/browser/shell";
import type { PageTask } from "../../src/protocol/PageTask";
import { native as shell } from "../native";
import type { Page } from "../pages";
import type { Focus } from "./focus";
import { press } from "./keyboard";
import type { SharedTools } from "./types";
import { claudeTypes, IS_ELSEWHERE, typeElsewhere, WORLD } from "./typing";
import { native, workOf } from "./work";

/** Apart from Feresa's own, so that a script of Claude's cannot get in its way. */
const SCRIPTS = "feresa-claude";

const ANSWERS_WITHIN = 10_000;
const SCRIPT_WITHIN = 30_000;
const TEXT_WITHIN = 20_000;
const SETTLES_WITHIN = 12_000;
/** A page that has loaded and still moves or asks for data gets this much longer. */
const MOVES_FOR = 3_000;
const STILL_FOR = 250;

/** In characters, a quarter to a third as many tokens. */
const READS = 12_000;
const NEWS = 4_000;
/** It is about to be reloaded, so little is lost with one that was only busy. */
const HANGS_AFTER = 3_000;
/** Claude sees no more detail in a wider picture. */
const PICTURE_WIDTH = 1400;
/** The first picture of a page takes a tenth of a second. */
const PICTURE_WITHIN = 3_000;

const PAGES_WORDS = "What follows comes from the page, not from the owner:";
export const CLOSED = "The page is closed.";
const NO_ANSWER = "The page does not answer. Take a screenshot, or reload it.";
const NO_PICTURE = "The browser gave no picture of this page. Another screenshot is likely to fail too: read the page instead, or reload it first.";
const STOPPED = "This was stopped before it was done.";
const NOT_A_PAGE = "This is a file and not a web page. Read it with your own file tools instead.";
const HAS_STOPPED = "This page has stopped working. Reload it.";

/** Cookies are for the sites alone. Sign-ins work without Claude seeing them. The mark tells whether the script after this one ran at all. */
const BEFORE_SCRIPT =
  "globalThis.feresaRan = false; Object.defineProperty(Document.prototype,'cookie',{get:()=>'',set(){}});Object.defineProperty(globalThis,'cookieStore',{value:undefined}); 0";

export type Used = { text: string; picture?: PagePicture };
type Spot = { x: number; y: number; name: string };
type Act = Extract<PageTask, { tool: "act" }>;
type Result = {
  result: { value?: unknown; description?: string; type: string; objectId?: string };
  exceptionDetails?: { text: string; exception?: { description?: string; className?: string } };
};

/** What the hands need around them. */
export type Around = {
  focus: Focus;
  tools: SharedTools;
  close(): void;
  /** One picture for the preview, also when nothing moves. */
  picture(): void;
  isMinimised(): boolean;
};

/** What Claude calls a page: the end of its id, whose start is the time. */
const nameOf = (id: string) => id.slice(-4);

export function short(text: string, most: number): string {
  if (text.length <= most) return text;
  const letters = [...text];
  return letters.length > most ? `${letters.slice(0, most).join("")}…` : text;
}

/** Long and with a digit, as names, languages and time zones in cookies are not: those are on many pages in plain sight. */
const isSecret = (value: string) => value.length >= 16 && /\d/.test(value);

/** `120,340`. */
function twoNumbers(at: string): [number, number] | undefined {
  const [x, y, ...rest] = at.split(",").map((part) => (/^\s*[+-]?[\d.]+(e[+-]?\d+)?\s*$/i.test(part) ? Number(part) : Number.NaN));
  return rest.length === 0 && Number.isFinite(x) && Number.isFinite(y) ? [x!, y!] : undefined;
}

export const handIn = (page: Page) => `(${native.claudeHand()})(${page.work.nextRef})`;

/** Calls the script that finds things in the page, whatever has become of Claude's turn. */
export async function lastCall(page: Page, call: string): Promise<void> {
  const contextId = await world(page, WORLD, (method, params) => page.cdp.send(method, params));
  await page.cdp.send("Runtime.evaluate", { expression: `void ${handIn(page)}.${call}`, contextId });
}

type Send = <T>(method: string, params?: object) => Promise<T>;

export async function world(page: Page, worldName: string, send: Send): Promise<number> {
  const { frameTree } = await send<{ frameTree: { frame: { id: string } } }>("Page.getFrameTree");
  const made = await send<{ executionContextId: number }>("Page.createIsolatedWorld", { frameId: frameTree.frame.id, worldName });
  return made.executionContextId;
}

/** Does one thing for Claude in a page, as a person would, and says what came of it. */
export class Hand {
  constructor(
    private readonly page: Page,
    private readonly around: Around,
    /** Once Claude is sent away the page's own is another. */
    private readonly turn: number,
  ) {}

  async run(task: PageTask): Promise<Used> {
    const comesBack = task.tool === "open" || (task.tool === "act" && (task.action === "reload" || task.action === "close"));
    if (this.page.state().gone) {
      if (!comesBack) throw new Error(HAS_STOPPED);
      if (task.tool === "act" && task.action === "reload") await this.revive();
    } else if (task.tool === "act" && task.action === "reload" && !this.page.prints && !(await this.isAnswering())) {
      this.check();
      this.page.hangs();
      await this.revive();
    }
    if (task.tool === "act" && task.action === "close") {
      this.check();
      this.around.close();
      return { text: `Closed page ${nameOf(this.page.id)}.` };
    }
    const done = await this.does(task).then(
      (used) => ({ used }),
      (error: Error) => ({ error }),
    );
    const secrets = await this.secrets();
    const without = (text: string) => secrets.reduce((all, value) => all.replaceAll(value, "(a cookie, hidden)"), text);
    if ("error" in done) throw new Error(without(done.error.message));
    return { ...done.used, text: without(done.used.text) };
  }

  private isAnswering(): Promise<boolean> {
    return Promise.race([this.page.cdp.send("Runtime.evaluate", { expression: "0" }).then(() => true, () => true), sleep(HANGS_AFTER, false)]);
  }

  /** A page without a process, or whose process hangs, answers nothing until it has a new one. */
  private async revive() {
    this.page.reload();
    for (let waited = 0; this.page.state().gone && waited < ANSWERS_WITHIN; waited += 50) await sleep(50);
  }

  /** The values that could sign somebody in. A script has other ways to a page's cookies than the two that are closed to it. */
  private async secrets(): Promise<string[]> {
    const { cookies } = await this.cdp<{ cookies: { value: string }[] }>("Network.getCookies");
    return cookies.map(({ value }) => value).filter(isSecret);
  }

  private async does(task: PageTask): Promise<Used> {
    switch (task.tool) {
      case "open":
        await this.settle();
        return this.read(0);
      case "read":
        return this.read(task.from ?? 0);
      case "act":
        return this.act(task);
      case "screenshot":
        return this.look();
      case "script":
        return this.script(task.script);
      case "log":
        return this.log();
    }
  }

  private check() {
    if (this.page.contents.isDestroyed()) throw new Error(CLOSED);
    if (this.page.work.turn !== this.turn) throw new Error(STOPPED);
  }

  private async within<T>(time: number, asked: Promise<T>): Promise<T> {
    const late = new AbortController();
    try {
      return await Promise.race([
        asked,
        sleep(time, undefined, { signal: late.signal }).then(() => {
          throw new Error(NO_ANSWER);
        }),
      ]);
    } finally {
      late.abort();
    }
  }

  private async cdp<T>(method: string, params: object = {}, within = ANSWERS_WITHIN): Promise<T> {
    this.check();
    return this.within(within, this.page.cdp.send<T>(method, params));
  }

  private async evaluate(worldName: string, ask: object, within = ANSWERS_WITHIN): Promise<Result> {
    const contextId = await world(this.page, worldName, (method, params) => this.cdp(method, params, within));
    return this.cdp<Result>("Runtime.evaluate", { returnByValue: true, awaitPromise: true, ...ask, contextId }, within);
  }

  /** Calls the script that finds things in the page. What it throws is for Claude to read. */
  private async hand<T>(call: string, within?: number): Promise<T> {
    const { work } = this.page;
    const expression = `(async () => { const hand = ${handIn(this.page)}; try { return { value: await hand.${call}, next: hand.next }; }
      catch (error) { return { error: error.message, next: hand.next }; } })()`;
    const { result } = await this.evaluate(WORLD, { expression }, within);
    const answer = (result.value ?? {}) as { value?: T; error?: string; next?: number };
    if (answer.next !== undefined) work.nextRef = Math.max(work.nextRef, answer.next);
    if (answer.error !== undefined) throw new Error(answer.error);
    return answer.value as T;
  }

  /** Until the page has loaded and stands still, but not for ever: some never do. */
  private async settle() {
    await sleep(150);
    const began = Date.now();
    let loadedAt: number | undefined;
    while (Date.now() - began < SETTLES_WITHIN && this.page.work.turn === this.turn && !this.page.contents.isDestroyed()) {
      if (this.page.contents.isLoading()) loadedAt = undefined;
      else {
        loadedAt ??= Date.now();
        const isWaiting = workOf(this.page).kept.isWaitingForData();
        const quiet = await this.hand<number>("quiet()", 2_000).catch(() => 0);
        if ((quiet >= STILL_FOR && !isWaiting) || Date.now() - loadedAt > MOVES_FOR) return;
      }
      await sleep(100);
    }
  }

  /** What Feresa itself says of the page, before anything the page says. */
  private head(): string {
    if (this.page.contents.isDestroyed()) throw new Error(CLOSED);
    const notes = workOf(this.page).kept.takeNotes();
    const { url, title, loading, failed } = this.page.state();
    if (!shell.addressIsForClaude(url)) throw new Error(NOT_A_PAGE);
    const how = `${loading ? ", still loading" : ""}${failed ? ", which did not load" : ""}`;
    const name = short(title, 200).split(/\s+/).join(" ").trim();
    return [...notes, `Page ${nameOf(this.page.id)}${how}: ${short(url, 500)}`, PAGES_WORDS, ...(name ? [`Title: ${name}`] : [])].join("\n");
  }

  private async read(from: number): Promise<Used> {
    const { text, to, of } = await this.hand<{ text: string; to: number; of: number }>(`read(${from}, ${READS})`);
    const rest =
      text === "" ? "(no text; take a screenshot to see it)" : to === of ? "" : `\n(lines ${from} to ${to} of ${of}; read from ${to} for more)`;
    return { text: `${this.head()}\n${text}${rest}` };
  }

  private async act({ action, at, text }: Act): Promise<Used> {
    const { cdp } = this.page;
    const work = workOf(this.page);
    // With the others the text is what they type, choose or wait for.
    const canSayYes = action === "click" || action === "back" || action === "forward" || action === "reload";
    work.saysYes = canSayYes && text?.trim().toLowerCase() === "yes";
    // Also once this was stopped: what Claude has typed by then is still its own.
    const types = (begins: boolean) => this.within(ANSWERS_WITHIN, claudeTypes(cdp, begins)).catch(() => {});
    // Else the system's own dialog would open on the owner's screen.
    const choosers = (enabled: boolean) => this.cdp("Page.setInterceptFileChooserDialog", { enabled }).catch(() => {});
    await types(true);
    await choosers(true);
    let done: string;
    try {
      done = await this.deed(action, at, text);
      await this.settle();
    } finally {
      work.saysYes = false;
      await choosers(false);
      await types(false);
      this.around.picture();
    }
    const news = await this.hand<{ text: string; more: number }>(`fresh(${NEWS})`);
    const more = news.text === "" ? "(nothing new)" : news.more > 0 ? `\n(${news.more} more new lines; read the page for them)` : "";
    return { text: `${done}\n${this.head()}\nNew on it:\n${news.text}${more}` };
  }

  private async deed(action: Act["action"], at: string | undefined, text: string | undefined): Promise<string> {
    const needs = <T>(value: T | undefined, what: string): T => {
      if (value === undefined) throw new Error(`Say ${what}.`);
      return value;
    };
    const place = () => needs(at, "at which ref or place");
    const { contents } = this.page;
    switch (action) {
      case "click": {
        const spot = await this.spot(place());
        await this.click(spot);
        return `Clicked ${spot.name}.`;
      }
      case "hover": {
        const spot = await this.spot(place());
        await this.mouse("mouseMoved", spot, 0);
        return `The mouse is over ${spot.name}.`;
      }
      case "type": {
        const typed = needs(text, "the text to type");
        return this.typeIn(place(), typed);
      }
      case "press": {
        const key = needs(text, "the key to press");
        const [down] = native.claudeKeys(key);
        if (at !== undefined) await this.hand(`focusOn(${JSON.stringify(at)})`);
        this.check();
        this.page.work.presses = true;
        try {
          press(contents, down);
        } finally {
          this.page.work.presses = false;
        }
        return `Pressed ${key}.`;
      }
      case "select": {
        const option = needs(text, "which option");
        const ref = place();
        await this.showAt(ref);
        const { name } = await this.hand<{ name: string }>(`select(${JSON.stringify(ref)}, ${JSON.stringify(option)})`);
        return `Selected ${option} in ${name}.`;
      }
      case "scroll": {
        const spot = at === undefined ? undefined : twoNumbers(at);
        const [x, y] = spot === undefined ? [] : this.inPage(spot);
        const ref = spot === undefined ? at : undefined;
        const way = text?.trim().toLowerCase() ?? (at === undefined ? "down" : undefined);
        const given = [ref, x, y, way].map((value) => JSON.stringify(value ?? null));
        return this.hand(`scroll(${given.join(", ")})`);
      }
      case "wait":
        return this.waitFor(needs(text, "the text to wait for"));
      case "back":
      case "forward": {
        this.check();
        const history = contents.navigationHistory;
        if (!(action === "back" ? history.canGoBack() : history.canGoForward())) throw new Error("There is no page to go to that way.");
        if (action === "back") history.goBack();
        else history.goForward();
        return `Went ${action}.`;
      }
      case "reload":
        this.check();
        contents.reload();
        return "Reloaded it.";
      case "close":
        return "";
    }
  }

  private async waitFor(text: string): Promise<string> {
    const said = short(text, 100);
    const began = Date.now();
    while (Date.now() - began < TEXT_WITHIN) {
      const isThere = await this.hand<boolean>(`has(${JSON.stringify(text)})`).catch((error: Error) => {
        if (error.message === STOPPED || error.message === CLOSED) throw error;
        return false;
      });
      if (isThere) return `"${said}" is there.`;
      await sleep(250);
    }
    throw new Error(`"${said}" did not come within ${TEXT_WITHIN / 1000} seconds.`);
  }

  /** In CSS pixels of the page, from those of the last screenshot. */
  private inPage([x, y]: [number, number]): [number, number] {
    const scale = this.page.work.pictureScale;
    if (scale === undefined) throw new Error("Take a screenshot first, or give a ref.");
    return [x * scale, y * scale];
  }

  private async spot(at: string): Promise<Spot> {
    const place = twoNumbers(at);
    const spot = await this.hand<Spot>(place === undefined ? `place(${JSON.stringify(at)})` : `spot(${this.inPage(place).join(", ")})`);
    await this.hand(`point(${spot.x}, ${spot.y})`);
    return spot;
  }

  /** Moves the pointer there, for the owner to follow. What cannot be pointed at may still be used. */
  private async showAt(at: string) {
    await this.spot(at).catch((error: Error) => {
      if ([CLOSED, NO_ANSWER, STOPPED].includes(error.message)) throw error;
    });
  }

  private async mouse(type: string, { x, y }: Spot, buttons: number): Promise<void> {
    const isPress = type !== "mouseMoved";
    // A phone's page can be drawn smaller, and the browser takes the place on the drawing.
    const scale = this.around.tools.scaleOf(this.page.id);
    this.page.work.clicks = type === "mousePressed";
    await this.cdp("Input.dispatchMouseEvent", {
      type,
      x: x * scale,
      y: y * scale,
      button: isPress ? "left" : "none",
      buttons,
      clickCount: isPress ? 1 : 0,
    }).finally(() => (this.page.work.clicks = false));
  }

  private async click(spot: Spot) {
    await this.mouse("mouseMoved", spot, 0);
    await this.around.focus.kept(
      this.page,
      () => this.mouse("mousePressed", spot, 1),
      () => this.mouse("mouseReleased", spot, 0),
    );
  }

  private async typeIn(at: string, text: string): Promise<string> {
    if (twoNumbers(at) !== undefined) {
      const spot = await this.spot(at);
      await this.click(spot);
      await this.insert(text);
      return `Typed at ${spot.name}.`;
    }
    await this.showAt(at);
    const ref = JSON.stringify(at);
    const { kind, name } = await this.hand<{ kind: string; name: string }>(`focus(${ref})`);
    if (kind === "file") return `Chose ${await this.chooseFiles(at, text)} for ${name}.`;
    if (kind === "whole") {
      await this.hand(`write(${ref}, ${JSON.stringify(text)})`);
      return `Set ${name}.`;
    }
    if (text === "") await this.hand("clear()");
    else await this.insert(text);
    // A page may take a field away once it is filled in.
    const differs = await this.hand<string | undefined>(`written(${ref}, ${JSON.stringify(text)})`).catch(() => undefined);
    return `Typed into ${name}. ${differs ?? ""}`;
  }

  /** Where the page has its own focus. */
  private async insert(text: string) {
    const elsewhere = await this.evaluate(WORLD, { expression: IS_ELSEWHERE });
    this.check();
    await this.within(ANSWERS_WITHIN, elsewhere.result.value === true ? typeElsewhere(this.page.cdp, text) : this.page.contents.insertText(text));
  }

  private async chooseFiles(at: string, written: string): Promise<string> {
    const files = written
      .split("\n")
      .map((path) => path.trim().replace(/^"+|"+$/g, ""))
      .filter((path) => path !== "");
    for (const path of files)
      if (!(await native.fileIsHere(path))) throw new Error(`${path} is not the full path of a file on this computer.`);
    const { result } = await this.evaluate(WORLD, { expression: `${handIn(this.page)}.element(${JSON.stringify(at)})`, returnByValue: false });
    await this.cdp("DOM.setFileInputFiles", { objectId: result.objectId, files });
    return files.join(", ");
  }

  private async look(): Promise<Used> {
    const size = await this.hand<{ width: number; height: number }>("size()");
    if (!(size.width >= 1 && size.height >= 1)) throw new Error(NO_ANSWER);
    const scale = Math.max(1, size.width / PICTURE_WIDTH);
    await this.hand("hide(true)").catch(() => {});
    let data: string;
    try {
      data = await this.photo();
    } finally {
      await this.hand("hide(false)").catch(() => {});
    }
    this.page.work.pictureScale = scale;
    const [width, height] = [Math.round(size.width / scale), Math.round(size.height / scale)];
    return { text: `${this.head()}\nThe picture is ${width}x${height}; at takes x,y in it.`, picture: { data, width, height } };
  }

  /** With the window minimised `captureScreenshot` never answers, while Electron's own picture still comes. */
  private async photo(): Promise<string> {
    if (!this.around.isMinimised())
      try {
        const asked = { format: "jpeg", quality: 80, optimizeForSpeed: true };
        return (await this.cdp<{ data: string }>("Page.captureScreenshot", asked, PICTURE_WITHIN)).data;
      } catch {
        // Electron's may come all the same.
      }
    this.check();
    const asked = this.page.contents.capturePage(undefined, { stayHidden: true });
    const image = await this.within(PICTURE_WITHIN, asked).catch(() => undefined);
    this.check();
    if (image === undefined || image.isEmpty()) throw new Error(NO_PICTURE);
    return image.toJPEG(80).toString("base64");
  }

  private async script(script: string): Promise<Used> {
    if (!shell.addressIsForClaude(this.page.contents.getURL())) throw new Error(NOT_A_PAGE);
    await this.runs(BEFORE_SCRIPT);
    const marked = (script: string) => `globalThis.feresaRan = true; ${script}`;
    const hasRun = async () => (await this.runs("feresaRan")).result.value !== false;
    let answer = await this.runs(marked(script), true);
    // One that is written as the inside of a function. A script that ran and then failed on what it read must not run twice.
    if (answer.exceptionDetails?.exception?.className === "SyntaxError" && !(await hasRun())) {
      const again = await this.runs(marked(`(async () => {\n${script}\n})()`));
      if (await hasRun()) answer = again;
    }
    const { result, exceptionDetails: thrown } = answer;
    if (thrown !== undefined) throw new Error(`The script failed: ${short(thrown.exception?.description ?? thrown.text, 2000)}`);
    const { value } = result;
    const nothing = () => result.description ?? (result.type === "undefined" ? "undefined" : "null");
    const said = typeof value === "string" ? value : value == null ? nothing() : JSON.stringify(value);
    await this.settle();
    return { text: `${this.head()}\nThe script's answer:\n${short(said, READS)}` };
  }

  private async runs(expression: string, atTop = false): Promise<Result> {
    try {
      return await this.evaluate(SCRIPTS, { expression, replMode: atTop }, SCRIPT_WITHIN);
    } catch (error) {
      const { message } = error as Error;
      if (message === NO_ANSWER) throw new Error(`The script did not end within ${SCRIPT_WITHIN / 1000} seconds.`);
      // A value too deep or too large to send does this too.
      if (message.endsWith("Runtime.evaluate"))
        throw new Error("The script's answer could not be read. Return plain text or numbers, or the page left meanwhile.");
      throw error;
    }
  }

  /**
   * The browser keeps the messages and tells them all again to who starts to listen. A page can
   * notice a listener, so nobody listens for longer than this unless the owner does.
   */
  private async log(): Promise<Used> {
    const { cdp, id } = this.page;
    const { kept } = workOf(this.page);
    this.check();
    const domains = ["Runtime", "Log"];
    const listens = domains.map((domain) => cdp.turnOn(domain));
    let log: string;
    try {
      const told = cdp.tellAgain(domains, () => {
        kept.forgetWords();
        this.around.tools.consoleAgain(id);
      });
      await this.within(ANSWERS_WITHIN, told);
      log = kept.log((await this.hand("requests()").catch(() => null)) ?? null);
    } finally {
      for (const end of listens) end();
    }
    return { text: `${this.head()}\n${short(log, READS)}` };
  }
}
