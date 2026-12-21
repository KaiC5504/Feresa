import type { Connection } from "../client/connection";
import type { GithubKind } from "../protocol/GithubKind";
import type { GithubSummary } from "../protocol/GithubSummary";

const STORED = "feresa.github.summaries";
const MAX_KEPT = 200;
/** Older than this, a kept summary still shows at once but GitHub is asked again beside it. */
export const STALE_MS = 10 * 60_000;

export type Kept = { summary: GithubSummary; at: number };

export type Summaries = {
  get(projectId: string, kind: GithubKind, number: number): Kept | undefined;
  put(projectId: string, summary: GithubSummary): void;
};

const keyOf = (projectId: string, kind: GithubKind, number: number) => `${projectId}/${kind}/${number}`;

function stored(): [string, Kept][] {
  try {
    return JSON.parse(localStorage.getItem(STORED) ?? "[]") as [string, Kept][];
  } catch {
    return [];
  }
}

// One per connection, so a test's fresh fake starts from what storage holds and nothing more.
const byConnection = new WeakMap<Connection, Summaries>();

/**
 * The last summary seen of each issue and pull request, kept across sessions, tabs and window
 * restarts, so the panel's rows show their state at once instead of grey until GitHub answers.
 */
export function summariesFor(conn: Connection): Summaries {
  const known = byConnection.get(conn);
  if (known !== undefined) return known;
  const kept = new Map(stored());
  const summaries: Summaries = {
    get: (projectId, kind, number) => kept.get(keyOf(projectId, kind, number)),
    put(projectId, summary) {
      const key = keyOf(projectId, summary.kind, summary.number);
      kept.delete(key);
      kept.set(key, { summary, at: Date.now() });
      for (const oldest of kept.keys()) {
        if (kept.size <= MAX_KEPT) break;
        kept.delete(oldest);
      }
      try {
        localStorage.setItem(STORED, JSON.stringify([...kept]));
      } catch {
        // A full storage only costs the next window its first look at these rows.
      }
    },
  };
  byConnection.set(conn, summaries);
  return summaries;
}
