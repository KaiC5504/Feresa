/** The object kept under `key`, or nothing when there is none that can be read. */
export function readKept(key: string): object | undefined {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(key) ?? "null");
    return typeof saved === "object" && saved !== null ? saved : undefined;
  } catch {
    return undefined;
  }
}

export function keep(key: string, text: string) {
  try {
    localStorage.setItem(key, text);
  } catch {
    // A full or blocked storage only forgets it for the next start.
  }
}
