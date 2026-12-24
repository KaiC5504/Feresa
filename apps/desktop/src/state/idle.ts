import { createSignal, onCleanup } from "solid-js";
import { holdsEdit } from "../chat/queueEdit";
import type { FileDrag } from "../shell/host";

/** How long the window must be left alone, while in front, before a window-only update swaps it. */
export const IDLE_MS = 5_000;
/** Out of focus: long enough for the message box to save the last thing typed (it waits 400 ms). */
export const AWAY_MS = 1_000;
/** After this long without input the owner counts as away, so a chat left on screen is not being read. */
export const HERE_MS = 2 * 60_000;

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

// The phone page's code counts too: the owner's hands are on the phone while it is up.
const POPUPS = '[role="dialog"], [role="menu"], .popover:not(.file-find > *), .phone-code, .question-option[aria-checked="true"]';
// The message box keeps its draft, an address goes along with its page, xterm's input box only passes
// keys on, and what is being found in a file or the tree is quickly typed again; the rest keep nothing
// across a relaunch.
const KEPT_FIELDS =
  ".composer-input, .page-address, .xterm-helper-textarea, .file-find .page-find-box, .tree-find-box, [type=file], [type=checkbox], [type=radio], [type=hidden]";

/** A popup or a code to scan is open, or something nothing saves is under way, such as an answer to a question. */
export function somethingOpen(root: ParentNode = document): boolean {
  if (root.querySelector(POPUPS) !== null || holdsEdit()) return true;
  return [...root.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("textarea, input")].some(
    (field) => field.value !== "" && !field.matches(KEPT_FIELDS),
  );
}

export interface Activity {
  moment(): Moment;
  /**
   * Whether the owner used the window within `HERE_MS`. Tracked, it runs again at the first input
   * after they were away, but not as they leave.
   */
  here(): boolean;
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
  // Apart from `lastInput`: a window that has only started was not used by anyone yet.
  let lastUsed: number | undefined;
  const isHere = () => lastUsed !== undefined && now() - lastUsed <= HERE_MS;
  const [returned, setReturned] = createSignal(0);
  let held = false;
  let filesOver = false;
  let pointer: { x: number; y: number } | undefined;
  const touch = () => {
    const back = !isHere();
    lastInput = lastUsed = now();
    if (back) setReturned((times) => times + 1);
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
        const { buttons, screenX: x, screenY: y } = event as PointerEvent;
        if (buttons === 0) held = false;
        // Windows also reports a pointer lying still when a window comes up or moves under it.
        const moved = pointer !== undefined && (pointer.x !== x || pointer.y !== y);
        pointer = { x, y };
        if (moved) touch();
        else lastInput = now();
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
    here() {
      returned();
      return isHere();
    },
  };
}
