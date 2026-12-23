import type { AtWork } from "../protocol/AtWork";
import type { DeviceUpdate } from "../protocol/DeviceUpdate";
import type { RunningThing } from "../protocol/RunningThing";
import type { Going } from "../state/sessions";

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

function doneFirst({ agents, moves, commands }: AtWork): string {
  const counted = [
    [agents, "agent"],
    [moves, "move"],
    [commands, "command"],
  ] as const;
  const parts = counted.flatMap(([n, what]) => (n === 0 ? [] : [`${n} ${what}${n === 1 ? "" : "s"}`]));
  if (parts.length === 0) return "it is idle";
  return `${parts.join(" and ")} ${agents + moves + commands === 1 ? "is" : "are"} done`;
}

/** Where a newer version for another device stands. */
export function updateWords({ built_ms, state }: DeviceUpdate, now = Date.now()): string {
  const version = `version of ${dayAndTime(built_ms, now)}`;
  switch (state.type) {
    case "off":
      return `Gets the ${version} once it is on.`;
    case "sending":
      return `Getting the ${version}, ${megabytes(state.sent)} of ${megabytes(state.total)} MB`;
    case "waiting":
      return `The ${version} is there and goes in once ${doneFirst(state.work)}.`;
    case "failed":
      return `The ${version} could not be sent. ${state.why}`;
  }
}

export function minutesLeft(until: number, now: number): string {
  const seconds = Math.max(0, Math.ceil((until - now) / 1000));
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

/** What stopping Feresa on this device does to a move under way. */
export function whenStopped({ title, device, arriving, handing }: Going): string {
  if (arriving)
    return handing
      ? `“${title}” is arriving from ${device} and may already belong to this PC. It finishes arriving once Feresa runs here again.`
      : `The move of “${title}” from ${device} stops, and the session stays on ${device}.`;
  return handing
    ? `${device} is taking over “${title}” and cannot start it until Feresa runs on this PC again.`
    : `The move of “${title}” to ${device} is called off, and the session stays here.`;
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
