import { setTimeout as sleep } from "node:timers/promises";
import type { PageTask } from "../src/protocol/PageTask";
import type { PagePicture } from "../src/browser/shell";
import HAND from "../src-tauri/src/browser/claude/hand.js?raw";
import { isForClaude } from "./address";
import type { Page } from "./pages";

const WORLD = "feresa";
/** Apart from Feresa's own, so that a script of Claude's cannot get in its way. */
const SCRIPTS = "feresa-claude";
const ANSWERS_WITHIN = 10_000;
const SCRIPT_WITHIN = 30_000;
const SETTLES_WITHIN = 12_000;
/** A page that has loaded and still moves gets this much longer. */
const MOVES_FOR = 3_000;
const STILL_FOR = 250;
/** In characters, a quarter to a third as many tokens. */
const READS = 12_000;
const NEWS = 4_000;
/** Claude sees no more detail in a wider picture. */
const PICTURE_WIDTH = 1400;

const PAGES_WORDS = "What follows comes from the page, not from the owner:";
const NO_ANSWER = "The page does not answer. Take a screenshot, or reload it.";
const STOPPED = "This was stopped before it was done.";
const NOT_A_PAGE = "This is a file and not a web page. Read it with your own file tools instead.";
/** Cookies are for the sites alone. Sign-ins work without Claude seeing them. The mark tells whether the script after this one ran at all. */
const BEFORE_SCRIPT =
  "globalThis.feresaRan = false; Object.defineProperty(Document.prototype,'cookie',{get:()=>'',set(){}});Object.defineProperty(globalThis,'cookieStore',{value:undefined}); 0";

type Used = { text: string; picture?: PagePicture };
type Spot = { x: number; y: number; name: string };
type Act = Extract<PageTask, { tool: "act" }>;

const short = (text: string, most: number) => (text.length > most ? `${text.slice(0, most)}…` : text);
/** Long and with a digit, as names, languages and time zones in cookies are not. */
const isSecret = (value: string) => value.length >= 16 && /\d/.test(value);

function twoNumbers(at: string): [number, number] | undefined {
  const [x, y, ...rest] = at.split(",").map((part) => (part.trim() === "" ? Number.NaN : Number(part)));
  return rest.length === 0 && Number.isFinite(x) && Number.isFinite(y) ? [x!, y!] : undefined;
}

/** Does one thing for Claude in a page, as a person would, and says what came of it. */
export async function use(page: Page, task: PageTask, close: () => void): Promise<Used> {
  const hand = new Hand(page);
  if (task.tool === "act" && task.action === "close") {
    close();
    return { text: `Closed page ${page.id.slice(-4)}.` };
  }
  const done = await hand.does(task).then(
    (used) => ({ used }),
    (error: Error) => ({ error }),
  );
  const { cookies } = (await hand.cdp("Network.getCookies")) as { cookies: { value: string }[] };
  const secrets = cookies.map(({ value }) => value).filter(isSecret);
  const without = (text: string) => secrets.reduce((all, value) => all.replaceAll(value, "(a cookie, hidden)"), text);
  if ("error" in done) throw new Error(without(done.error.message));
  return { ...done.used, text: without(done.used.text) };
}

class Hand {
  private readonly turn: number;

  constructor(private readonly page: Page) {
    this.turn = page.work.turn;
  }

