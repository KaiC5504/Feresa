import type { ImageInput } from "../protocol/ImageInput";
import { keptDatabase } from "./database";

export type DraftImage = ImageInput & { name: string };

/** A file or folder in the draft, shown as a chip; it goes to Claude as an `@` reference. */
export type DraftFile = {
  /** In full, as dropped or picked. */
  path: string;
  folder?: boolean;
  /** A small picture of an SVG or BMP, as a data URL. */
  thumb?: string;
};

const IMAGES = "images";
const FILES = "files";
// localStorage holds a few MB in all, too little for images, so they go to IndexedDB.
const database = keptDatabase("feresa-drafts", 2, [IMAGES, FILES]);

/**
 * One kind of attachment of each draft, by draft key, and the window's own copy of them. A switch
 * back to a chat shows them from that copy in the first frame, and it keeps them for the window's
 * life if the database fails.
 */
function keptLists<T>(storeName: string, stored: (item: T) => T, sameItem: (a: T, b: T) => boolean) {
  const held = new Map<string, T[]>();
  // Kept while the database could not be opened: the window showed them without what it had stored.
  const unsaved = new Set<string>();
  const change = (keys: string[], work: (store: IDBObjectStore) => void) =>
    void database.change(storeName, work).then((wasOpen) => {
      if (!wasOpen) for (const key of keys) unsaved.add(key);
    });
  const put = (store: IDBObjectStore, key: string, list: T[]) =>
    list.length === 0 ? store.delete(key) : store.put(list.map(stored), key);
  const listIn = ({ result }: IDBRequest) => (Array.isArray(result) ? (result as T[]) : []);
  database.afterBlock.push(() => {
    const keys = [...unsaved];
    unsaved.clear();
    if (keys.length === 0) return;
    change(keys, (store) => {
      for (const key of keys) {
        const kept = held.get(key) ?? [];
        const request = store.get(key);
        request.onsuccess = () => {
          const merged = [...listIn(request).filter((item) => !kept.some((mine) => sameItem(item, mine))), ...kept];
          put(store, key, merged);
          if (held.get(key) === kept) held.set(key, merged);
        };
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
      const request = await database.read(storeName, (store) => store.get(draftKey));
      // A failed read is not held: once the database opens, the next load finds what it kept.
      if (request === undefined) return held.get(draftKey) ?? [];
      const found = listIn(request);
      if (!held.has(draftKey)) held.set(draftKey, found);
      return found;
    },
    keep(draftKey: string, list: T[]) {
      held.set(draftKey, list);
      // Each write waits on the one open, so the writes start, and land, in the order they were made.
      change([draftKey], (store) => put(store, draftKey, list));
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
