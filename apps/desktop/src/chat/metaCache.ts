import type { ThreadMeta } from "../protocol/ThreadMeta";

const LATEST = "feresa.meta.latest";
const PICKS = "feresa.meta.picks";
// The core's rules for what a new chat starts on (crates/core/src/prefs.rs): the owner's own picks,
// never Plan, and "auto" when no mode was ever picked.
const PLAN_MODE = "plan";
const DEFAULT_MODE = "auto";

export const emptyMeta: ThreadMeta = {
  models: [],
  efforts: [],
  modes: [],
  slash_commands: [],
  rate_limits: [],
  mcp_servers: [],
};

type Latest = Pick<ThreadMeta, "model" | "effort" | "mode" | "models" | "efforts" | "model_efforts" | "modes">;

const byThread = new Map<string, ThreadMeta>();

function latest(): Latest | undefined {
  try {
    const stored = localStorage.getItem(LATEST);
    return stored === null ? undefined : (JSON.parse(stored) as Latest);
  } catch {
    return undefined;
  }
}

/** What a chat shows before its snapshot arrives: its own last meta, else the pickers of the last chat seen. */
export function seedMeta(threadId: string): ThreadMeta {
  return byThread.get(threadId) ?? { ...emptyMeta, ...latest() };
}

type Picks = Pick<ThreadMeta, "model" | "effort" | "mode">;

function picks(): Picks {
  try {
    return JSON.parse(localStorage.getItem(PICKS) ?? "{}") as Picks;
  } catch {
    return {};
  }
}

/** What the owner picked in any chat; a pick of Plan stays in its chat, as in the core. */
export function rememberPick(pick: Picks): void {
  const now = picks();
  const next: Picks = {
    model: pick.model ?? now.model,
    effort: pick.effort ?? now.effort,
    mode: pick.mode !== undefined && pick.mode !== PLAN_MODE ? pick.mode : now.mode,
  };
  try {
    localStorage.setItem(PICKS, JSON.stringify(next));
  } catch {
    // A full storage only costs the start page the owner's last picks.
  }
}

/** The pickers a new chat starts on: the owner's last picks, never Plan, over the last chat's choices. */
export function latestMeta(): ThreadMeta {
  const seen = latest();
  const own = picks();
  const seenMode = seen?.mode === PLAN_MODE ? undefined : seen?.mode;
  return {
    ...emptyMeta,
    ...seen,
    model: own.model ?? seen?.model,
    effort: own.effort ?? seen?.effort,
    mode: own.mode ?? seenMode ?? DEFAULT_MODE,
  };
}

// The families Claude Code names by alias, as the core's mapper knows them.
const MODEL_FAMILIES = ["opus", "sonnet", "fable", "haiku"];

function modelFamily(model: string): string | undefined {
  return MODEL_FAMILIES.find((family) => model === family || model.startsWith(`claude-${family}-`));
}

/** The core moves a chat to the newest model of its family as its agent starts; the pick goes along. */
function followModelMove(from: string | undefined, to: string | undefined): void {
  if (from === undefined || to === undefined || from === to) return;
  const family = modelFamily(from);
  if (family === undefined || family !== modelFamily(to)) return;
  const own = picks();
  if (own.model !== from) return;
  try {
    localStorage.setItem(PICKS, JSON.stringify({ ...own, model: to }));
  } catch {
    // A full storage only costs the start page the owner's last picks.
  }
}

export function rememberMeta(threadId: string, meta: ThreadMeta): void {
  followModelMove(byThread.get(threadId)?.model, meta.model);
  byThread.set(threadId, meta);
  const { model, effort, mode, models, efforts, model_efforts, modes } = meta;
  try {
    localStorage.setItem(
      LATEST,
      JSON.stringify({ model, effort, mode, models, efforts, model_efforts, modes } satisfies Latest),
    );
  } catch {
    // A full storage only costs the next new chat its first-frame pickers.
  }
}
