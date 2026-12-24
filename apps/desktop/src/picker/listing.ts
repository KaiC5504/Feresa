import type { DiskEntry, PlaceKind } from "../shell/host";

export type SortBy = "name" | "modified" | "size";
export interface Sort {
  by: SortBy;
  down: boolean;
}

export interface Crumb {
  name: string;
  path: string;
}

/** Each folder on the way to `path`, the drive or network share first. */
export function crumbs(path: string): Crumb[] {
  const root = /^(?:[a-z]:\\?|\\\\[^\\]+\\[^\\]+)/i.exec(path)?.[0] ?? "";
  const found: Crumb[] = root === "" ? [] : [{ name: root.replace(/\\$/, ""), path: root }];
  let at = root;
  for (const name of path.slice(root.length).split("\\")) {
    if (name === "") continue;
    at = at === "" || at.endsWith("\\") ? at + name : `${at}\\${name}`;
    found.push({ name, path: at });
  }
  return found;
}

export const parentOf = (path: string): string | undefined => crumbs(path).at(-2)?.path;

export function samePath(a: string, b: string): boolean {
  const plain = (path: string) => path.replace(/\\+$/, "").toLowerCase();
  return plain(a) === plain(b);
}

const byName = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

/** Folders before files whatever the order; equal ones, and folders by size, go by name. */
export function sorted(entries: readonly DiskEntry[], sort: Sort): DiskEntry[] {
  const turn = sort.down ? -1 : 1;
  return [...entries].sort((a, b) => {
    if (a.folder !== b.folder) return a.folder ? -1 : 1;
    if (sort.by === "modified") {
      const apart = (a.modified_ms ?? 0) - (b.modified_ms ?? 0);
      if (apart !== 0) return apart * turn;
    } else if (sort.by === "size" && !a.folder) {
      const apart = (a.size ?? 0) - (b.size ?? 0);
      if (apart !== 0) return apart * turn;
    }
    return byName.compare(a.name, b.name) * (sort.by === "name" ? turn : 1);
  });
}

const NEWEST_FIRST: PlaceKind[] = ["downloads", "screenshots"];

/** What someone wants from Downloads or Screenshots is nearly always the last thing that landed there. */
export function firstSort(path: string, places: readonly { kind: PlaceKind; path: string }[]): Sort {
  const newest = places.some((place) => NEWEST_FIRST.includes(place.kind) && samePath(place.path, path));
  return newest ? { by: "modified", down: true } : { by: "name", down: false };
}

/** `found` with each entry that has not changed since `before` as the same object, so its row stays. */
export function keptEntries(before: readonly DiskEntry[], found: readonly DiskEntry[]): DiskEntry[] {
  const old = new Map(before.map((entry) => [entry.path, entry]));
  return found.map((entry) => {
    const was = old.get(entry.path);
    const same =
      was !== undefined &&
      was.folder === entry.folder &&
      was.repository === entry.repository &&
      was.pickable === entry.pickable &&
      was.modified_ms === entry.modified_ms &&
      was.size === entry.size;
    return same ? was : entry;
  });
}

const DAY = 24 * 60 * 60 * 1000;

export function shownDate(ms: number | undefined, now = Date.now()): string {
  if (ms === undefined) return "";
  const date = new Date(ms);
  const day = date.toDateString();
  const time = date.toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
  if (day === new Date(now).toDateString()) return `Today ${time}`;
  if (day === new Date(now - DAY).toDateString()) return `Yesterday ${time}`;
  const thisYear = date.getFullYear() === new Date(now).getFullYear();
  return date.toLocaleDateString("en-GB", { day: "numeric", month: "short", ...(thisYear ? {} : { year: "numeric" }) });
}

const UNITS = ["KB", "MB", "GB", "TB"];

export function shownSize(bytes: number | undefined): string {
  if (bytes === undefined) return "";
  if (bytes < 1024) return `${bytes} B`;
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1023.5 && unit < UNITS.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value < 9.95 && unit > 0 ? value.toFixed(1) : Math.round(value)} ${UNITS[unit]}`;
}

/** `name` around the first place `filter` stands in it. */
export function matched(name: string, filter: string): [string, string, string] {
  const at = filter === "" ? -1 : name.toLowerCase().indexOf(filter.toLowerCase());
  return at < 0 ? [name, "", ""] : [name.slice(0, at), name.slice(at, at + filter.length), name.slice(at + filter.length)];
}
