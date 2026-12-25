import { cp, mkdir, rename, rm, stat, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { app, BrowserWindow, session, type Session } from "electron";
import { MOVED } from "./folders";
import type { Shell } from "./shell";

/** Where the interface was served from in the window before Electron, which kept its things under that name. */
const BEFORE = "http://tauri.localhost";
const STORES = ["Local Storage", "IndexedDB"];
const DRAFTS = "feresa-drafts";
/** The old window's browser can still hold its files for a moment after that window has gone. */
const TRIES = 5;
const TRY_AGAIN_AFTER = 500;
/** An update is undone when its window does not show in 30 seconds. */
const PAGES_WITHIN = 15_000;

type Kept = { settings: [string, string][]; drafts: Record<string, [IDBValidKey, unknown][]> };

const isThere = (path: string) =>
  stat(path).then(
    () => true,
    () => false,
  );

/** Runs in the page of the old window. */
async function readAll(database: string): Promise<Kept> {
  const settings = Object.entries(localStorage) as [string, string][];
  const drafts: Kept["drafts"] = {};
  const known = await indexedDB.databases();
  if (known.some(({ name }) => name === database)) {
    const db = await new Promise<IDBDatabase>((resolve, reject) => {
      const request = indexedDB.open(database);
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error);
    });
    for (const name of db.objectStoreNames) {
      drafts[name] = await new Promise((resolve, reject) => {
        const all: [IDBValidKey, unknown][] = [];
        const request = db.transaction(name).objectStore(name).openCursor();
        request.onerror = () => reject(request.error);
        request.onsuccess = () => {
          const cursor = request.result;
          if (cursor === null) return resolve(all);
          all.push([cursor.key, cursor.value]);
          cursor.continue();
        };
      });
    }
    db.close();
  }
  return { settings, drafts };
}

/** Runs in a page of this window. What is there already is newer: an earlier start may have failed to bring it all. */
async function writeAll({ settings, drafts }: Kept, database: string) {
  for (const [key, value] of settings) if (localStorage.getItem(key) === null) localStorage.setItem(key, value);
  const stores = Object.entries(drafts);
  if (stores.length === 0) return;
  await new Promise<void>((resolve, reject) => {
    const request = indexedDB.open(database, 2);
    request.onupgradeneeded = () => {
      for (const [name] of stores) request.result.createObjectStore(name);
    };
    request.onerror = () => reject(request.error);
    request.onsuccess = () => {
      const db = request.result;
      const work = db.transaction(Object.keys(drafts), "readwrite");
      for (const [name, all] of stores)
        for (const [key, value] of all) {
          const store = work.objectStore(name);
          const there = store.getKey(key);
          there.onsuccess = () => {
            if (there.result === undefined) store.put(value, key);
          };
        }
      work.onabort = () => reject(work.error);
      work.oncomplete = () => {
        db.close();
        resolve();
      };
    };
  });
}

/** The answer of `work` in an empty page of `address`. */
export async function inPage<T>(of: Session, address: string, work: string): Promise<T> {
  const window = new BrowserWindow({ show: false, webPreferences: { session: of, sandbox: true, contextIsolation: true } });
  try {
    await window.loadURL(address);
    return (await window.webContents.executeJavaScript(work)) as T;
  } finally {
    window.destroy();
  }
}

async function persist(work: () => Promise<void>) {
  for (let left = TRIES; ; left--) {
    try {
      return await work();
    } catch (error) {
      if (left === 1) throw error;
      await sleep(TRY_AGAIN_AFTER);
    }
  }
}

/** All of them, or an error and nothing of use in `to`. */
async function copyStores(from: string, to: string) {
  await rm(to, { recursive: true, force: true });
  for (const store of STORES) {
    if (!(await isThere(join(from, store)))) continue;
    await mkdir(to, { recursive: true });
    // Chromium's own lock on it is not part of what it holds.
    await cp(join(from, store), join(to, store), { recursive: true, filter: (path) => !path.endsWith("LOCK") });
  }
}

async function interfaceIn(data: string, partitions: string, empty: string) {
  const old = join(data, "webview", "EBWebView", "Default");
  if (!(await isThere(join(old, "Local Storage")))) return;
  const before = join(partitions, "before");
  await persist(() => copyStores(old, before));
  const past = session.fromPartition("persist:before");
  past.protocol.handle("http", () => new Response("<!doctype html>", { headers: { "content-type": "text/html" } }));
  const kept = await inPage<Kept>(past, `${BEFORE}/`, `(${readAll})(${JSON.stringify(DRAFTS)})`);
  await inPage(session.defaultSession, empty, `(${writeAll})(${JSON.stringify(kept)}, ${JSON.stringify(DRAFTS)})`);
  session.defaultSession.flushStorageData();
  await past.clearStorageData();
}

/** Goes in whole or not at all: sites cannot use half of what they stored. */
async function pagesIn(data: string, pages: string) {
  const coming = `${pages}.coming`;
  const copied = persist(() => copyStores(join(data, "browser", "EBWebView", "Default"), coming)).then(() => true);
  if (!(await Promise.race([copied, sleep(PAGES_WITHIN, false)]))) throw new Error("What sites stored takes too long to bring over.");
  if (!(await isThere(coming))) return;
  await rm(pages, { recursive: true, force: true });
  await rename(coming, pages);
}

/**
 * Brings over, once, what the interface and the web pages kept in the window before Electron: open tabs,
 * drafts, widths and picks, and what sites stored. `empty` is an address of the interface's own with nothing on it,
 * `pages` the folder of the web pages, and `areUsed` says that one was open in it, whose things are not replaced.
 * The old window's files stay as they are, so going back to it loses nothing.
 */
export async function moveIn({ program }: Shell, empty: string, pages: string, areUsed: boolean) {
  const own = app.getPath("userData");
  const done = join(own, MOVED);
  if (await isThere(done)) return;
  const moves = await Promise.allSettled([
    interfaceIn(program.data, join(own, "Partitions"), empty),
    areUsed ? undefined : pagesIn(program.data, pages),
  ]);
  const failed = moves.find((move) => move.status === "rejected");
  if (failed !== undefined) throw failed.reason;
  await writeFile(done, "");
}
