import type { createFakeConnection } from "../client/fake";
import type { Item } from "../protocol/Item";

type Seed = Parameters<typeof createFakeConnection>[0];

const SESSION = "toast";

/** `seed` with a session in each state of a merge by itself, and a command suggested for after it. */
export function withLanding(seed: Seed): Seed {
  const chat = `${SESSION}-claude`;
  const snapshot = seed.snapshots[chat]!;
  const command = "git fetch\ngit merge --ff-only origin/main\npwsh tools/stage.ps1 -AfterCI";
  const card: Item = {
    id: "after-merge",
    at_ms: Date.now(),
    body: { type: "after_merge_card", suggestion_id: "a-stage", command, status: "done" },
  };
  return {
    ...seed,
    snapshots: { ...seed.snapshots, [chat]: { ...snapshot, total_items: snapshot.total_items + 1, items: [...snapshot.items, card] } },
    landings: [
      { session_id: SESSION, pull: 521, done: 18, total: 23 },
      { session_id: "worktree-cleanup", pull: 519, done: 0, total: 0, after: "runs" },
      { session_id: "resume", pull: 517, done: 4, total: 23, trouble: "gh is signed out. Run gh auth login." },
    ],
    afterMerges: [
      {
        id: "a-stage",
        revision: 1,
        thread_id: chat,
        project_id: "feresa",
        project: "Feresa",
        command,
        why: "The script that stages the newest build was renamed.",
        before: "pwsh tools/update.ps1 -AfterCI",
        state: "open",
      },
    ],
  };
}
