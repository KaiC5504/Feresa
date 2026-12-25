/** Every build has to know this place: one leaves here what the next takes. */
const place = globalThis as { feresaCarried?: Record<string, unknown> };
const gives = new Map<string, () => unknown>();

/**
 * What the interface before this one kept as `name`, when an update put this one in its place in the same window.
 * `give` answers the same for the next one, which can be of another build: a new shape needs a new name.
 */
export function carry<T>(name: string, give: () => T): T | undefined {
  gives.set(name, give);
  const found = place.feresaCarried?.[name];
  delete place.feresaCarried?.[name];
  return found as T | undefined;
}

const MAP = "feresa map";

const pack = (all: Map<string, () => unknown>) =>
  JSON.stringify(Object.fromEntries([...all].map(([name, give]) => [name, give()])), (_key, value: unknown) =>
    value instanceof Map ? { [MAP]: [...value] } : value,
  );

/** All of it as text, for the same interface in another window. A page's address or title stays what it is. */
export const packCarried = () => pack(gives);

const types = new Map<string, () => unknown>();

/** `give` answers what the owner has typed so far of something carried, for a window that starts while they may type on. */
export const carriesTyped = (name: string, give: () => unknown) => void types.set(name, give);
export const packTyped = () => pack(types);

const keepers = new Set<() => unknown>();

/** `keep` stores at once what otherwise waits a moment. Gives what takes that back. */
export function onKeepNow(keep: () => unknown): () => void {
  keepers.add(keep);
  return () => void keepers.delete(keep);
}

export const keepNow = async () => void (await Promise.all([...keepers].map((keep) => keep())));

export function takeCarried(packed: string) {
  place.feresaCarried = JSON.parse(packed, (_key, value: unknown) => {
    const isMap = typeof value === "object" && value !== null && MAP in value && Object.keys(value).length === 1;
    return isMap ? new Map((value as Record<string, [unknown, unknown][]>)[MAP]) : value;
  }) as Record<string, unknown>;
}

/** Gives what leaves the same once more: an interface that fails has taken its part already. */
export function leaveCarried(): () => void {
  const all = [...gives].map(([name, give]) => [name, give()] as const);
  const leave = () => {
    place.feresaCarried = Object.fromEntries(all);
  };
  leave();
  return leave;
}

export function dropCarried() {
  delete place.feresaCarried;
}
