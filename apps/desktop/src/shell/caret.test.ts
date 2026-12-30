import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { restCaret } from "./caret";

let stop: () => void;
let boxes: HTMLTextAreaElement[];

beforeEach(() => {
  vi.useFakeTimers();
  boxes = [0, 1].map(() => document.body.appendChild(document.createElement("textarea")));
  stop = restCaret();
  boxes[0]!.focus();
});

afterEach(() => {
  stop();
  for (const box of boxes) box.remove();
  vi.useRealTimers();
});

const still = () => [document.body, ...boxes].map((one) => one.dataset.caret === "still");

it.each(["keydown", "input", "pointerdown"])("stands_still_5_s_after_the_last_%s_and_blinks_again_at_the_next", (event) => {
  const stir = () => boxes[0]!.dispatchEvent(new Event(event, { bubbles: true }));
  vi.advanceTimersByTime(4_000);
  stir();
  vi.advanceTimersByTime(4_900);
  expect(still()).toEqual([false, false, false]);
  vi.advanceTimersByTime(100);
  expect(still()).toEqual([false, true, false]);
  stir();
  expect(still()).toEqual([false, false, false]);
});

it("follows_the_focus_and_leaves_the_page_alone_without_one", () => {
  vi.advanceTimersByTime(5_000);
  boxes[1]!.focus();
  expect(still()).toEqual([false, false, false]);
  vi.advanceTimersByTime(5_000);
  expect(still()).toEqual([false, false, true]);
  window.dispatchEvent(new Event("focus"));
  expect(still()).toEqual([false, false, false]);
  boxes[1]!.blur();
  vi.advanceTimersByTime(5_000);
  expect(still()).toEqual([false, false, false]);
});

it("blinks_as_ever_after_its_end", () => {
  vi.advanceTimersByTime(5_000);
  stop();
  expect(still()).toEqual([false, false, false]);
  boxes[0]!.dispatchEvent(new Event("keydown", { bubbles: true }));
  vi.advanceTimersByTime(60_000);
  expect(still()).toEqual([false, false, false]);
});
