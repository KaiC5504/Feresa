export const count = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

export const nameOf = (path: string) => path.split(/[\\/]/).filter(Boolean).pop() ?? path;

/** Names the unsaved work that goes with a folder; empty when there is none. */
export const lostIn = (one: { uncommitted: number; unbranched: number }) =>
  [
    one.uncommitted > 0 && count(one.uncommitted, "file not committed", "files not committed"),
    one.unbranched > 0 && count(one.unbranched, "commit found nowhere else", "commits found nowhere else"),
  ]
    .filter(Boolean)
    .join(", ");