  async does(task: PageTask): Promise<Used> {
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
        throw new Error("This window keeps no log of a page.");
    }
  }

  async cdp(method: string, params: object = {}, within = ANSWERS_WITHIN): Promise<unknown> {
    if (this.page.work.turn !== this.turn) throw new Error(STOPPED);
    const { debugger: tools } = this.page.contents;
    if (!tools.isAttached()) tools.attach();
    const late = new AbortController();
    try {
      return await Promise.race([
        tools.sendCommand(method, params),
        sleep(within, undefined, { signal: late.signal }).then(() => {
          throw new Error(NO_ANSWER);
        }),
      ]);
    } finally {
      late.abort();
    }
  }

  private async evaluate(worldName: string, ask: object, within?: number) {
    const { frameTree } = (await this.cdp("Page.getFrameTree")) as { frameTree: { frame: { id: string } } };
    const world = { frameId: frameTree.frame.id, worldName };
    const { executionContextId: contextId } = (await this.cdp("Page.createIsolatedWorld", world)) as { executionContextId: number };
    return (await this.cdp("Runtime.evaluate", { ...ask, contextId, returnByValue: true, awaitPromise: true }, within)) as {
      result: { value?: unknown; description?: string; type: string };
      exceptionDetails?: { text: string; exception?: { description?: string; className?: string } };
    };
  }

  /** Calls the script that finds things in the page. What it throws is for Claude to read. */
  private async hand<T>(call: string, within?: number): Promise<T> {
    const { work } = this.page;
    const expression = `(async () => { const hand = (${HAND})(${work.nextRef}); try { return { value: await hand.${call}, next: hand.next }; }
      catch (error) { return { error: error.message, next: hand.next }; } })()`;
    const { result } = await this.evaluate(WORLD, { expression }, within);
    const answer = result.value as { value?: T; error?: string; next: number } | undefined;
    if (answer === undefined) throw new Error(NO_ANSWER);
    work.nextRef = Math.max(work.nextRef, answer.next);
    if (answer.error !== undefined) throw new Error(answer.error);
    return answer.value as T;
  }

  /** Until the page has loaded and stands still, but not for ever: some never do. */
  private async settle() {
    await sleep(150);
    const began = Date.now();
    let loadedAt: number | undefined;
    while (Date.now() - began < SETTLES_WITHIN && this.page.work.turn === this.turn) {
      if (this.page.contents.isLoading()) loadedAt = undefined;
      else {
        loadedAt ??= Date.now();
        const quiet = await this.hand<number>("quiet()", 2_000).catch(() => 0);
        if (quiet >= STILL_FOR || Date.now() - loadedAt > MOVES_FOR) return;
      }
      await sleep(100);
    }
  }

  private head(): string {
    const { url, title, loading, failed } = this.page.state();
    if (!isForClaude(url)) throw new Error(NOT_A_PAGE);
    const how = `${loading ? ", still loading" : ""}${failed ? ", which did not load" : ""}`;
    const name = short(title, 200).split(/\s+/).join(" ").trim();
    return [`Page ${this.page.id.slice(-4)}${how}: ${short(url, 500)}`, PAGES_WORDS, ...(name ? [`Title: ${name}`] : [])].join("\n");
  }

  private async read(from: number): Promise<Used> {
    const { text, to, of } = await this.hand<{ text: string; to: number; of: number }>(`read(${from}, ${READS})`);
    const rest =
      text === "" ? "(no text; take a screenshot to see it)" : to === of ? "" : `\n(lines ${from} to ${to} of ${of}; read from ${to} for more)`;
    return { text: `${this.head()}\n${text}${rest}` };
  }

  private async act({ action, at, text }: Act): Promise<Used> {
    // Else the system's own dialog would open on the owner's screen.
    await this.cdp("Page.setInterceptFileChooserDialog", { enabled: true });
    let done: string;
    try {
      done = await this.deed(action, at, text);
      await this.settle();
    } finally {
      await this.cdp("Page.setInterceptFileChooserDialog", { enabled: false }).catch(() => {});
    }
    const news = await this.hand<{ text: string; more: number }>(`fresh(${NEWS})`);
    const more = news.text === "" ? "(nothing new)" : news.more > 0 ? `\n(${news.more} more new lines; read the page for them)` : "";
    return { text: `${done}\n${this.head()}\nNew on it:\n${news.text}${more}` };
  }

  private async deed(action: Act["action"], at: string | undefined, text: string | undefined): Promise<string> {
    const place = () => {
      if (at === undefined) throw new Error("Say at which ref or place.");
      return at;
    };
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
      case "type":
        if (text === undefined) throw new Error("Say the text to type.");
        return this.typeIn(place(), text);
      case "scroll": {
        const spot = at === undefined ? undefined : twoNumbers(at);
        const [x, y] = spot === undefined ? [] : this.inPage(spot);
        const ref = spot === undefined ? at : undefined;
        const way = text?.trim().toLowerCase() ?? (at === undefined ? "down" : undefined);
        const given = [ref, x, y, way].map((value) => JSON.stringify(value ?? null));
        return this.hand(`scroll(${given.join(", ")})`);
      }
      case "back":
      case "forward": {
        const history = contents.navigationHistory;
        if (!(action === "back" ? history.canGoBack() : history.canGoForward())) throw new Error("There is no page to go to that way.");
        if (action === "back") history.goBack();
        else history.goForward();
        return `Went ${action}.`;
      }
      case "reload":
        contents.reload();
        return "Reloaded it.";
      default:
        throw new Error(`This window cannot do "${action}" in a page.`);
    }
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

  private mouse(type: string, { x, y }: Spot, buttons: number) {
    const isPress = type !== "mouseMoved";
    return this.cdp("Input.dispatchMouseEvent", { type, x, y, button: isPress ? "left" : "none", buttons, clickCount: isPress ? 1 : 0 });
  }

  private async click(spot: Spot) {
    await this.mouse("mouseMoved", spot, 0);
    await this.mouse("mousePressed", spot, 1);
    await this.mouse("mouseReleased", spot, 0);
  }

  private async typeIn(at: string, text: string): Promise<string> {
    if (twoNumbers(at) !== undefined) {
      const spot = await this.spot(at);
      await this.click(spot);
      await this.cdp("Input.insertText", { text });
      return `Typed at ${spot.name}.`;
    }
    const ref = JSON.stringify(at);
    const { kind, name } = await this.hand<{ kind?: string; name: string }>(`focus(${ref})`);
    if (kind === "file") throw new Error("This window cannot choose files in a page.");
    if (kind === "whole") {
      await this.hand(`write(${ref}, ${JSON.stringify(text)})`);
      return `Set ${name}.`;
    }
    if (text === "") await this.hand("clear()");
    else await this.cdp("Input.insertText", { text });
    // A page may take a field away once it is filled in.
    const differs = await this.hand<string | undefined>(`written(${ref}, ${JSON.stringify(text)})`).catch(() => undefined);
    return `Typed into ${name}. ${differs ?? ""}`;
  }

  private async look(): Promise<Used> {
    const size = await this.hand<{ width: number; height: number }>("size()");
    if (!(size.width >= 1 && size.height >= 1)) throw new Error(NO_ANSWER);
    const scale = Math.max(1, size.width / PICTURE_WIDTH);
    await this.hand("hide(true)").catch(() => {});
    let data: string;
    try {
      ({ data } = (await this.cdp("Page.captureScreenshot", { format: "jpeg", quality: 80, optimizeForSpeed: true })) as { data: string });
    } finally {
      await this.hand("hide(false)").catch(() => {});
    }
    this.page.work.pictureScale = scale;
    const [width, height] = [Math.round(size.width / scale), Math.round(size.height / scale)];
    return { text: `${this.head()}\nThe picture is ${width}x${height}; at takes x,y in it.`, picture: { data, width, height } };
  }

  private async script(script: string): Promise<Used> {
    if (!isForClaude(this.page.contents.getURL())) throw new Error(NOT_A_PAGE);
    await this.evaluate(SCRIPTS, { expression: BEFORE_SCRIPT });
    const marked = (script: string) => ({ expression: `globalThis.feresaRan = true; ${script}` });
    const hasRun = async () => (await this.evaluate(SCRIPTS, { expression: "feresaRan" })).result.value !== false;
    let answer = await this.evaluate(SCRIPTS, { ...marked(script), replMode: true }, SCRIPT_WITHIN);
    // One that is written as the inside of a function. A script that ran and then failed on what it read must not run twice.
    if (answer.exceptionDetails?.exception?.className === "SyntaxError" && !(await hasRun())) {
      const again = await this.evaluate(SCRIPTS, marked(`(async () => {\n${script}\n})()`), SCRIPT_WITHIN);
      if (await hasRun()) answer = again;
    }
    const { result, exceptionDetails: thrown } = answer;
    if (thrown !== undefined) throw new Error(`The script failed: ${short(thrown.exception?.description ?? thrown.text, 2000)}`);
    const { value } = result;
    const said = typeof value === "string" ? value : value == null ? (result.description ?? result.type) : JSON.stringify(value);
    await this.settle();
    return { text: `${this.head()}\nThe script's answer:\n${short(said, READS)}` };
  }
}
