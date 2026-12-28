/** What is kept under `key` as JSON; `none` when nothing is, or it is damaged, or the storage is blocked. */
export function readStored<T>(key: string, none: T): T {
  try {
    return (JSON.parse(localStorage.getItem(key) ?? "null") as T | null) ?? none;
  } catch {
    return none;
  }
}

/** Keeps `text` for the next start, or nothing when it is undefined. */
export function writeStored(key: string, text: string | undefined) {
  try {
    if (text === undefined) localStorage.removeItem(key);
    else localStorage.setItem(key, text);
  } catch {
    // A full or blocked storage only forgets it for the next start: this window goes on with what it holds.
  }
}
