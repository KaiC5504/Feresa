import { createSignal } from "solid-js";

type Named = { id: string };

/** The list with `item` in the place of the one with its id, or at the end. */
export const withItem = <T extends Named>(list: T[], item: T): T[] =>
  list.some((it) => it.id === item.id) ? list.map((it) => (it.id === item.id ? item : it)) : [...list, item];

export function createList<T extends Named>() {
  const [list, set] = createSignal<T[]>([]);
  return {
    list,
    set,
    get: (id: string | undefined) => list().find((it) => it.id === id),
    has: (id: string) => list().some((it) => it.id === id),
    upsert: (item: T) => void set((all) => withItem(all, item)),
    drop: (id: string) => void set((all) => all.filter((it) => it.id !== id)),
  };
}

/** A list of what sessions have, such as their chats. */
export function createOwned<T extends Named & { session_id: string }>() {
  const all = createList<T>();
  return {
    ...all,
    of: (sessionId: string) => all.list().filter((it) => it.session_id === sessionId),
    /** Puts `now` in the place of what the session has. */
    replace: (sessionId: string, now: T[]) => void all.set((before) => [...before.filter((it) => it.session_id !== sessionId), ...now]),
  };
}

export function without<T>(all: Record<string, T>, key: string): Record<string, T> {
  const { [key]: _, ...rest } = all;
  return rest;
}

/** The map's entry under `key`, made the first time it is asked for. */
export function getOrMake<K, V>(map: Map<K, V>, key: K, make: () => V): V {
  let found = map.get(key);
  if (found === undefined) {
    found = make();
    map.set(key, found);
  }
  return found;
}

/** A copy of the map with the key set, or gone when `value` is undefined. */
export function withEntry<K, V>(map: ReadonlyMap<K, V> | undefined, key: K, value: V | undefined): ReadonlyMap<K, V> {
  const next = new Map(map);
  if (value === undefined) next.delete(key);
  else next.set(key, value);
  return next;
}

export function withMember<T>(set: ReadonlySet<T>, member: T, on: boolean): ReadonlySet<T> {
  const next = new Set(set);
  if (on) next.add(member);
  else next.delete(member);
  return next;
}
