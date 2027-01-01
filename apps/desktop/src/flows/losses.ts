import type { DeleteCheck } from "../protocol/DeleteCheck";
import type { MadeKind } from "../protocol/MadeKind";

export const count = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;

export const nameOf = (path: string) => path.split(/[\\/]/).filter(Boolean).pop() ?? path;

const IGNORED_SHOWN = 3;

/** Names what git ignores in a folder, which goes with it and is in no repository. */
export function ignoredIn(names: readonly string[]) {
  const more = names.length - IGNORED_SHOWN;
  const shown = names.slice(0, IGNORED_SHOWN).join(", ");
  return `Git ignores ${shown}${more > 0 ? ` and ${more} more` : ""}: deleted too`;
}

type Unsaved = { uncommitted: number; unbranched: number; kind?: MadeKind };

/** The unsaved work that goes with a folder, by kind. */
export const lossesOf = ({ uncommitted, unbranched, kind }: Unsaved) => [
  uncommitted > 0 &&
    (kind === "chat"
      ? count(uncommitted, "file kept nowhere else", "files kept nowhere else")
      : count(uncommitted, "file not committed", "files not committed")),
  unbranched > 0 && count(unbranched, "commit found nowhere else", "commits found nowhere else"),
];

/** The same in one line; empty when there is none. */
export const lostIn = (one: Unsaved) => lossesOf(one).filter(Boolean).join(", ");

/** The folders a check found unsaved work in, the session's own worktree first. */
export const losingIn = ({ worktree, made = [] }: DeleteCheck): (Unsaved & { path: string })[] =>
  [...(worktree === undefined ? [] : [worktree]), ...made].filter((one) => lostIn(one) !== "");

const WHAT: Record<MadeKind, string> = {
  temp: "a repository in its temp files",
  worktree: "a worktree it made",
  chat: "its own folder",
};

/** What a folder is to its session. */
export const whatIs = (kind?: MadeKind) => (kind === undefined ? "its worktree" : WHAT[kind]);
