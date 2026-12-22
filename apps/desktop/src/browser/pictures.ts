import { createSignal } from "solid-js";

const DATABASE = "feresa-browser";
const STILLS = "stills";
const ICONS = "icons";
const MOST_STILLS = 12;
const MOST_ICONS = 100;

type Kept = { key: string; image: string; at: number };

let opening: Promise<IDBDatabase | undefined> | undefined;

/** Undefined where there is none or it fails: the window then keeps its own copy only. */
function database(): Promise<IDBDatabase | undefined> {
  opening ??= new Promise((resolve) => {
    if (typeof indexedDB === "undefined") return resolve(undefined);
    const request = indexedDB.open(DATABASE, 1);
    request.onupgradeneeded = () => {
      for (const name of [STILLS, ICONS]) request.result.createObjectStore(name, { keyPath: "key" });
    };
    request.onsuccess = () => {
      const db = request.result;
      // A newer window upgrading the database must not be blocked by this one.
      db.onversionchange = () => {
        db.close();
        opening = undefined;
      };
      resolve(db);
    };
    request.onerror = () => resolve(undefined);
    request.onblocked = () => resolve(undefined);
  });
  return opening;
}

async function readAll(name: string): Promise<Kept[]> {
  const db = await database();
  if (db === undefined) return [];
  return new Promise((resolve) => {
    try {
      const request = db.transaction(name).objectStore(name).getAll();
      request.onsuccess = () => resolve(request.result as Kept[]);
      request.onerror = () => resolve([]);
    } catch {
      resolve([]);
    }
  });
}

async function change(name: string, work: (store: IDBObjectStore) => void) {
  const db = await database();
  try {
    if (db !== undefined) work(db.transaction(name, "readwrite").objectStore(name));
  } catch {
    // A full or closed database keeps the window's copy only.
  }
}

/** The newest `most` images by key, read from the database when the first one is asked for. */
function keptImages(name: string, most: number) {
  const [images, setImages] = createSignal<ReadonlyMap<string, Kept>>(new Map());
  let loading: Promise<void> | undefined;
  const load = () =>
    (loading ??= readAll(name).then((found) => void setImages(new Map(found.map((kept) => [kept.key, kept])))));

  async function drop(gone: (kept: Kept) => boolean) {
    await load();
    const keys = [...images().values()].filter(gone).map((kept) => kept.key);
    if (keys.length === 0) return;
    setImages((all) => new Map([...all].filter(([key]) => !keys.includes(key))));
    await change(name, (store) => keys.forEach((key) => store.delete(key)));
  }

  return {
    of(key: string): string | undefined {
      void load();
      return images().get(key)?.image;
    },
    async keep(key: string, image: string) {
      await load();
      const kept: Kept = { key, image, at: Date.now() };
      setImages((all) => new Map(all).set(key, kept));
      await change(name, (store) => store.put(kept));
      const oldest = [...images().values()].sort((a, b) => b.at - a.at).slice(most);
      if (oldest.length > 0) await drop((other) => oldest.includes(other));
    },
    forget: (gone: (key: string) => boolean) => drop((kept) => gone(kept.key)),
  };
}

/** Pictures of the owner's own pages by address, and sites' icons by origin, in the interface's own database. */
export function createPictures() {
  return { stills: keptImages(STILLS, MOST_STILLS), icons: keptImages(ICONS, MOST_ICONS) };
}

export type Pictures = ReturnType<typeof createPictures>;
