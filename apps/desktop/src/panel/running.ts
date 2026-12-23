import type { BackgroundTask } from "../protocol/BackgroundTask";
import type { Program } from "../protocol/Program";
import type { TaskKind } from "../protocol/TaskKind";

/** How long an ended task shows how it ended before it fades. */
export const ENDED_SHOWN_MS = 4_000;
/** The fade's length, as `.panel-task` in panel.css has it. */
export const FADE_MS = 600;

export type TaskGroup = { kind: TaskKind; title: string; tasks: BackgroundTask[] };

const GROUPS: { kind: TaskKind; title: string }[] = [
  { kind: "agent", title: "Agents" },
  { kind: "command", title: "Commands" },
  { kind: "monitor", title: "Monitors" },
  { kind: "workflow", title: "Workflows" },
];

/** Whether a row that ended, if it did, still shows how. */
const lingers = (ended_ms: number | undefined, now: number) =>
  ended_ms === undefined || now - ended_ms < ENDED_SHOWN_MS + FADE_MS;

/** Agents whoever started them; commands, monitors and workflows only the main agent's. */
function shown(task: BackgroundTask, now: number): boolean {
  if (task.kind === "other" || (task.by_subagent === true && task.kind !== "agent")) return false;
  return lingers(task.ended?.at_ms, now);
}

export function runningGroups(tasks: BackgroundTask[] | undefined, now: number): TaskGroup[] {
  const list = (tasks ?? []).filter((task) => shown(task, now));
  return GROUPS.map((group) => ({ ...group, tasks: list.filter((task) => task.kind === group.kind) })).filter(
    (group) => group.tasks.length > 0,
  );
}

/** What runs on after its command. `seen` has the ids shown before: what ended unseen is no news. */
export function backgroundPrograms(programs: Program[] | undefined, seen: ReadonlySet<string>, now: number): Program[] {
  return (programs ?? []).filter(
    (program) =>
      program.kind === "background" &&
      (program.ended === undefined || seen.has(program.id)) &&
      lingers(program.ended?.at_ms, now),
  );
}

export function elapsed(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m ${s % 60}s`;
  return `${Math.floor(m / 60)}h ${m % 60}m`;
}
