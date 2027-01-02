import { clock } from "../chat/clock";
import type { AfterMergeRun } from "../protocol/AfterMergeRun";
import type { Landing } from "../protocol/Landing";

const MINUTE = 60_000;

/** How far into the run before this one is, in milliseconds. */
function reached({ pace }: AfterMergeRun, now: number): number {
  if (pace === undefined) return 0;
  return Math.min(pace.reached_ms + Math.max(0, now - pace.since_ms), pace.next_ms);
}

/** From 0 to 1, and 1 only once it is done; `undefined` in a first run, which nothing can be compared with. */
export function shareOf(run: AfterMergeRun, now: number): number | undefined {
  if (run.done) return 1;
  if (run.stage?.total) return countShare(run.stage);
  if (run.pace === undefined) return undefined;
  return Math.min(0.99, reached(run, now) / Math.max(1, run.pace.whole_ms));
}

/** From 0 to 1 by the checks that have ended, and 1 only once it is merged; `undefined` until GitHub lists some. */
export function mergeShare({ merged, done, total }: Landing): number | undefined {
  if (merged) return 1;
  return total === 0 ? undefined : countShare({ done, total });
}

const countShare = ({ done, total }: { done: number; total: number }) => Math.min(0.99, done / total);

/** What the bar says of it: how far it is, and how long that leaves. */
export function paceWords(run: AfterMergeRun, now: number): [far: string, left: string] {
  if (run.done) return ["Done", ""];
  const { pace, stage } = run;
  if (stage?.total) return [`${stage.done} of ${stage.total}`, ""];
  if (pace === undefined) return ["First run", clock(Math.max(0, now - run.started_ms))];
  return [`${Math.floor(shareOf(run, now)! * 100)}%`, leftWords(run, pace, now)];
}

function leftWords(run: AfterMergeRun, pace: NonNullable<AfterMergeRun["pace"]>, now: number): string {
  const late = pace.reached_ms + now - pace.since_ms - pace.next_ms;
  // No two runs are equally fast, so a little late is nothing to say.
  if (late > Math.max(10_000, pace.whole_ms / 20)) return "slower than usual";
  const left = pace.whole_ms - reached(run, now);
  if (left < MINUTE) return "less than 1m left";
  const minutes = Math.ceil(left / MINUTE);
  return minutes < 60 ? `about ${minutes}m left` : `about ${Math.floor(minutes / 60)}h ${minutes % 60}m left`;
}
