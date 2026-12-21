import type { Compacted } from "../protocol/Compacted";
import type { Compacting } from "../protocol/Compacting";

/** Before any compaction on this install: a fixed part, so small chats do not race ahead, and 30 s per million tokens. */
const BASE_MS = 12_000;
const MS_PER_TOKEN = 30_000 / 1_000_000;
/** Before any compaction on this install, the end size is taken as 30 % of the start. */
export const DEFAULT_END_RATIO = 0.3;
const MIN_EXPECTED_MS = 3_000;
const MAX_EXPECTED_MS = 600_000;
/** With no start count there is no size to go by. */
const UNKNOWN_EXPECTED_MS = 30_000;
/** Only Claude Code's own word that it is done fills the bar. */
const CAP = 0.95;
/** A compaction that did not shrink the context must not make the next count stand still or rise. */
const MAX_END_RATIO = 0.95;
const EASE = 2.6;

/** "10s", then "1m 3s" from a minute on. */
export function clock(ms: number): string {
  const seconds = Math.floor(ms / 1000);
  return seconds < 60 ? `${seconds}s` : `${Math.floor(seconds / 60)}m ${seconds % 60}s`;
}

/** "522k", "1.2M", or the number itself below a thousand; always rounded down. */
export function shortTokens(tokens: number): string {
  if (tokens < 1_000) return String(tokens);
  if (tokens < 1_000_000) return `${Math.floor(tokens / 1_000)}k`;
  return `${(Math.floor(tokens / 100_000) / 10).toFixed(1)}M`;
}

/** The last compaction's time over what the default gave for its size: how much slower or faster this install runs. */
function speed(last: Compacted | undefined): number {
  if (last?.duration_ms === undefined || last.before === 0) return 1;
  return last.duration_ms / (BASE_MS + last.before * MS_PER_TOKEN);
}

export function expectedMs(compacting: Compacting): number {
  const from = compacting.from_tokens;
  const time = from === undefined ? UNKNOWN_EXPECTED_MS : BASE_MS + from * MS_PER_TOKEN;
  return Math.min(MAX_EXPECTED_MS, Math.max(MIN_EXPECTED_MS, time * speed(compacting.last)));
}

export function endRatio(compacting: Compacting): number {
  const last = compacting.last;
  const ratio = last === undefined || last.before === 0 ? DEFAULT_END_RATIO : last.after / last.before;
  return Math.min(MAX_END_RATIO, ratio);
}

/**
 * How far along a compaction looks `elapsed` ms in: the bar's fraction, and the token count falling on the
 * same curve from the start toward the estimated end size. Claude Code reports no progress; this eases
 * toward 95 % over the time the last compaction predicts for this size.
 */
export function estimate(compacting: Compacting, elapsed: number): { fraction: number; tokens?: number } {
  const fraction = Math.min(CAP, 1 - Math.exp((-EASE * Math.max(0, elapsed)) / expectedMs(compacting)));
  const from = compacting.from_tokens;
  if (from === undefined) return { fraction };
  const end = from * endRatio(compacting);
  return { fraction, tokens: from - (from - end) * fraction };
}
