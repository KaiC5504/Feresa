import { createEffect, createRoot } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import type { FileDrag } from "../shell/host";
import { AWAY_MS, createActivity, HERE_MS, IDLE_MS, type Moment, quiet, somethingOpen } from "./idle";

const at = (moment: Partial<Moment>): Moment => ({
  now: 100_000,
  lastInput: 0,
  focused: true,
  dragging: false,
  open: false,
  ...moment,
});

afterEach(() => {
  document.body.innerHTML = "";
});

describe("idle", () => {
  it("in_front_the_window_waits_five_seconds_after_the_last_input", () => {
    expect(quiet(at({ lastInput: 100_000 - IDLE_MS + 1 }))).toBe(false);
    expect(quiet(at({ lastInput: 100_000 - IDLE_MS }))).toBe(true);
  });

  it("out_of_focus_it_waits_only_for_the_draft_to_save", () => {
    expect(quiet(at({ focused: false, lastInput: 100_000 - AWAY_MS + 1 }))).toBe(false);
    expect(quiet(at({ focused: false, lastInput: 100_000 - AWAY_MS }))).toBe(true);
  });

  it("never_during_a_drag_or_with_something_open", () => {
    expect(quiet(at({ dragging: true }))).toBe(false);
    expect(quiet(at({ open: true }))).toBe(false);
    expect(quiet(at({ focused: false, dragging: true }))).toBe(false);
    expect(quiet(at({ focused: false, open: true }))).toBe(false);
  });

  it("menus_dialogs_pickers_and_unsaved_text_count_as_open", () => {
    expect(somethingOpen()).toBe(false);
    document.body.innerHTML = `<textarea class="composer-input"></textarea><div class="xterm"><textarea class="xterm-helper-textarea"></textarea></div>`;
    for (const field of document.querySelectorAll("textarea")) field.value = "kept elsewhere";
    expect(somethingOpen()).toBe(false);

    for (const popup of ['<div role="menu"></div>', '<div role="dialog"></div>', '<div class="popover"></div>']) {
      document.body.innerHTML = popup;
      expect(somethingOpen(), popup).toBe(true);
    }

    document.body.innerHTML = `<div class="page-full"><button class="popover"></button></div>`;
    expect(somethingOpen()).toBe(false);
    document.body.innerHTML = `<div class="file-find"><div class="popover"><input class="page-find-box" /></div></div>`;
    document.querySelector("input")!.value = "word";
    expect(somethingOpen()).toBe(false);

    const picked = (checked: boolean) => `<button class="question-option" role="radio" aria-checked="${checked}"></button>`;
    document.body.innerHTML = `${picked(false)}<input type="text" />`;
    expect(somethingOpen()).toBe(false);
    document.querySelector("input")!.value = "half an answer";
    expect(somethingOpen()).toBe(true);
    document.body.innerHTML = picked(true);
    expect(somethingOpen()).toBe(true);
  });

  it("follows_keys_and_the_pointer_and_lets_go_of_a_drag_windows_took", () => {
    let now = 1_000;
    let drag: ((drag: FileDrag) => void) | undefined;
    createRoot((dispose) => {
      const activity = createActivity({
        now: () => now,
        focused: () => true,
        fileDrags: (handler) => {
          drag = handler;
          return () => {};
        },
      });
      expect(activity.moment().lastInput).toBe(1_000);

      now = 2_000;
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "a" }));
      expect(activity.moment().lastInput).toBe(2_000);

      window.dispatchEvent(new MouseEvent("pointerdown"));
      expect(activity.moment().dragging).toBe(true);
      // A field losing focus to the click is not the window losing it.
      document.body.innerHTML = "<input>";
      document.querySelector("input")!.dispatchEvent(new FocusEvent("blur"));
      expect(activity.moment().dragging).toBe(true);
      window.dispatchEvent(new MouseEvent("pointermove", { buttons: 1 }));
      expect(activity.moment().dragging).toBe(true);
      window.dispatchEvent(new MouseEvent("pointermove", { buttons: 0 }));
      expect(activity.moment().dragging).toBe(false);

      window.dispatchEvent(new MouseEvent("pointerdown"));
      window.dispatchEvent(new FocusEvent("blur"));
      expect(activity.moment().dragging).toBe(false);

      now = 3_000;
      drag!({ type: "over", x: 1, y: 1 });
      expect(activity.moment()).toMatchObject({ dragging: true, lastInput: 3_000 });
      drag!({ type: "leave" });
      expect(activity.moment().dragging).toBe(false);
      dispose();
    });
  });

  it("the_owner_is_here_for_two_minutes_after_input_and_again_at_the_next", () => {
    let now = 1_000;
    const said: boolean[] = [];
    let read!: () => boolean;
    const dispose = createRoot((dispose) => {
      const activity = createActivity({ now: () => now });
      read = activity.here;
      createEffect(() => said.push(activity.here()));
      return dispose;
    });
    said.length = 0;
    // A window that has just started has not been used by anyone.
    expect(read()).toBe(false);
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "a" }));
    expect(said).toContain(true);
    now += HERE_MS;
    expect(read()).toBe(true);
    now += 1;
    expect(read()).toBe(false);
    said.length = 0;
    window.dispatchEvent(new WheelEvent("wheel"));
    expect(said).toEqual([true]);
    window.dispatchEvent(new WheelEvent("wheel"));
    expect(said).toEqual([true]);
    dispose();
  });

  it("a_pointer_that_did_not_move_is_nobody", () => {
    createRoot((dispose) => {
      const activity = createActivity({ now: () => 1_000 });
      const move = (x: number) => window.dispatchEvent(new MouseEvent("pointermove", { screenX: x, screenY: 5 }));
      move(40);
      move(40);
      expect(activity.here()).toBe(false);
      move(41);
      expect(activity.here()).toBe(true);
      dispose();
    });
  });

  it("a_code_waiting_to_be_scanned_counts_as_open", () => {
    document.body.innerHTML = `<div class="phone-code"></div>`;
    expect(somethingOpen()).toBe(true);
  });
});
