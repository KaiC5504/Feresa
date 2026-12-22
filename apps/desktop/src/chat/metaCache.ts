import type { SlashCommand } from "../protocol/SlashCommand";
import type { ThreadMeta } from "../protocol/ThreadMeta";

const LATEST = "feresa.meta.latest";
const PICKS = "feresa.meta.picks";
const COMMANDS = "feresa.commands";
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

export function rememberMeta(threadId: string, meta: ThreadMeta): void {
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

const commandsKey = (projectId: string) => `${COMMANDS}.project.${projectId}`;
const SHARED_COMMANDS = `${COMMANDS}.shared`;
// Claude Code ends a command's description with where it comes from, such as "(user)" or "(project)".
const OF_PROJECT = /\(project\b[^()]*\)$/;
// The picker shows one line of a description, and some skills' run past a thousand characters.
const DESCRIPTION_KEPT = 200;

type Reported = { at: number; commands: SlashCommand[] };

function storedCommands(key: string): Reported | undefined {
  try {
    return (JSON.parse(localStorage.getItem(key) ?? "null") as Reported | null) ?? undefined;
  } catch {
    return undefined;
  }
}

/** The commands Claude Code reported in one of the project's chats, for its start page; a list from before the kept one is ignored. */
export function rememberCommands(projectId: string, commands: SlashCommand[], at: number): void {
  // A chat whose Claude has not started yet has none.
  if (commands.length === 0) return;
  const keep = (key: string, list: SlashCommand[]) => {
    if (at < (storedCommands(key)?.at ?? 0)) return;
    const short = list.map(({ name, description }) => ({ name, description: description.slice(0, DESCRIPTION_KEPT) }));
    localStorage.setItem(key, JSON.stringify({ at, commands: short } satisfies Reported));
  };
  try {
    keep(commandsKey(projectId), commands);
    keep(SHARED_COMMANDS, commands.filter((c) => !OF_PROJECT.test(c.description)));
  } catch {
    // A full storage only costs the start page its commands.
  }
}

/** The project's commands, or before any of its chats reported them, those that belong to no project. */
export function rememberedCommands(projectId: string): SlashCommand[] {
  return (storedCommands(commandsKey(projectId)) ?? storedCommands(SHARED_COMMANDS))?.commands ?? [];
}
