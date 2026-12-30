import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { restCaret } from "./caret";

let stop: () => void;
let box: HTMLTextAreaElement;
const set = vi.spyOn(CSSStyleDeclaration.prototype, "setProperty");
const removed = vi.spyOn(CSSStyleDeclaration.prototype, "removeProperty");

beforeEach(() => {
  vi.useFakeTimers();
  box = document.body.appendChild(document.createElement("textarea"));
  stop = restCaret();
  box.focus();
  set.mockClear();
  removed.mockClear();
});

afterEach(() => {
  stop();
  box.remove();
  vi.useRealTimers();
});

const press = () => box.dispatchEvent(new KeyboardEvent("keydown", { key: "a", bubbles: true }));

it("stands_still_once_nobody_has_typed_for_5_s_and_blinks_again_at_the_next_key", () => {
  vi.advanceTimersByTime(4_000);
  press();
  vi.advanceTimersByTime(4_900);
  expect(set).not.toHaveBeenCalled();
  vi.advanceTimersByTime(100);
  expect(set.mock.calls).toEqual([["caret-animation", "manual"]]);
  expect(set.mock.contexts).toEqual([box.style]);
  expect(removed).not.toHaveBeenCalled();
  press();
  expect(removed.mock.calls).toEqual([["caret-animation"]]);
  vi.advanceTimersByTime(5_000);
  expect(set).toHaveBeenCalledTimes(2);
});

it("blinks_as_ever_after_its_end", () => {
  vi.advanceTimersByTime(5_000);
  stop();
  expect(removed).toHaveBeenCalledOnce();
  press();
  vi.advanceTimersByTime(60_000);
  expect(set).toHaveBeenCalledOnce();
});
