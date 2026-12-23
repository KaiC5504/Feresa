import { cp, mkdir, rm, stat, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { app, BrowserWindow, session, type Session } from "electron";
import type { Shell } from "./shell";

/** Where the interface was served from in the window before Electron, which kept its things under that name. */
const BEFORE = "http://tauri.localhost";
const STORES = ["Local Storage", "IndexedDB"];
const DRAFTS = "feresa-drafts";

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

/** Runs in a page of this window. */
async function writeAll({ settings, drafts }: Kept, database: string) {
  for (const [key, value] of settings) localStorage.setItem(key, value);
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
      for (const [name, all] of stores) for (const [key, value] of all) work.objectStore(name).put(value, key);
      work.onerror = () => reject(work.error);
      work.oncomplete = () => {
        db.close();
        resolve();
      };
    };
  });
}

/** The answer of `work` in an empty page of `address`. */
async function inPage<T>(of: Session, address: string, work: string): Promise<T> {
  const window = new BrowserWindow({ show: false, webPreferences: { session: of, sandbox: true, contextIsolation: true } });
  try {
    await window.loadURL(address);
    return (await window.webContents.executeJavaScript(work)) as T;
  } finally {
    window.destroy();
  }
}

async function copyStores(from: string, to: string) {
  for (const store of STORES) {
    if (!(await isThere(join(from, store)))) continue;
    await mkdir(to, { recursive: true });
    // Chromium's own lock on it is not part of what it holds.
    await cp(join(from, store), join(to, store), { recursive: true, filter: (path) => !path.endsWith("LOCK") });
  }
}

/**
 * Brings over, once, what the interface and the web pages kept in the window before Electron: open tabs,
 * drafts, widths and picks, and what sites stored. `empty` is an address of the interface's own with nothing on it.
 * The old window's files stay as they are, so going back to it loses nothing.
 */
export async function moveIn({ program }: Shell, empty: string, pages: string) {
  const own = app.getPath("userData");
  const done = join(own, "moved");
  if (await isThere(done)) return;
  const partitions = join(own, "Partitions");
  const old = join(program.data, "webview", "EBWebView", "Default");
  const pagesNow = join(partitions, pages.replace("persist:", ""));
  if (!(await isThere(pagesNow))) await copyStores(join(program.data, "browser", "EBWebView", "Default"), pagesNow);
  if (await isThere(join(old, "Local Storage"))) {
    const before = join(partitions, "before");
    await rm(before, { recursive: true, force: true });
    await copyStores(old, before);
    const past = session.fromPartition("persist:before");
    past.protocol.handle("http", () => new Response("<!doctype html>", { headers: { "content-type": "text/html" } }));
    const kept = await inPage<Kept>(past, `${BEFORE}/`, `(${readAll})(${JSON.stringify(DRAFTS)})`);
    await inPage(session.defaultSession, empty, `(${writeAll})(${JSON.stringify(kept)}, ${JSON.stringify(DRAFTS)})`);
    session.defaultSession.flushStorageData();
    await past.clearStorageData();
  }
  await writeFile(done, "");
}
