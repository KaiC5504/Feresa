import { onCleanup } from "solid-js";
import type { FileDrag } from "../shell/host";

/** How long the window must be left alone, while in front, before a window-only update swaps it. */
export const IDLE_MS = 5_000;
/** Out of focus: long enough for the message box to save the last thing typed (it waits 400 ms). */
export const AWAY_MS = 1_000;

export interface Moment {
  now: number;
  lastInput: number;
  /** In front with the keyboard, not minimised or in the tray. */
  focused: boolean;
  /** A mouse button is held, or files are dragged over the window. */
  dragging: boolean;
  /** A menu, dialog or picker is open, or text sits in a field nothing saves. */
  open: boolean;
}

/** Whether swapping the window now interrupts nothing the owner is doing in it. */
export function quiet(moment: Moment): boolean {
  if (moment.dragging || moment.open) return false;
  return moment.now - moment.lastInput >= (moment.focused ? IDLE_MS : AWAY_MS);
}

const POPUPS = '[role="dialog"], [role="menu"], .popover';
// The message box keeps its draft and xterm's input box only passes keys on; the rest keep
// nothing across a relaunch.
const KEPT_FIELDS = ".composer-input, .xterm-helper-textarea, [type=file], [type=checkbox], [type=radio], [type=hidden]";

/** A popup is open, or a field nothing saves holds text, such as an answer typed on a question. */
export function somethingOpen(root: ParentNode = document): boolean {
  if (root.querySelector(POPUPS) !== null) return true;
  return [...root.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("textarea, input")].some(
    (field) => field.value !== "" && !field.matches(KEPT_FIELDS),
  );
}

export interface Activity {
  moment(): Moment;
}

const TOUCHES = ["keydown", "keyup", "input", "wheel", "compositionstart", "compositionupdate"] as const;

/** Follows the owner's keyboard and pointer in the window. Call inside a reactive root. */
export function createActivity(options: {
  now?: () => number;
  focused?: () => boolean;
  fileDrags?: (handler: (drag: FileDrag) => void) => () => void;
} = {}): Activity {
  const now = options.now ?? Date.now;
  const focused = options.focused ?? (() => document.hasFocus() && document.visibilityState !== "hidden");
  let lastInput = now();
  let held = false;
  let filesOver = false;
  const touch = () => {
    lastInput = now();
  };
  const listeners: [string, (event: Event) => void][] = [
    ...TOUCHES.map((name): [string, () => void] => [name, touch]),
    [
      "pointerdown",
      () => {
        held = true;
        touch();
      },
    ],
    [
      "pointerup",
      () => {
        held = false;
        touch();
      },
    ],
    [
      "pointercancel",
      () => {
        held = false;
        touch();
      },
    ],
    [
      // A window drag hands the pointer to Windows, so its button-up never reaches the page.
      "pointermove",
      (event) => {
        if ((event as PointerEvent).buttons === 0) held = false;
        touch();
      },
    ],
    [
      // Caught on the way down, so every field's blur passes here too; only the window's counts.
      "blur",
      (event) => {
        if (!(event.target instanceof Node)) held = false;
      },
    ],
  ];
  for (const [name, listener] of listeners) window.addEventListener(name, listener, true);
  onCleanup(() => {
    for (const [name, listener] of listeners) window.removeEventListener(name, listener, true);
  });
  const stopDrags = options.fileDrags?.((drag) => {
    filesOver = drag.type === "over";
    touch();
  });
  if (stopDrags !== undefined) onCleanup(stopDrags);

  return {
    moment: () => ({
      now: now(),
      lastInput,
      focused: focused(),
      dragging: held || filesOver,
      open: somethingOpen(),
    }),
  };
}
