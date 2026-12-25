import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import type { KeptPages } from "../kept";
import type { Life } from "../life";
import { MARK } from "./mark";
import type { OpenPage } from "./page";
import { inFrames, WORLD } from "./watch";

/** As much as Chromium lets one site keep. */
const MOST = 5_000_000;
const SAVE_AFTER = 1_000;
const TRIES_WITHIN = 4_000;
const TELL_AFTER = 50;

const LOAD = `feresa-load-${MARK}`;
const STORE = `feresa-store-${MARK}`;
const BINDING = "feresaStores";

type Which = "localStorage" | "sessionStorage";
/** No key: all of it was cleared. No value: the key was removed. `from`: the document that did it. */
type Change = { which: Which; key: string | null; value: string | null; from: string };
type Kept = Map<string, string>;

/**
 * Passes on what the page's own world asks, which has neither of the two ways out. Only the binding still works in
 * `beforeunload`, and only a question has an answer.
 */
const PASSES_ON = `(() => {
  if (location.protocol !== "file:" || globalThis.feresaPasses) return;
  try {
    void localStorage;
    return;
  } catch ({ message }) {
    if (message.includes("sandboxed")) return;
  }
  globalThis.feresaPasses = true;
  addEventListener("feresa-load", ({ detail }) => dispatchEvent(new CustomEvent("feresa-loaded", { detail: prompt("${LOAD}", detail) })));
  addEventListener("feresa-store", ({ detail }) => (globalThis.${BINDING} ? ${BINDING}(detail) : prompt("${STORE}", detail)));
})()`;

/**
 * Electron refuses a local page its storage unless every local page may also read all sites and files, so Feresa keeps
 * it: one for all local pages, as in Chrome, and one for each tab. A sandboxed frame has none there either.
 */
const STORAGE = `(() => {
  if (location.protocol !== "file:") return;
  try {
    void localStorage;
    return;
  } catch {}
  const [listen, forget, send] = [addEventListener, removeEventListener, dispatchEvent].map((own) => own.bind(globalThis));
  const { CustomEvent, DOMException, JSON, Map, Proxy, Reflect, Storage, StorageEvent, String } = globalThis;
  const from = String(Math.random());
  const made = {};
  // This document's own changes that it has not heard of again: until then its value is the newer one.
  let owed = [];
  const make = (which) => {
    let given = null;
    const hear = (event) => (given = event.detail);
    listen("feresa-loaded", hear);
    send(new CustomEvent("feresa-load", { detail: which }));
    forget("feresa-loaded", hear);
    if (given === null) return undefined;
    const kept = new Map(JSON.parse(given));
    const change = (key, value) => {
      owed.push({ which, key });
      send(new CustomEvent("feresa-store", { detail: JSON.stringify({ which, key, value, from }) }));
    };
    const own = {
      getItem: (key) => kept.get(String(key)) ?? null,
      setItem(key, value) {
        [key, value] = [String(key), String(value)];
        if (kept.get(key) === value) return;
        let size = key.length + value.length;
        for (const [other, text] of kept) if (other !== key) size += other.length + text.length;
        if (size > ${MOST}) throw new DOMException(\`Setting the value of '\${key}' exceeded the quota.\`, "QuotaExceededError");
        kept.set(key, value);
        change(key, value);
      },
      removeItem(key) {
        if (kept.delete(String(key))) change(String(key), null);
      },
      clear() {
        if (kept.size === 0) return;
        kept.clear();
        change(null, null);
      },
      key: (at) => [...kept.keys()][at] ?? null,
    };
    const isKept = (target, key) => typeof key === "string" && !(key in target) && kept.has(key);
    const store = new Proxy(Object.create(Storage.prototype), {
      get: (target, key) => (key === "length" ? kept.size : Object.hasOwn(own, key) ? own[key] : isKept(target, key) ? kept.get(key) : Reflect.get(target, key)),
      set: (target, key, value) => (typeof key === "symbol" ? Reflect.set(target, key, value) : (own.setItem(key, value), true)),
      has: (target, key) => key in target || isKept(target, key),
      deleteProperty: (_, key) => (own.removeItem(key), true),
      ownKeys: () => [...kept.keys()],
      getOwnPropertyDescriptor: (_, key) => (kept.has(key) ? { value: kept.get(key), writable: true, enumerable: true, configurable: true } : undefined),
      defineProperty: (_, key, { value }) => (own.setItem(key, value), true),
    });
    return { kept, store };
  };
  for (const which of ["localStorage", "sessionStorage"]) {
    const { get, ...as } = Object.getOwnPropertyDescriptor(globalThis, which);
    Object.defineProperty(globalThis, which, { ...as, get: () => (made[which] ??= make(which))?.store ?? get.call(globalThis) });
  }
  listen("feresa-changed", ({ detail }) => {
    for (const { which, key, value, from: by } of JSON.parse(detail)) {
      if (by === from) {
        owed = owed.slice(owed.findIndex((one) => one.which === which && one.key === key) + 1);
        continue;
      }
      const { kept, store } = made[which] ?? {};
      const isOwed = (name) => owed.some((one) => one.which === which && (one.key === name || one.key === null));
      const oldValue = kept?.get(key) ?? null;
      // It was loaded with the change in it.
      if (kept !== undefined && (key === null ? kept.size === 0 : oldValue === value)) continue;
      if (key !== null && isOwed(key)) continue;
      if (key === null) for (const name of [...(kept?.keys() ?? [])]) isOwed(name) || kept.delete(name);
      else if (value === null) kept?.delete(key);
      else kept?.set(key, value);
      const event = new StorageEvent("storage", { key, oldValue, newValue: value, url: location.href });
      if (store !== undefined) Object.defineProperty(event, "storageArea", { value: store });
      send(event);
    }
  });
})()`;

