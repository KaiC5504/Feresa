import type { createFakeConnection } from "../client/fake";
import type { Session } from "../protocol/Session";
import type { Thread } from "../protocol/Thread";
import type { Waiting } from "../protocol/Waiting";

type Seed = Parameters<typeof createFakeConnection>[0];

const wakes = Date.now() + 25 * 60_000;

/** A project's icon, as its core would send one. */
const icon = (from: string, to: string, shape: string) =>
  `data:image/svg+xml,${encodeURIComponent(
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><defs><linearGradient id="g" x2="1" y2="1"><stop stop-color="${from}"/><stop offset="1" stop-color="${to}"/></linearGradient></defs><path fill="url(#g)" d="M0 0h64v64H0z"/><path fill="#fff" d="${shape}"/></svg>`,
  )}`;

export const ICONS: Record<string, string> = {
  feresa: icon("#101418", "#2e7ab8", "M32 10C34 28 36 30 54 32C36 34 34 36 32 54C30 36 28 34 10 32C28 30 30 28 32 10Z"),
  canvasalert: icon("#ff8a5c", "#d6336c", "M32 12a14 14 0 0 1 14 14v12l5 8H13l5-8V26a14 14 0 0 1 14-14z"),
};

/** What each session waits for; for `toast` Feresa does, so its chat is at rest. */
const WAITS: Record<string, Waiting> = {
  toast: { what: "the checks of #568" },
  snooze: { what: "Test what changed" },
  "lock-after-sleep": { until_ms: wakes },
};

const waiting = (session: Session): Session => {
  const waits = WAITS[session.id];
  if (waits === undefined) return session;
  return { ...session, waiting: waits, status: session.id === "toast" ? "idle" : "running" };
};

const chatWaiting = (chat: Thread): Thread => {
  const waits = chat.session_id === "toast" ? undefined : WAITS[chat.session_id];
  return waits === undefined ? chat : { ...chat, status: "idle", waiting: waits };
};

/** `seed` with sessions that wait for a command, a pull request's checks and a wake-up, and with project icons. */
export function withWaits(seed: Seed): Seed {
  const snapshots = Object.fromEntries(
    Object.entries(seed.snapshots).map(([id, { thread, meta, ...rest }]) => {
      const wake_ups = [{ id: "w1", prompt: "See whether the overnight run is through", at_ms: wakes }];
      return [id, { ...rest, thread: chatWaiting(thread), meta: thread.session_id === "lock-after-sleep" ? { ...meta, wake_ups } : meta }];
    }),
  );
  return {
    ...seed,
    projects: seed.projects.map((p) => (ICONS[p.id] === undefined ? p : { ...p, icon: ICONS[p.id] })),
    sessions: seed.sessions.map(waiting),
    threads: seed.threads.map(chatWaiting),
    snapshots,
  };
}
