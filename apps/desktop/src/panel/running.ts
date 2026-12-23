import type { BackgroundTask } from "../protocol/BackgroundTask";
import type { Program } from "../protocol/Program";
import type { TaskKind } from "../protocol/TaskKind";

/** How long an ended task shows how it ended before it fades. */
export const ENDED_SHOWN_MS = 4_000;
/** The fade's length, as `.panel-task` in panel.css has it. */
export const FADE_MS = 600;

const ORDER: TaskKind[] = ["agent", "command", "monitor", "workflow"];

/** Whether a row that ended, if it did, still shows how. */
const lingers = (ended_ms: number | undefined, now: number) =>
  ended_ms === undefined || now - ended_ms < ENDED_SHOWN_MS + FADE_MS;

/** Agents whoever started them; commands, monitors and workflows only the main agent's. */
function shown(task: BackgroundTask, now: number): boolean {
  if (task.kind === "other" || (task.by_subagent === true && task.kind !== "agent")) return false;
  return lingers(task.ended?.at_ms, now);
}

/** Agents first, then commands, monitors and workflows. */
export function runningTasks(tasks: BackgroundTask[] | undefined, now: number): BackgroundTask[] {
  const list = (tasks ?? []).filter((task) => shown(task, now));
  return ORDER.flatMap((kind) => list.filter((task) => task.kind === kind));
}

export const NO_NAME = "Unnamed command";

/** The code a task goes by when Claude gave it no name. */
export function codeOf({ kind, name, detail }: BackgroundTask): string | undefined {
  if (kind !== "command" || detail === undefined) return undefined;
  const line = name.split("\n").find((it) => it.trim() !== "")?.trim() ?? "";
  const same = detail.endsWith("…") ? line.startsWith(detail.slice(0, -1)) : line === detail;
  return same ? name : undefined;
}

// Build tools keep these going for a while to make the next build faster.
const HELPERS: [RegExp, string][] = [
  [/^vctip\b/i, "Visual Studio usage reporter"],
  [/^mspdbsrv\b/i, "Visual Studio build helper"],
  [/VBCSCompiler\b/i, ".NET compiler helper"],
  [/MSBuild\b.*[/-]nodemode:/i, ".NET build helper"],
  [/GradleDaemon\b/, "Gradle build helper"],
  [/KotlinCompileDaemon\b/, "Kotlin build helper"],
];

/** The plain name of a program that a build leaves behind, doing nothing. */
export const helperName = (program: Program): string | undefined =>
  HELPERS.find(([line]) => line.test(program.name))?.[1];

/** What runs on goes by what its command was for, or else by its program. */
export function programName({ kind, name, title, from }: Program): string {
  if (title !== undefined) return title;
  // A shell left running goes by the code of its command.
  return kind === "command" || name === from ? NO_NAME : (name.split(" ")[0] ?? name);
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
