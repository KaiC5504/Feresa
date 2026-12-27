import type { Area, Hole } from "../../src/browser/shell";
import type { Cursor } from "../../src/shell/inPlace";
import type { Stored } from "./stored";

// What the two windows say to each other. The older one can be of any build that starts the new one with this flag, so a
// change here needs another flag (`LEAVES_PAGES` in `crates/shell/src/takeover.rs`).

export const PIPE = "\\\\.\\pipe\\";

/** What the new interface goes on with. `carried` and `typed`, which is a part of it, are as `src/shell/carry.ts` packs them. */
export type Given = { stored: Stored; carried: string; typed: string };

/** The page in front, if one is to be seen, and what lies over it, in the interface's pixels. */
export type Shows = { id: string | null; area?: Area; holes: Hole[] };

/** `isLast`: the new one starts again once more at most, and the older one holds the keys from here on. */
export type Switch = { window: number; pid: number; shows: Shows; isLast: boolean };
/**
 * Without `again` the new window is the one of Feresa now, and `takesFocus` when the owner was in the older interface.
 * What they type there from the last look on comes as `typed`, a key at a time.
 */
export type Switched = { again: Given } | { takesFocus: boolean; pid: number; cursor: Cursor | null };

/** One method of the older interface's `BrowserShell`. */
export type Call = { method: string; args: unknown[] };
