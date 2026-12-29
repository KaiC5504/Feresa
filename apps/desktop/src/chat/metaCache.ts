import type { ThreadMeta } from "../protocol/ThreadMeta";
import { readStored, writeStored } from "../state/stored";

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

const latest = () => readStored<Latest | undefined>(LATEST, undefined);

/** What a chat shows before its snapshot arrives: its own last meta, else the pickers of the last chat seen. */
export function seedMeta(threadId: string): ThreadMeta {
  return byThread.get(threadId) ?? { ...emptyMeta, ...latest() };
}

type Picks = Pick<ThreadMeta, "model" | "effort" | "mode">;

const picks = () => readStored<Picks>(PICKS, {});

/** What the owner picked in any chat; a pick of Plan stays in its chat, as in the core. */
export function rememberPick(pick: Picks): void {
  const now = picks();
  const next: Picks = {
    model: pick.model ?? now.model,
    effort: pick.effort ?? now.effort,
    mode: pick.mode !== undefined && pick.mode !== PLAN_MODE ? pick.mode : now.mode,
  };
  writeStored(PICKS, JSON.stringify(next));
}

// The core's rule (newest_of_family in crates/agents/src/claude/map.rs): a family's model by its full
// name, such as claude-opus-5-5, starts on the family's alias, which stands for the family's newest.
const FULL_NAME = /^claude-(opus|sonnet|fable|haiku)-\d+(-\d+)*(-\d{8})?$/;

function newestOfFamily(model: string | undefined, models: ThreadMeta["models"] | undefined): string | undefined {
  const family = model === undefined ? undefined : FULL_NAME.exec(model)?.[1];
  return family !== undefined && models?.some((m) => m.id === family) ? family : model;
}

/** The pickers a new chat starts on: the owner's last picks, never Plan, over the last chat's choices. */
export function latestMeta(): ThreadMeta {
  const seen = latest();
  const own = picks();
  const seenMode = seen?.mode === PLAN_MODE ? undefined : seen?.mode;
  return {
    ...emptyMeta,
    ...seen,
    model: newestOfFamily(own.model ?? seen?.model, seen?.models),
    effort: own.effort ?? seen?.effort,
    mode: own.mode ?? seenMode ?? DEFAULT_MODE,
  };
}

/** The pickers once `model` is picked, before the core has told of it. */
export const withModel = (meta: ThreadMeta, model: string, effort?: string): ThreadMeta => ({
  ...meta,
  model,
  effort: effort ?? meta.effort,
  efforts: meta.model_efforts?.find((m) => m.model === model)?.efforts ?? meta.efforts,
});

export function rememberMeta(threadId: string, meta: ThreadMeta): void {
  byThread.set(threadId, meta);
  const { model, effort, mode, models, efforts, model_efforts, modes } = meta;
  writeStored(LATEST, JSON.stringify({ model, effort, mode, models, efforts, model_efforts, modes } satisfies Latest));
}
