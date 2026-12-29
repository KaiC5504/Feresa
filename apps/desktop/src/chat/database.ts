/**
 * A database the window can do without: where it does not open, or a request fails, nothing is found or
 * saved, and the window's own copy is all there is.
 */
export function keptDatabase(name: string, version: number, stores: string[], options?: IDBObjectStoreParameters) {
  let opening: Promise<IDBDatabase | undefined> | undefined;
  /** Run once a blocked open goes through late, to save what the window kept meanwhile. */
  const afterBlock: (() => void)[] = [];

  function opened(): Promise<IDBDatabase | undefined> {
    if (opening !== undefined) return opening;
    const mine: Promise<IDBDatabase | undefined> = new Promise((resolve) => {
      if (typeof indexedDB === "undefined") return resolve(undefined);
      try {
        const request = indexedDB.open(name, version);
        let givenUp = false;
        request.onupgradeneeded = () => {
          for (const store of stores) {
            if (!request.result.objectStoreNames.contains(store)) request.result.createObjectStore(store, options);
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
          /** The next save opens it again. */
          const close = () => {
            db.close();
            if (opening === mine) opening = undefined;
          };
          if (givenUp) {
            // The block has passed, so there is no staying on the window's copy.
            close();
            for (const save of afterBlock) save();
            return;
          }
          // A newer window upgrading the database must not be blocked by this one.
          db.onversionchange = close;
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

  return {
    afterBlock,
    /** The request once it is answered; undefined when it could not be. */
    async read<T>(store: string, ask: (store: IDBObjectStore) => IDBRequest<T>): Promise<IDBRequest<T> | undefined> {
      const db = await opened();
      return new Promise((resolve) => {
        if (db === undefined) return resolve(undefined);
        try {
          const request = ask(db.transaction(store).objectStore(store));
          request.onsuccess = () => resolve(request);
          request.onerror = () => resolve(undefined);
        } catch {
          resolve(undefined);
        }
      });
    },
    /** Whether the database was open for it. */
    async change(store: string, work: (store: IDBObjectStore) => void): Promise<boolean> {
      const db = await opened();
      try {
        if (db !== undefined) work(db.transaction(store, "readwrite").objectStore(store));
      } catch {
        // A full or closed database keeps the window's copy only.
      }
      return db !== undefined;
    },
  };
}
