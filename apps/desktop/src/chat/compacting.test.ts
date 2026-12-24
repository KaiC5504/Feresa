import { describe, expect, it } from "vitest";
import type { Compacting } from "../protocol/Compacting";
import { clock, dayTime } from "./clock";
import { DEFAULT_END_RATIO, endRatio, estimate, expectedMs, shortTokens } from "./compacting";

describe("compacting", () => {
  it("time_reads_in_whole_seconds_and_minutes_only_from_a_minute", () => {
    expect(clock(0)).toBe("0s");
    expect(clock(10_400)).toBe("10s");
    expect(clock(59_999)).toBe("59s");
    expect(clock(60_000)).toBe("1m 0s");
    expect(clock(63_000)).toBe("1m 3s");
    expect(clock(760_000)).toBe("12m 40s");
  });

  it("tokens_read_in_thousands_or_millions_rounded_down", () => {
    expect(shortTokens(522_564)).toBe("522k");
    expect(shortTokens(35_670)).toBe("35k");
    expect(shortTokens(999)).toBe("999");
    expect(shortTokens(1_000)).toBe("1k");
    expect(shortTokens(1_234_567)).toBe("1.2M");
    expect(shortTokens(1_299_999)).toBe("1.2M");
  });

  it("the_expected_time_is_a_fixed_part_plus_one_per_token_within_3_s_and_10_min", () => {
    const at = (from_tokens: number) => expectedMs({ started_ms: 0, from_tokens });
    expect(at(1_000_000)).toBe(42_000);
    expect(at(51_000)).toBe(13_530);
    expect(at(0)).toBe(12_000);
    expect(at(100_000_000)).toBe(600_000);
    expect(expectedMs({ started_ms: 0 })).toBe(30_000);
  });

  it("the_last_compaction_scales_the_expected_time_and_sets_the_end_size", () => {
    // It took twice what the default gives for its size: the next one is expected to as well.
    const last = { before: 100_000, after: 25_000, duration_ms: 30_000 };
    const compacting: Compacting = { started_ms: 0, from_tokens: 500_000, last };
    expect(expectedMs(compacting)).toBe(54_000);
    expect(endRatio(compacting)).toBe(0.25);
    expect(expectedMs({ started_ms: 0, from_tokens: 1, last: { before: 1_000_000, after: 1, duration_ms: 100 } })).toBe(3_000);
    expect(endRatio({ started_ms: 0 })).toBe(DEFAULT_END_RATIO);
    expect(DEFAULT_END_RATIO).toBe(0.3);
  });

  it("a_51k_chat_that_takes_21_s_and_ends_at_16k_never_counts_below_16k_with_the_defaults", () => {
    const compacting: Compacting = { started_ms: 0, from_tokens: 51_000 };
    let shown = Number.POSITIVE_INFINITY;
    for (let elapsed = 0; elapsed <= 21_000; elapsed += 1_000 / 155) {
      const tokens = Math.floor(estimate(compacting, elapsed).tokens!);
      expect(tokens).toBeGreaterThanOrEqual(16_000);
      expect(tokens).toBeLessThanOrEqual(shown);
      shown = tokens;
    }
  });

  it("the_bar_never_fills_and_the_count_never_passes_the_estimated_end_before_the_end", () => {
    const compacting: Compacting = {
      started_ms: 0,
      from_tokens: 522_564,
      last: { before: 200_000, after: 14_000, duration_ms: 20_000 },
    };
    const end = 522_564 * 0.07;
    let last = estimate(compacting, 0);
    expect(last.fraction).toBe(0);
    expect(last.tokens).toBe(522_564);
    for (const elapsed of [100, 1_000, 10_000, 15_677, 60_000, 600_000, 3_600_000, 1e9]) {
      const now = estimate(compacting, elapsed);
      expect(now.fraction).toBeGreaterThan(last.fraction - 1e-12);
      expect(now.fraction).toBeLessThanOrEqual(0.95);
      expect(now.tokens!).toBeGreaterThan(end);
      expect(now.tokens!).toBeLessThan(last.tokens! + 1e-6);
      last = now;
    }
    expect(last.fraction).toBe(0.95);
  });

  it("a_last_compaction_that_did_not_shrink_still_lets_the_count_fall", () => {
    const compacting: Compacting = {
      started_ms: 0,
      from_tokens: 100_000,
      last: { before: 10_000, after: 13_000, duration_ms: 15_000 },
    };
    const early = estimate(compacting, 1_000).tokens!;
    const late = estimate(compacting, 60_000).tokens!;
    expect(early).toBeLessThan(100_000);
    expect(late).toBeLessThan(early);
  });

  it("with_no_start_count_the_bar_still_moves_and_there_is_no_count", () => {
    const now = estimate({ started_ms: 0 }, 5_000);
    expect(now.tokens).toBeUndefined();
    expect(now.fraction).toBeGreaterThan(0);
    expect(now.fraction).toBeLessThan(0.95);
  });
});

it("a_time_carries_its_day_unless_that_is_today", () => {
  const now = new Date(2026, 11, 24, 22, 0).getTime();
  expect(dayTime(new Date(2026, 11, 24, 8, 5).getTime(), now)).toBe("08:05");
  expect(dayTime(new Date(2026, 11, 23, 18, 46).getTime(), now)).toBe("23 Dec, 18:46");
  expect(dayTime(new Date(2025, 0, 2, 0, 0).getTime(), now)).toBe("2 Jan 2025, 00:00");
});
