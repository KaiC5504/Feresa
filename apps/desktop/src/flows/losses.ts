export const count = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

export const nameOf = (path: string) => path.split(/[\\/]/).filter(Boolean).pop() ?? path;

const IGNORED_SHOWN = 3;

/** Names what git ignores in a folder, which goes with it and is in no repository. */
export function ignoredIn(names: readonly string[]) {
  const more = names.length - IGNORED_SHOWN;
  const shown = names.slice(0, IGNORED_SHOWN).join(", ");
  return `Git ignores ${shown}${more > 0 ? ` and ${more} more` : ""}: deleted too`;
}

/** Names the unsaved work that goes with a folder; empty when there is none. */
export const lostIn = (one: { uncommitted: number; unbranched: number }) =>
  [
    one.uncommitted > 0 && count(one.uncommitted, "file not committed", "files not committed"),
    one.unbranched > 0 && count(one.unbranched, "commit found nowhere else", "commits found nowhere else"),
  ]
    .filter(Boolean)
    .join(", ");
