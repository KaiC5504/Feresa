import { count } from "../flows/losses";
import type { AtWork } from "../protocol/AtWork";
import type { DeviceUpdate } from "../protocol/DeviceUpdate";
import type { DeviceUpdateState } from "../protocol/DeviceUpdateState";
import type { FilesSent } from "../protocol/FilesSent";
import type { FilesSentState } from "../protocol/FilesSentState";
import type { LocalFile } from "../protocol/LocalFile";
import type { LocalFiles } from "../protocol/LocalFiles";
import type { LocalFileState } from "../protocol/LocalFileState";
import type { RunningThing } from "../protocol/RunningThing";
import { shownSize } from "../picker/listing";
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

function doneFirst({ agents, moves, commands, files, screens }: AtWork): string {
  const work = [
    [agents, "agent"],
    [moves, "move"],
    [commands, "command"],
    [files, "transfer"],
    [screens, "shown screen"],
  ] as const;
  const parts = work.flatMap(([n, what]) => (n === 0 ? [] : [count(n, what)]));
  if (parts.length === 0) return "it is idle";
  return `${parts.join(" and ")} ${agents + moves + commands + files + screens === 1 ? "is" : "are"} done`;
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

/** How much of what goes to a device is there, in percent, while it is on its way. */
export function partOf(state: DeviceUpdateState | FilesSentState): number | undefined {
  if (state.type === "placing") return 100;
  if (state.type !== "sending") return undefined;
  return state.total === 0 ? 0 : (state.sent / state.total) * 100;
}

/** What goes on with a device, in a word for its tile; while it is off that says more than what failed. */
export type Doing = { text: string; part?: number; failed?: boolean };

export function doing(on: boolean, files?: FilesSent, update?: DeviceUpdate): Doing | undefined {
  if (files !== undefined && onTheWay(files)) return { text: "Sending", part: partOf(files.state) ?? 0 };
  if (update?.state.type === "sending") return { text: "Updating", part: partOf(update.state) };
  if (!on) return undefined;
  if (files?.state.type === "failed") return { text: "Files not sent", failed: true };
  if (update?.state.type === "failed") return { text: "Update not sent", failed: true };
  return undefined;
}

const FILE_STATES: Record<LocalFileState, string> = {
  new: "Not there yet",
  newer: "Newer here",
  older: "Newer there",
  both: "Changed on both",
  different: "Different there",
};

/** How a file stands against the one on the other device, or what sending it does to that one. */
export const fileWords = ({ state }: LocalFile, ticked: boolean) =>
  ticked && state !== "new" && state !== "newer" ? "Replaces the one there" : FILE_STATES[state];

/** What would go, and what waits for the owner to decide. */
export function amountWords(ticked: LocalFile[], others: LocalFile[]): string {
  const bytes = ticked.reduce((sum, file) => sum + file.bytes, 0);
  const going = ticked.length === 0 ? [] : [`${count(ticked.length, "file")}, ${shownSize(bytes)}`];
  const undecided = others.filter((file) => file.state !== "new" && file.state !== "newer");
  const kinds = new Set(undecided.map((file) => file.state));
  if (kinds.size > 1) return [...going, `${undecided.length} differ`].join(" · ");
  const [kind] = kinds;
  const open = kind === undefined ? [] : [`${undecided.length} ${FILE_STATES[kind].toLowerCase()}`];
  return [...going, ...open].join(" · ") || "Nothing ticked";
}

/** What of a project never goes along. */
export function staysWords({ folders, left_out }: LocalFiles): string[] {
  const some = (names: string[]) => {
    const [shown, more] = [names.slice(0, 4), names.length - 4];
    if (more > 0) return `${shown.join(", ")} and ${more} more`;
    return shown.length < 2 ? shown.join("") : `${shown.slice(0, -1).join(", ")} and ${shown.at(-1)}`;
  };
  return [
    ...(folders.length === 0 ? [] : [`${some(folders)} ${folders.length === 1 ? "stays" : "stay"} here.`]),
    ...(left_out.length === 0 ? [] : [`Never sent: ${some(left_out)}.`]),
  ];
}

/** Whether a project has nothing to send and nothing to say. */
export const isUpToDate = ({ files, problem, missing_project, left_out }: LocalFiles) =>
  files.length === 0 && problem === undefined && missing_project === undefined && left_out.length === 0;

/** What a project says when none of its files can be sent, but it is not up to date either. */
export function settledWords({ problem, missing_project, left_out }: LocalFiles): string {
  if (problem !== undefined) return problem;
  if (missing_project !== undefined) return "Not there yet";
  return `Nothing to send. ${staysWords({ files: [], folders: [], left_out })[0]}`;
}

export const onTheWay = (files: FilesSent | undefined) =>
  files !== undefined && ["packing", "sending", "placing"].includes(files.state.type);

export const canCancel = ({ state }: FilesSent) => ["waiting", "packing", "sending"].includes(state.type);

export const filesWhenStopped = (device: string) => `The files on their way to ${device} stop and have to be sent again.`;

/** How a batch of files goes or went. */
export function filesWords({ count: sent, to, whole_project, state }: FilesSent, device: string, now = Date.now()): string {
  const all = whole_project ? to : count(sent, "file");
  const target = whole_project ? device : to;
  switch (state.type) {
    case "waiting":
      return `${all} ${sent === 1 ? "waits" : "wait"} until Feresa is opened on ${device}`;
    case "packing":
      return `Packing ${all} for ${device}`;
    case "sending":
      return `Sending ${all} to ${target}, ${shownSize(state.sent)} of ${shownSize(state.total)}`;
    case "placing":
      return `Putting ${all} in place`;
    case "done": {
      const when = dayAndTime(state.ended_ms, now);
      if (state.placed === 0) return `Nothing was put into ${target}, ${when}.`;
      return `Sent ${state.placed === sent ? all : `${state.placed} of ${all}`} to ${target}, ${when}.`;
    }
    case "failed":
      return `${whole_project ? to : `The files for ${to}`} did not go through. ${state.why}`;
    case "stopped":
      return `Cancelled. Nothing was changed on ${device}.`;
  }
}

/** "1:58". */
export const clock = (seconds: number) => `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;

export const minutesLeft = (until: number, now: number) => clock(Math.max(0, Math.ceil((until - now) / 1000)));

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
