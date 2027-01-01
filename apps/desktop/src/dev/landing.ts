import type { createFakeConnection } from "../client/fake";
import type { AfterMerge } from "../protocol/AfterMerge";
import type { Item } from "../protocol/Item";

type Seed = Parameters<typeof createFakeConnection>[0];

const STAGE = "git fetch\ngit merge --ff-only origin/main\npwsh tools/stage.ps1 -AfterCI";
const INSTALL = "python scripts/mac.py phone";

const suggestions: (Omit<AfterMerge, "revision" | "thread_id"> & { session: string })[] = [
  {
    id: "a-stage",
    session: "toast",
    project_id: "feresa",
    project: "Feresa",
    command: STAGE,
    why: "The script that stages the newest build was renamed.",
    before: "pwsh tools/update.ps1 -AfterCI",
    state: "open",
  },
  {
    id: "a-install",
    session: "toast",
    project_id: "feresa",
    project: "Feresa",
    command: INSTALL,
    why: "The iPhone app is installed by hand after each change so far.",
    app_paths: ["ios", "crates/phone", "crates/phone-protocol"],
    state: "open",
  },
  {
    id: "a-install-first",
    session: "widget-date",
    project_id: "canvasalert",
    project: "CanvasAlert",
    command: "python scripts/phone.py",
    why: "Puts each merged version on the iPhone.",
    app_paths: [],
    state: "approved",
  },
  {
    id: "a-install-older",
    session: "widget-date",
    project_id: "canvasalert",
    project: "CanvasAlert",
    command: INSTALL,
    why: "The script was renamed.",
    app_paths: ["ios"],
    state: "replaced",
  },
  {
    id: "a-install-again",
    session: "widget-date",
    project_id: "canvasalert",
    project: "CanvasAlert",
    command: `${INSTALL} --release`,
    why: "The script was renamed, and most merges do not touch the app.",
    before: "python scripts/phone.py",
    app_paths: ["ios"],
    app_paths_before: [],
    state: "open",
  },
];

/** `seed` with a session in each state of a merge by itself, and the cards of commands suggested for after it. */
export function withLanding(seed: Seed): Seed {
  const snapshots = { ...seed.snapshots };
  const afterMerges = suggestions.map(({ session, ...suggestion }): AfterMerge => {
    const chat = `${session}-claude`;
    const snapshot = snapshots[chat]!;
    const card: Item = {
      id: `card-${suggestion.id}`,
      at_ms: Date.now(),
      body: { type: "after_merge_card", suggestion_id: suggestion.id, command: suggestion.command, status: "done" },
    };
    snapshots[chat] = { ...snapshot, total_items: snapshot.total_items + 1, items: [...snapshot.items, card] };
    return { ...suggestion, revision: 1, thread_id: chat };
  });
  return {
    ...seed,
    snapshots,
    landings: [
      { session_id: "toast", pull: 521, done: 18, total: 23 },
      { session_id: "worktree-cleanup", pull: 519, done: 0, total: 0, after: "runs" },
      { session_id: "resume", pull: 517, done: 4, total: 23, trouble: "gh is signed out. Run gh auth login." },
      { session_id: "widget-date", pull: 84, done: 0, total: 0, after: "installs" },
      {
        session_id: "lock-after-sleep",
        pull: 31,
        done: 0,
        total: 0,
        after: "away",
        needs: "Unlock the iPhone and keep it on the Mac's Wi-Fi",
      },
    ],
    afterMerges,
  };
}
