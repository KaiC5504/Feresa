import type { ImageInput } from "../protocol/ImageInput";

export type DraftImage = ImageInput & { name: string };

/** A file or folder in the draft, shown as a chip; it goes to Claude as an `@` reference. */
export type DraftFile = {
  /** In full, as dropped or picked. */
  path: string;
  folder?: boolean;
  /** A small picture of an SVG or BMP, as a data URL. */
  thumb?: string;
};

// localStorage holds a few MB in all, too little for images, so they go to IndexedDB.
const DATABASE = "feresa-drafts";
const IMAGES = "images";
const FILES = "files";

let opening: Promise<IDBDatabase | undefined> | undefined;
/** Run once a blocked open goes through late, to save what the window kept meanwhile. */
const afterBlock: (() => void)[] = [];

function database(): Promise<IDBDatabase | undefined> {
  if (opening !== undefined) return opening;
  const mine: Promise<IDBDatabase | undefined> = new Promise((resolve) => {
    if (typeof indexedDB === "undefined") return resolve(undefined);
    try {
      const request = indexedDB.open(DATABASE, 2);
      let givenUp = false;
      request.onupgradeneeded = () => {
        for (const name of [IMAGES, FILES]) {
          if (!request.result.objectStoreNames.contains(name)) request.result.createObjectStore(name);
        }
      };
      // Another window holding an older version open would keep every save and load waiting; this
      // window keeps its own copy instead.
      request.onblocked = () => {
        givenUp = true;
        resolve(undefined);
      };
      request.onsuccess = () => {
        const db = request.result;
        if (givenUp) {
          // The block has passed, so the next save opens it again rather than staying on the window's copy.
          db.close();
          if (opening === mine) opening = undefined;
          for (const save of afterBlock) save();
          return;
        }
        // A newer window upgrading the database must not be blocked by this one; the next save opens it again.
        db.onversionchange = () => {
          db.close();
          if (opening === mine) opening = undefined;
        };
        resolve(db);
      };
      request.onerror = () => resolve(undefined);
    } catch {
      resolve(undefined);
    }
  });
  opening = mine;
  return mine;
}

/**
 * One kind of attachment of each draft, by draft key, and the window's own copy of them. A switch
 * back to a chat shows them from that copy in the first frame, and it keeps them for the window's
 * life if the database fails.
 */
function keptLists<T>(storeName: string, stored: (item: T) => T, sameItem: (a: T, b: T) => boolean) {
  const held = new Map<string, T[]>();
  // Kept while the database could not be opened: the window showed them without what it had stored.
  const unsaved = new Set<string>();
  afterBlock.push(() => {
    const keys = [...unsaved];
    unsaved.clear();
    if (keys.length === 0) return;
    void database().then((db) => {
      if (db === undefined) {
        for (const key of keys) unsaved.add(key);
        return;
      }
      try {
        const store = db.transaction(storeName, "readwrite").objectStore(storeName);
        for (const key of keys) {
          const kept = held.get(key) ?? [];
          const request = store.get(key);
          request.onsuccess = () => {
            const found = Array.isArray(request.result) ? (request.result as T[]) : [];
            const merged = [...found.filter((item) => !kept.some((mine) => sameItem(item, mine))), ...kept];
            if (merged.length === 0) store.delete(key);
            else store.put(merged.map(stored), key);
            if (held.get(key) === kept) held.set(key, merged);
          };
        }
      } catch {
        // A full or blocked database keeps the window's copy only.
      }
    });
  });
  return {
    held,
    /** As this window last saw them; undefined until they are read or kept. */
    heldList: (draftKey: string): T[] | undefined => held.get(draftKey),
    /** This window's copy, or else what the database kept, or none. */
    async load(draftKey: string): Promise<T[]> {
      const known = held.get(draftKey);
      if (known !== undefined) return known;
      const db = await database();
      const found = await new Promise<T[] | undefined>((resolve) => {
        if (db === undefined) return resolve(undefined);
        try {
          const request = db.transaction(storeName).objectStore(storeName).get(draftKey);
          request.onsuccess = () => resolve(Array.isArray(request.result) ? (request.result as T[]) : []);
          request.onerror = () => resolve(undefined);
        } catch {
          resolve(undefined);
        }
      });
      // A failed read is not held: once the database opens, the next load finds what it kept.
      if (found === undefined) return held.get(draftKey) ?? [];
      if (!held.has(draftKey)) held.set(draftKey, found);
      return found;
    },
    keep(draftKey: string, list: T[]) {
      held.set(draftKey, list);
      // Each write waits on the one open, so the writes start, and land, in the order they were made.
      void database().then((db) => {
        if (db === undefined) {
          unsaved.add(draftKey);
          return;
        }
        try {
          const store = db.transaction(storeName, "readwrite").objectStore(storeName);
          if (list.length === 0) store.delete(draftKey);
          else store.put(list.map(stored), draftKey);
        } catch {
          // A full or blocked database keeps the window's copy only.
        }
      });
    },
  };
}

const images = keptLists<DraftImage>(
  IMAGES,
  ({ name, media_type, data_base64 }) => ({ name, media_type, data_base64 }),
  (a, b) => a.data_base64 === b.data_base64,
);
const files = keptLists<DraftFile>(
  FILES,
  (file) => ({ ...file }),
  (a, b) => a.path === b.path,
);

/** The draft's images as this window last saw them; undefined until they are read or kept. */
export const heldImages = images.heldList;
/** The draft's images: this window's copy, or else what the database kept, or none. */
export const loadImages = images.load;
/** Keeps `list` as the draft's images; none deletes them. */
export const keepImages = images.keep;

export const heldFiles = files.heldList;
export const loadFiles = files.load;
export const keepFiles = files.keep;

/** Drops the window's copies, as a new window starts without them. */
export function forgetHeldImages() {
  images.held.clear();
  files.held.clear();
}
