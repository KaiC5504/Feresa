import { count } from "../flows/losses";
import type { AtWork } from "../protocol/AtWork";
import type { DefaultBranch } from "../protocol/DefaultBranch";
import type { DefaultBranches } from "../protocol/DefaultBranches";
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
  not_compared: "Not compared",
  refused: "Not compared",
};

const isCompared = ({ state }: LocalFile) => state !== "not_compared" && state !== "refused";

/** Whether it was changed there, or may have been. */
export const isAtOdds = (file: LocalFile) => isCompared(file) && file.state !== "new" && file.state !== "newer";

/** How a file stands against the one on the other device, or what sending it does to that one. */
export function fileWords(file: LocalFile, ticked: boolean, device: string): string {
  if (file.state === "refused") return `Update Feresa on ${device} to send it`;
  if (ticked && isAtOdds(file)) return "Replaces the one there";
  return file.key === undefined ? FILE_STATES[file.state] : `${FILE_STATES[file.state]}, ${file.key}`;
}

/** What would go, and what waits for the owner to decide. */
export function amountWords(ticked: LocalFile[], others: LocalFile[]): string {
  const bytes = ticked.reduce((sum, file) => sum + file.bytes, 0);
  const going = ticked.length === 0 ? [] : [`${count(ticked.length, "file")}, ${shownSize(bytes)}`];
  const undecided = others.filter(isAtOdds);
  const kinds = new Set(undecided.map((file) => file.state));
  if (kinds.size > 1) return [...going, `${undecided.length} differ`].join(" · ");
  const [kind] = kinds;
  const open = kind === undefined ? [] : [`${undecided.length} ${FILE_STATES[kind].toLowerCase()}`];
  return [...going, ...open].join(" · ") || "Nothing ticked";
}

function some(names: string[]): string {
  const [shown, more] = [names.slice(0, 4), names.length - 4];
  if (more > 0) return `${shown.join(", ")} and ${more} more`;
  return shown.length < 2 ? shown.join("") : `${shown.slice(0, -1).join(", ")} and ${shown.at(-1)}`;
}

/** What of a project does not go along from here. */
export function staysWords({ folders, left_out, only_there }: LocalFiles, device: string): string[] {
  return [
    ...(only_there.length === 0 ? [] : [`Only on ${device}: ${some(only_there)}. Send ${only_there.length === 1 ? "it" : "them"} from there.`]),
    ...(folders.length === 0 ? [] : [`${some(folders)} ${folders.length === 1 ? "stays" : "stay"} here.`]),
    ...(left_out.length === 0 ? [] : [`Never sent: ${some(left_out)}.`]),
  ];
}

/** Whether the files of a project leave nothing to send, to decide or to tell. */
export const saysNothing = ({ files, only_there, problem, missing_project, left_out }: LocalFiles) =>
  files.length + only_there.length + left_out.length === 0 && problem === undefined && missing_project === undefined;

/** Whether the files alone already tell something, before the default branch was compared. */
export const saysMore = ({ files, only_there, problem }: LocalFiles) =>
  problem !== undefined || only_there.length > 0 || files.some(isCompared);

/** Whether both devices could tell how the default branch stands. */
export const isTold = (branches: DefaultBranches | string | undefined) =>
  typeof branches === "object" && [branches.here, branches.there].every(({ state }) => state.type !== "unchecked");

const isSame = (branches: DefaultBranches | string | undefined) =>
  typeof branches === "object" && [branches.here, branches.there].every(({ state }) => state.type === "same");

/** Whether the default branch and every local file are the same on both devices. */
export const isUpToDate = (local: LocalFiles, branches: DefaultBranches | string | undefined) => saysNothing(local) && isSame(branches);

/**
 * How a project stands on the two devices. "Up to date" takes the default branch and every local file to be the same,
 * and is only claimed once `isChecked`.
 */
function filesStand(
  local: LocalFiles,
  ticked: LocalFile[],
  branches: DefaultBranches | string | undefined,
  device: string,
  isChecked: boolean,
): string {
  if (local.problem !== undefined) return local.problem;
  if (local.missing_project !== undefined) return "Not there yet";
  const { files, left_out, only_there } = local;
  const compared = files.filter(isCompared);
  const unknown = files.filter((file) => !isCompared(file)).map((file) => file.path);
  const parts = [
    ...(compared.length === 0 ? [] : [amountWords(ticked, compared.filter((file) => !ticked.includes(file)))]),
    ...(only_there.length === 0 ? [] : [`${count(only_there.length, "file")} only on ${device}`]),
  ];
  if (parts.length === 0) {
    if (left_out.length > 0) parts.push(`Nothing to send. Never sent: ${some(left_out)}`);
    else parts.push(!isSame(branches) ? "Local files are the same" : isChecked ? "Up to date" : "Up to date when last checked");
  }
  if (unknown.length > 0) parts.push(`${unknown.length < 3 ? some(unknown) : count(unknown.length, "key")} not compared`);
  return parts.join(" · ");
}

function branchWords({ branch, remote, state }: DefaultBranch, where: string): string[] {
  const name = branch ?? "The default branch";
  switch (state.type) {
    case "same":
      return [];
    case "behind": {
      const behind = `${name} is ${count(state.commits, "commit")} behind ${remote} on ${where}`;
      return [state.held === undefined ? behind : `${behind}. It stays as it is: ${state.held}`];
    }
    case "ahead":
      return [`${name} on ${where} has ${count(state.commits, "commit")} that ${state.commits === 1 ? "is" : "are"} not on ${remote}`];
    case "no_remote":
      return [`The project on ${where} is not on GitHub, so its commits were not compared`];
    case "unchecked":
      return [`${name} on ${where} could not be compared with ${remote}: ${state.why.replace(/\.$/, "")}`];
  }
}

/** What keeps the default branch from being the same everywhere, a line each. */
function branchLines(branches: DefaultBranches | string | undefined, local: LocalFiles | undefined, device: string): string[] {
  if (branches === undefined || local === undefined || local.missing_project !== undefined) return [];
  // What keeps the files from being compared mostly keeps the branch from it too.
  if (typeof branches === "string") return local.problem === undefined ? [branches] : [];
  const { here, there } = branches;
  if (here.state.type === "no_remote" && there.state.type === "no_remote") return ["Not on GitHub, so its commits were not compared"];
  return [...branchWords(there, device), ...branchWords(here, "this PC")];
}

/** What a project's row says, and any lines under it. The branch has the row to itself when the files have nothing to say. */
export function projectWords(...about: Parameters<typeof filesStand>): { about: string; lines: string[] } {
  const [local, , branches, device] = about;
  const lines = branchLines(branches, local, device);
  const [first, ...others] = lines;
  if (first !== undefined && saysNothing(local)) return { about: first, lines: others };
  return { about: filesStand(...about), lines };
}

/** Whether the default branch stays behind on either device for a reason. */
export const isHeld = (branches: DefaultBranches | string | undefined) =>
  typeof branches === "object" &&
  [branches.here, branches.there].some(({ state }) => state.type === "behind" && state.held !== undefined);

/** Whether an update would bring the default branch forward on either device. */
export const canUpdate = (branches: DefaultBranches | string | undefined) =>
  typeof branches === "object" &&
  [branches.here, branches.there].some(({ state }) => state.type === "behind" && state.held === undefined);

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
