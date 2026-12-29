import { BrowserWindow, type Session, session, type WebContents } from "electron";

type Store = { name: string; keyPath: string | string[] | null; all: [IDBValidKey, unknown][] };
/** All that the interface keeps in the browser. */
export type Stored = { settings: [string, string][]; databases: { name: string; version: number; stores: Store[] }[] };

/** Runs in the interface of an older window. With `only`, no other database is opened. */
export async function readAll(only?: string): Promise<Stored> {
  const answer = <T>(request: IDBRequest<T>) =>
    new Promise<T>((resolve, reject) => {
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error);
    });
  const databases: Stored["databases"] = [];
  for (const { name, version } of await indexedDB.databases()) {
    if (name === undefined || version === undefined || (only !== undefined && name !== only)) continue;
    const db = await answer(indexedDB.open(name));
    const stores: Store[] = [];
    for (const one of db.objectStoreNames) {
      const store = db.transaction(one).objectStore(one);
      const [keys, values] = await Promise.all([answer(store.getAllKeys()), answer(store.getAll() as IDBRequest<unknown[]>)]);
      stores.push({ name: one, keyPath: store.keyPath, all: keys.map((key, i) => [key, values[i]]) });
    }
    db.close();
    databases.push({ name, version, stores });
  }
  return { settings: Object.entries(localStorage), databases };
}

/** Runs in a page of the new window, and leaves nothing else there. */
async function writeAll({ settings, databases }: Stored) {
  localStorage.clear();
  for (const [key, value] of settings) localStorage.setItem(key, value);
  for (const { name, version, stores } of databases) {
    await new Promise<void>((resolve, reject) => {
      const request = indexedDB.open(name, version);
      request.onupgradeneeded = () => {
        for (const { name: one, keyPath } of stores) request.result.createObjectStore(one, { keyPath });
      };
      request.onerror = () => reject(request.error);
      request.onsuccess = () => {
        const db = request.result;
        const over = () => (db.close(), resolve());
        if (stores.length === 0) return over();
        const work = db.transaction(stores.map((store) => store.name), "readwrite");
        for (const { name: one, keyPath, all } of stores) {
          const store = work.objectStore(one);
          store.clear();
          for (const [key, value] of all) store.put(value, keyPath === null ? key : undefined);
        }
        work.onabort = () => reject(work.error);
        work.oncomplete = over;
      };
    });
  }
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

export const storedOf = (of: WebContents) => of.executeJavaScript(`(${readAll})()`) as Promise<Stored>;

/** `empty` is an address of the interface's own with nothing on it. */
export async function store(empty: string, stored: Stored) {
  await inPage(session.defaultSession, empty, `(${writeAll})(${JSON.stringify(stored)})`);
  session.defaultSession.flushStorageData();
}

/** Icons and pictures of pages come and go by themselves. */
const PASSING = "feresa-browser";

/** Whether the owner changed nothing in between. */
export const isSame = (one: Stored, other: Stored) => {
  const kept = ({ settings, databases }: Stored) => JSON.stringify([[...settings].sort(), databases.filter(({ name }) => name !== PASSING)]);
  return kept(one) === kept(other);
};