/** Any script of a local page can send one, so it may be anything. */
const changeOf = (text: string): Change | undefined => {
  try {
    const { which, key, value, from } = JSON.parse(text) as Change;
    const isText = (one: unknown) => one === null || typeof one === "string";
    return (which === "localStorage" || which === "sessionStorage") && isText(key) && isText(value) ? { which, key, value, from: String(from) } : undefined;
  } catch {
    return undefined;
  }
};

export const isOfStores = (question: string) => question === LOAD || question === STORE;

/** What local pages keep in `localStorage` and `sessionStorage`. */
export class Stores {
  private kept: Kept | undefined;
  private readonly tabs = new WeakMap<OpenPage, Kept>();
  private news: { page: OpenPage; change: Change }[] = [];
  private isSaving = false;
  private isUnsaved = false;

  constructor(
    private readonly file: string,
    private readonly pages: () => Iterable<OpenPage>,
    private readonly life: Life,
    from?: KeptPages["stored"],
  ) {
    this.kept = from?.all;
    if (from?.isUnsaved) void this.saveSoon();
  }

  get isSettled() {
    return this.news.length === 0;
  }

  keep(): KeptPages["stored"] {
    return { all: this.kept, isUnsaved: this.isUnsaved };
  }

  ofTab(page: OpenPage): Kept | undefined {
    return this.tabs.get(page);
  }

  /** `isOpen`: its line has the scripts already. */
  listen(page: OpenPage, isOpen: boolean, stored?: Kept) {
    if (stored !== undefined) this.tabs.set(page, stored);
    const { cdp } = page;
    const bind = () => cdp.tell("Runtime.addBinding", { name: BINDING, executionContextName: WORLD });
    const start = () => {
      bind();
      cdp.tell("Page.addScriptToEvaluateOnNewDocument", { source: PASSES_ON, worldName: WORLD });
      cdp.tell("Page.addScriptToEvaluateOnNewDocument", { source: STORAGE });
    };
    if (!isOpen) start();
    const { contents, life } = page;
    const heard = life.to(contents);
    // A page has the binding only with this domain on, turned on in the page's own process. A site could notice that.
    let off = isOpen && page.shown.startsWith("file:") ? cdp.turnOn("Runtime") : undefined;
    heard.on("did-navigate", (_event, url) => {
      if (!url.startsWith("file:")) return;
      off ??= cdp.turnOn("Runtime");
      bind();
    });
    heard.on("did-start-navigation", ({ isMainFrame, url }) => {
      if (!isMainFrame || url.startsWith("file:")) return;
      off?.();
      off = undefined;
    });
    // The scripts for new documents went with the line.
    life.to(contents.debugger).on("detach", () => life.after(0, () => page.alive && start()));
    cdp.on((method, { name, payload }: { name: string; payload: string }) => {
      if (method === "Runtime.bindingCalled" && name === BINDING) this.change(page, payload);
    });
  }

