import { createRoot } from "solid-js";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { createHomecoming, STAYS_MS } from "./home";
import type { Pages } from "./pages";

beforeEach(() => void vi.useFakeTimers());
afterEach(() => void vi.useRealTimers());

function setUp(change: { front?: string; holding?: object[]; isQuiet?: boolean } = {}) {
  const now = { front: undefined as string | undefined, holding: [] as object[], isQuiet: true, isElsewhere: true, ...change };
  const comeHome = vi.fn(async (_anyway: boolean, _may: () => boolean) => {
    now.isElsewhere = false;
    return true;
  });
  const pages = { areElsewhere: () => now.isElsewhere, elsewhereSince: () => since, front: () => now.front, holding: () => now.holding, comeHome } as unknown as Pages;
  const since = Date.now();
  let end = () => {};
  const home = createRoot((dispose) => ((end = dispose), createHomecoming(pages, () => now.isQuiet)));
  return { now, comeHome, home, end };
}

it("brings the pages over once none is in front, none holds anything and the owner is at rest", async () => {
  const { now, comeHome, end } = setUp({ front: "a", holding: [{}], isQuiet: false });
  const waits = async () => {
    await vi.advanceTimersByTimeAsync(10_000);
    expect(comeHome).not.toHaveBeenCalled();
  };
  await waits();
  now.front = undefined;
  await waits();
  now.holding = [];
  await waits();
  now.isQuiet = true;
  await vi.advanceTimersByTimeAsync(10_000);
  expect(comeHome).toHaveBeenCalledTimes(1);
  const [anyway, may] = comeHome.mock.calls[0]!;
  expect(anyway).toBe(false);
  // The owner can go to a page while the others hand over what they hold.
  expect(may()).toBe(true);
  now.front = "a";
  expect(may()).toBe(false);
  end();
});

it("offers a reload after three days, which brings them over whatever they hold", async () => {
  const { comeHome, home, end } = setUp({ front: "a", holding: [{}] });
  await vi.advanceTimersByTimeAsync(STAYS_MS - 10_000);
  expect(home.isOverdue()).toBe(false);
  await vi.advanceTimersByTimeAsync(20_000);
  expect(home.isOverdue()).toBe(true);
  expect(comeHome).not.toHaveBeenCalled();
  await home.reload();
  expect(comeHome.mock.calls.map(([anyway]) => anyway)).toEqual([true]);
  expect(home.isOverdue()).toBe(false);
  end();
});
