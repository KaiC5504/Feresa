import { mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { type NavigationEntry, safeStorage } from "electron";
import type { Cdp } from "../cdp";
import { inPage } from "./watch";

/** What the owner put into a field of a page: text, a tick, or the ones picked of a list. */
export type Field = { path: [selector: string, at: number][]; value?: string; checked?: boolean; picked?: string[] };

export type Kept = {
  /** As the interface knows the address. */
  url: string;
  entries: NavigationEntry[];
  index: number;
  fields: Field[];
  /** The tab's own storage of the site it shows. */
  session?: { origin: string; items: [string, string][] };
};

/** What the pages of a window that an update replaces hand to the next one, each until its tab is shown again. */
export class Carried {
  private read: Map<string, Kept> | undefined;

  constructor(private readonly file: string) {}

  private get all(): Map<string, Kept> {
    if (this.read !== undefined) return this.read;
    this.read = new Map();
    try {
      this.read = new Map(JSON.parse(safeStorage.decryptString(readFileSync(this.file))) as [string, Kept][]);
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ENOENT") console.error(`what the pages held could not be read: ${(error as Error).message}`);
    }
    return this.read;
  }

  has(id: string) {
    return this.all.has(id);
  }

  /** Gives it once: the page goes its own way from then on. */
  take(id: string): Kept | undefined {
    const kept = this.all.get(id);
    if (kept === undefined) return undefined;
    this.all.delete(id);
    this.save();
    return kept;
  }

  /** Only those that have not been shown yet. */
  save() {
    try {
      this.write([...this.all]);
    } catch (error) {
      console.error(`what the pages held could not be saved: ${(error as Error).message}`);
    }
  }

  /** With what the pages that are open now hold, of the tabs that are there. Throws when it cannot be written. */
  keep(open: Iterable<[string, Kept]>, tabs: string[]) {
    this.write([...new Map([...this.all, ...open])].filter(([id]) => tabs.includes(id)));
  }

  private write(kept: [string, Kept][]) {
    if (kept.length === 0) return rmSync(this.file, { force: true });
    mkdirSync(dirname(this.file), { recursive: true });
    writeFileSync(`${this.file}.new`, safeStorage.encryptString(JSON.stringify(kept)));
    renameSync(`${this.file}.new`, this.file);
  }
}

const READ = `({
  fields: globalThis.feresa?.fields() ?? [],
  session: (() => {
    try {
      return location.protocol === "file:" ? undefined : { origin, items: Object.entries(sessionStorage) };
    } catch {}
  })(),
})`;

export const fieldsOf = (cdp: Cdp) => inPage<Pick<Kept, "fields" | "session">>(cdp, READ);

/** Fills the tab's storage before the site's own scripts look into it. What it gives back ends that. */
export async function fillSession(cdp: Cdp, { origin, items }: NonNullable<Kept["session"]>): Promise<() => void> {
  if (items.length === 0) return () => {};
  const source = `if (window === top && origin === ${JSON.stringify(origin)} && sessionStorage.length === 0) for (const [key, value] of ${JSON.stringify(items)}) sessionStorage.setItem(key, value);`;
  const { identifier } = await cdp.send<{ identifier: string }>("Page.addScriptToEvaluateOnNewDocument", { source });
  return () => cdp.tell("Page.removeScriptToEvaluateOnNewDocument", { identifier });
}

/**
 * Puts the owner's words back, and gives those that have no field any more. A page may build its fields late, or empty
 * them once its scripts run, so they must have stood for a moment; one the owner types in meanwhile is theirs.
 */
export const fillFields = (cdp: Cdp, fields: Field[]) =>
  inPage<Field[]>(
    cdp,
    `(async (fields) => {
      const { feresa } = globalThis;
      const ends = performance.now() + 10_000;
      const own = new Set();
      addEventListener("input", (event) => event.isTrusted && own.add(event.composedPath()[0]), true);
      const isAlike = (field, { value, checked, picked }) =>
        checked !== undefined ? field.checked === checked : picked !== undefined ? [...field.options].every((one) => one.selected === picked.includes(one.value)) : field.value === value;
      const find = (path) =>
        path.reduce((root, [selector, at], i) => {
          const found = root?.querySelectorAll(selector)[at];
          return i < path.length - 1 ? found?.shadowRoot : found;
        }, document);
      const isThere = (one) => {
        const field = find(one.path);
        if (!field || !("value" in field)) return false;
        if (own.has(field)) return true;
        const isPick = one.value === undefined || !(field instanceof HTMLTextAreaElement || field instanceof HTMLInputElement);
        const of = isPick ? feresa?.chosen : feresa?.typed;
        if (of !== undefined && !of.has(field)) {
          if (!isAlike(field, one)) feresa.were.set(field, field.value);
          of.add(field);
        }
        if (isAlike(field, one)) return true;
        if (one.checked !== undefined) field.checked = one.checked;
        else if (one.picked !== undefined) for (const option of field.options) option.selected = one.picked.includes(option.value);
        else field.value = one.value;
        for (const type of ["input", "change"]) field.dispatchEvent(new Event(type, { bubbles: true, composed: true }));
        return false;
      };
      let since;
      let missing = fields;
      while (performance.now() < ends) {
        missing = fields.filter((one) => !isThere(one));
        if (missing.length > 0) since = undefined;
        else if (performance.now() - (since ??= performance.now()) > 1_500) break;
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
      return missing;
    })(${JSON.stringify(fields)})`,
  );
