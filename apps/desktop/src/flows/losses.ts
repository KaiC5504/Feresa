import type { DeleteCheck } from "../protocol/DeleteCheck";
import type { MadeCheck } from "../protocol/MadeCheck";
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

/** The session's own branch, where deleting the session may take it along. */
export const ownBranchIn = ({ worktree }: DeleteCheck) =>
  worktree === undefined || worktree.branch_kept || worktree.branch === "" ? undefined : worktree;

/** The commits that go with the session's branch and are saved nowhere else, in words; empty when there are none. */
export const lostWithBranch = (check: DeleteCheck) => {
  const unpushed = ownBranchIn(check)?.unpushed ?? 0;
  return unpushed > 0 ? count(unpushed, "commit found nowhere else", "commits found nowhere else") : "";
};

/** A folder with unsaved work; `what` it is to its session, where that has to be said. */
export type Losing = Unsaved & { path: string; what?: string };

/** The folders a check found unsaved work in, the session's own worktree first. */
export function losingIn({ worktree, made = [] }: DeleteCheck): Losing[] {
  const spelled = (path: string) => `${path.replaceAll("\\", "/").toLowerCase()}/`;
  const temps = made.filter((one) => one.kind === "temp").map((one) => spelled(one.path));
  const whatIs = ({ kind, path }: MadeCheck) => {
    if (kind === "chat") return "its own folder";
    // The core calls every repository in the temp files a worktree.
    return temps.some((temp) => spelled(path).startsWith(temp)) ? "a repository in its temp files" : "a worktree it made";
  };
  const all = [...(worktree === undefined ? [] : [{ ...worktree, what: "its worktree" }]), ...made.map((one) => ({ ...one, what: whatIs(one) }))];
  return all.filter((one) => lostIn(one) !== "");
}
