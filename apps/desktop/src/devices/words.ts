import type { Move } from "../protocol/Move";
import type { RunningThing } from "../protocol/RunningThing";

const MINUTE = 60_000;
const DAY = 24 * 60 * MINUTE;

/** "today, 18:42", "yesterday, 18:20", "14 Dec, 09:05". */
export function dayAndTime(ms: number, now = Date.now()): string {
  const date = new Date(ms);
  const day = date.toDateString();
  const time = date.toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
  if (day === new Date(now).toDateString()) return `today, ${time}`;
  if (day === new Date(now - DAY).toDateString()) return `yesterday, ${time}`;
  return `${date.toLocaleDateString("en-GB", { day: "numeric", month: "short" })}, ${time}`;
}

/** Whole megabytes as a transfer counts them; what is there but smaller is still 1. */
export function megabytes(bytes: number): number {
  return bytes === 0 ? 0 : Math.max(1, Math.round(bytes / 1_000_000));
}

export function minutesLeft(until: number, now: number): string {
  const seconds = Math.max(0, Math.ceil((until - now) / 1000));
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

/** What stopping Feresa on this device does to a move under way. */
export function whenStopped(move: Move, title: string): string {
  const handing = move.phase.type === "handing_over";
  if (move.arriving !== undefined)
    return handing
      ? `“${title}” is arriving from ${move.device} and may already belong to this PC. It finishes arriving once Feresa runs here again.`
      : `The move of “${title}” from ${move.device} stops, and the session stays on ${move.device}.`;
  return handing
    ? `${move.device} is taking over “${title}” and cannot start it until Feresa runs on this PC again.`
    : `The move of “${title}” to ${move.device} is called off, and the session stays here.`;
}

function runningFor(ms: number): string {
  const minutes = Math.floor(ms / MINUTE);
  if (minutes < 1) return "just started";
  return minutes < 60 ? `${minutes}m` : `${Math.floor(minutes / 60)}h ${minutes % 60}m`;
}

export type RunningLine = { kind: RunningThing["kind"]; text: string; end: string };

function textOf({ kind, name }: RunningThing): string {
  switch (kind) {
    case "chat":
      return `Chat “${name}” is mid-answer`;
    case "question":
      return `Chat “${name}” waits for your answer`;
    case "background_agent":
      return `Background agent “${name}”`;
    case "background_command":
      return name;
    case "terminal":
      return `A program in ${name}`;
    case "other_session":
      return `“${name}” is mid-answer in the same folder`;
  }
}

function endOf(thing: RunningThing, now: number): string {
  // Its own words already say what it waits for.
  if (thing.kind === "question") return "";
  if (!thing.can_wait) return "never ends by itself";
  if (!thing.can_stop) return "can only be waited for";
  return thing.started_ms === undefined ? "" : runningFor(now - thing.started_ms);
}

/** What still runs, a line each, with the background agents counted together. */
export function runningLines(running: RunningThing[], now = Date.now()): RunningLine[] {
  const agents = running.filter((thing) => thing.kind === "background_agent");
  const line = (thing: RunningThing) => ({ kind: thing.kind, text: textOf(thing), end: endOf(thing, now) });
  if (agents.length < 2) return running.map(line);
  const oldest = agents.reduce((a, b) => ((b.started_ms ?? now) < (a.started_ms ?? now) ? b : a));
  const together = { ...line(oldest), text: `${agents.length} background agents` };
  return running.flatMap((thing) => (thing === agents[0] ? [together] : agents.includes(thing) ? [] : [line(thing)]));
}

/** What waiting would do, or why it is no way forward here. */
export function waitWords(running: RunningThing[]): { possible: boolean; text: string } {
  const endless = running.filter((thing) => !thing.can_wait);
  if (endless.length === 0)
    return { possible: true, text: running.length === 1 ? "Moves once this is done." : "Moves once these are done." };
  const question = endless.find((thing) => thing.kind === "question");
  if (question !== undefined) return { possible: false, text: `Chat “${question.name}” needs your answer first.` };
  const { kind, name } = endless[0]!;
  return { possible: false, text: `${kind === "terminal" ? `The program in ${name}` : name} never ends by itself.` };
}

/** What stopping would do: what can only be waited for is waited for. */
export function stopWords(running: RunningThing[]): { possible: boolean; text: string } {
  const waited = running.filter((thing) => !thing.can_stop);
  if (waited.length === running.length) return { possible: false, text: "Nothing here can be stopped." };
  const cut = running.some((thing) => thing.kind === "chat" && thing.can_stop);
  const when =
    waited.length === 0
      ? "Moves now."
      : `Stops the rest and moves once ${waited.map((thing) => `“${thing.name}”`).join(" and ")} is done.`;
  return { possible: true, text: cut ? `${when} The cut-off answer carries on there.` : when };
}
