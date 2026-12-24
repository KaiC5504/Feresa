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
