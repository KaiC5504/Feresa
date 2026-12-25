import { expect, it, vi } from "vitest";
import { carriesTyped, carry, dropCarried, keepNow, onKeepNow, packCarried, packTyped, takeCarried } from "./carry";

it("gives the interface in another window all that this one keeps, lists by name among it", () => {
  const pages = new Map<string, unknown>([["a", { zoom: 2, visits: new Map([["x", 1]]) }], ["b", undefined]]);
  carry("pages", () => pages);
  carry("words", () => ({ "feresa map": 1, more: "é\n" }));
  carry("nothing", () => undefined);
  const packed = packCarried();
  takeCarried(packed);
  expect(carry("pages", () => pages)).toEqual(new Map([["a", { zoom: 2, visits: new Map([["x", 1]]) }], ["b", null]]));
  expect(carry("words", () => 0)).toEqual({ "feresa map": 1, more: "é\n" });
  expect(carry("nothing", () => 0)).toBeUndefined();
  expect(carry("pages", () => pages)).toBeUndefined();
  dropCarried();
});

it("tells by what the owner has typed whether they typed on", () => {
  let words = "one";
  carriesTyped("words", () => new Map([["a", words]]));
  const before = packTyped();
  expect(packTyped()).toBe(before);
  words = "one two";
  expect(packTyped()).not.toBe(before);
});

it("waits until all that is to be stored at once has been", async () => {
  let store = () => {};
  const slow = onKeepNow(() => new Promise<void>((resolve) => (store = resolve)));
  const gone = vi.fn();
  onKeepNow(gone)();
  const done = vi.fn();
  const kept = keepNow().then(done);
  await Promise.resolve();
  expect(done).not.toHaveBeenCalled();
  store();
  await kept;
  expect(gone).not.toHaveBeenCalled();
  slow();
});