  /** The answer to a question that `isOfStores`. Nothing for what is not a local page. */
  answer(page: OpenPage, url: string | undefined, question: string, asked: string): string | undefined {
    if (!url?.startsWith("file:")) return undefined;
    if (question === LOAD) return JSON.stringify([...this.of(page, asked as Which)]);
    this.change(page, asked);
    return "";
  }

  private of(page: OpenPage, which: Which): Kept {
    if (which === "localStorage") return (this.kept ??= this.read()) ?? new Map();
    const kept = this.tabs.get(page) ?? new Map();
    this.tabs.set(page, kept);
    return kept;
  }

  /** Nothing when it cannot be read now: what is there must not be written over. */
  private read(): Kept | undefined {
    try {
      const text = readFileSync(this.file, "utf8");
      try {
        return new Map(JSON.parse(text) as [string, string][]);
      } catch {
        renameSync(this.file, `${this.file}.broken`);
        return new Map();
      }
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return new Map();
      console.error(`what local pages stored could not be read: ${(error as Error).message}`);
      return undefined;
    }
  }

  private change(page: OpenPage, text: string) {
    const change = changeOf(text);
    if (change === undefined) return;
    const kept = this.of(page, change.which);
    if (change.key === null) kept.clear();
    else if (change.value === null) kept.delete(change.key);
    else {
      let size = change.key.length + change.value.length;
      for (const [key, value] of kept) if (key !== change.key) size += key.length + value.length;
      if (size > MOST) return;
      kept.set(change.key, change.value);
    }
    if (this.news.push({ page, change }) === 1) this.life.after(TELL_AFTER, () => this.tell());
    if (kept === this.kept) void this.saveSoon();
  }

  /** The other documents that share it hear of it, as they would from Chromium. */
  private tell() {
    const { news } = this;
    this.news = [];
    for (const page of this.pages()) {
      if (!page.alive || page.gone || !page.shown.startsWith("file:")) continue;
      const changes = news.filter((one) => one.page === page || one.change.which === "localStorage").map(({ change }) => change);
      if (changes.length === 0) continue;
      const detail = JSON.stringify(JSON.stringify(changes));
      void inFrames(page.cdp, undefined, `globalThis.feresaPasses && void dispatchEvent(new CustomEvent("feresa-changed", { detail: ${detail} }))`).catch(() => {});
    }
  }

  private async saveSoon() {
    this.isUnsaved = true;
    if (this.isSaving) return;
    this.isSaving = true;
    // Windows replaces no file that another program reads at that moment.
    for (let wait = SAVE_AFTER; this.isUnsaved; wait = Math.min(2 * wait, TRIES_WITHIN)) {
      await sleep(wait);
      if (this.life.isOver) return;
      this.save();
    }
    this.isSaving = false;
  }

  save() {
    if (!this.isUnsaved || this.kept === undefined) return;
    try {
      mkdirSync(dirname(this.file), { recursive: true });
      writeFileSync(`${this.file}.new`, JSON.stringify([...this.kept]));
      renameSync(`${this.file}.new`, this.file);
      this.isUnsaved = false;
    } catch (error) {
      console.error(`what local pages stored could not be saved: ${(error as Error).message}`);
    }
  }
}
