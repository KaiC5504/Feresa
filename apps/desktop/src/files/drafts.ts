/** Unsaved text of a file, with what it was made from, so it can go on after a restart. */
export type FileDraft = { sessionId: string; path: string; text: string; base: { text: string; version?: string }; at_ms: number };

// Text of any size: localStorage holds a few MB in all.
const DATABASE = "feresa-files";
const STORE = "unsaved";

let opening: Promise<IDBDatabase | undefined> | undefined;

function database() {
  opening ??= new Promise((resolve) => {
    if (typeof indexedDB === "undefined") return resolve(undefined);
    try {
      const request = indexedDB.open(DATABASE, 1);
      request.onupgradeneeded = () => request.result.createObjectStore(STORE);
      request.onsuccess = () => {
        // A newer window upgrading the database must not be blocked by this one; the next save opens it again.
        request.result.onversionchange = () => {
          request.result.close();
          opening = undefined;
        };
        resolve(request.result);
      };
      request.onerror = () => resolve(undefined);
    } catch {
      resolve(undefined);
    }
  });
  // One that did not open is tried again with the next text to keep.
  void opening.then((db) => db === undefined && (opening = undefined));
  return opening;
}

/** Runs `work` on the store and answers, once that is over, whether it is on disk. */
async function write(work: (store: IDBObjectStore) => void) {
  const db = await database();
  if (db === undefined) return false;
  return new Promise<boolean>((resolve) => {
    try {
      const change = db.transaction(STORE, "readwrite");
      change.oncomplete = () => resolve(true);
      change.onerror = change.onabort = () => {
        console.warn("an unsaved file could not be kept for the next start", change.error);
        resolve(false);
      };
      work(change.objectStore(STORE));
    } catch (error) {
      console.warn("an unsaved file could not be kept for the next start", error);
      resolve(false);
    }
  });
}

export const keepDraft = (key: string, draft: FileDraft) => write((store) => store.put(draft, key));
export const dropDraft = (key: string) => write((store) => store.delete(key));

export async function keptDrafts(): Promise<FileDraft[]> {
  const db = await database();
  if (db === undefined) return [];
  return new Promise((resolve) => {
    try {
      const request = db.transaction(STORE).objectStore(STORE).getAll();
      request.onsuccess = () => resolve(request.result as FileDraft[]);
      request.onerror = () => resolve([]);
    } catch {
      resolve([]);
    }
  });
}
