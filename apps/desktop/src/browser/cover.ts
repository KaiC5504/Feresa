import { createEffect, createSignal, on, onCleanup } from "solid-js";
import type { BrowserShell, Hole, Rect } from "./shell";

const DIALOG = '[role="dialog"]';
/** What Feresa lays over a page. The sidebar's own lists are not: they pass under the island as it folds. */
const SURFACE = '[role="menu"], [role="listbox"]:not(.sidebar-rows), [role="tooltip"], .popover, .banner';
/** Its own box, not what dims the rest; the image viewer is one element with its dimming. */
const DIALOG_BOX = `${DIALOG}:not(.viewer)`;
const KEYBOARD = `[role="menu"], ${DIALOG}`;
/**
 * How long a dialog waits for the page's picture: the shell itself gives up on one after 300 ms, and
 * the first can take 200 more to reach the screen.
 */
const PICTURE_MS = 600;
/** How long after the last change a hole is still checked on every frame. */
const SETTLED_MS = 250;

/** In a menu or dialog, which hands the keyboard back when it closes. */
export const borrowsKeyboard = (target: EventTarget | null) => target instanceof Element && target.closest(KEYBOARD) !== null;

const overlap = (a: Rect, b: Rect) =>
  a.width > 0 &&
  a.height > 0 &&
  a.x < b.x + b.width &&
  b.x < a.x + a.width &&
  a.y < b.y + b.height &&
  b.y < a.y + a.height;

function holesIn(page: Rect, selector: string): Hole[] {
  return [...document.querySelectorAll(selector)].flatMap((surface) => {
    const { x, y, width, height } = surface.getBoundingClientRect();
    if (!overlap({ x, y, width, height }, page)) return [];
    const corner = Number.parseFloat(getComputedStyle(surface).borderTopLeftRadius) || 0;
    return [{ x, y, width, height, radius: Math.min(corner, width / 2, height / 2) }];
  });
}

const sameHoles = (a: Hole[], b: Hole[]) =>
  a.length === b.length &&
  a.every((hole, i) => {
    const other = b[i]!;
    return (["x", "y", "width", "height", "radius"] as const).every((side) => hole[side] === other[side]);
  });

/** Once the picture (`elementtiming`) has reached the screen, which a count of frames runs ahead of. */
const presented = () =>
  new Promise<void>((resolve) => {
    const observer = new PerformanceObserver(() => {
      observer.disconnect();
      resolve();
    });
    observer.observe({ type: "element" });
  });

/** Closes what a press outside closes; the release keeps the press from reading as a drag. */
function pressOutside() {
  for (const type of ["pointerdown", "pointerup"]) document.body.dispatchEvent(new PointerEvent(type, { bubbles: true }));
}

/**
 * Unless the shell draws pages in the document, a page is a native window on top of the interface, so what Feresa shows over the page in front
 * gets a hole in it, and a dialog swaps it for its picture. `area` is where that page is. Call
 * inside a reactive root.
 */
export function createCover(shell: Pick<BrowserShell, "inDocument" | "holes" | "still" | "onPressed">, area: () => Rect | undefined) {
  const [still, setStill] = createSignal<string>();
  const [hides, setHides] = createSignal(false);
  const [keyboard, setKeyboard] = createSignal(false);
  let holes: Hole[] = [];
  /** The open dialogs, however many; a new one each time the first opens. */
  let dialogs: object | undefined;
  /** The last call that puts the page in view, until it has answered. */
  let placing: object | undefined;
  let front: string | undefined;
  let frame: number | undefined;
  let changedAt = 0;

  function cut(next: Hole[]): boolean {
    if (sameHoles(holes, next)) return false;
    holes = next;
    void shell.holes(next).catch(() => {});
    return true;
  }

  async function swap(id: string) {
    const mine = (dialogs = {});
    const waiting = () => dialogs === mine && !hides();
    const picture = async () => {
      const src = await shell.still(id);
      if (src === undefined) return;
      const image = new Image();
      image.src = src;
      await image.decode();
      if (!waiting() || still() === src) return;
      const seen = presented();
      setStill(src);
      await seen;
    };
    await Promise.race([picture().catch(() => {}), new Promise((resolve) => setTimeout(resolve, PICTURE_MS))]);
    if (!waiting()) return;
    setHides(true);
    // Only now: filled before the page goes, it would hide the dialog again for a moment.
    cut([]);
  }

  /** Whether a hole changed. */
  function look(id: string): boolean {
    const dialog = !shell.inDocument && document.querySelector(DIALOG) !== null;
    const page = area();
    const changed = cut(
      page === undefined || shell.inDocument || (dialog && hides()) ? [] : holesIn(page, dialog ? DIALOG_BOX : SURFACE),
    );
    if (!dialog && dialogs !== undefined) {
      dialogs = undefined;
      // Otherwise the picture goes once the page is back.
      if (!hides() && placing === undefined) setStill(undefined);
      setHides(false);
    }
    // Only a page back in view can take the keyboard, so this comes after `setHides`.
    setKeyboard(keyboard() ? document.querySelector(KEYBOARD) !== null : borrowsKeyboard(document.activeElement));
    if (dialog && dialogs === undefined) void swap(id);
    return changed;
  }

  function step() {
    frame = undefined;
    if (front === undefined) return;
    if (look(front)) changedAt = performance.now();
    if (performance.now() - changedAt < SETTLED_MS) frame = requestAnimationFrame(step);
  }
  function follow() {
    changedAt = performance.now();
    frame ??= requestAnimationFrame(step);
  }
  const observer = new MutationObserver(() => {
    if (front === undefined) return;
    look(front);
    follow();
  });

  /**
   * To be called with the page now in front before it is placed: the holes of the one before are
   * filled first, and `hides` is right for the new one.
   */
  function turnTo(id: string | undefined) {
    if (id === front) return;
    const before = front;
    front = id;
    cut([]);
    placing = undefined;
    setStill(undefined);
    // It is not in view yet, and a page out of view never answers with a picture.
    dialogs = id !== undefined && !shell.inDocument && document.querySelector(DIALOG) !== null ? {} : undefined;
    setHides(dialogs !== undefined);
    // A menu or dialog that is open keeps it over whichever page comes.
    setKeyboard(id !== undefined && (keyboard() || borrowsKeyboard(document.activeElement)));
    if (id === undefined) {
      observer.disconnect();
      if (frame !== undefined) cancelAnimationFrame(frame);
      frame = undefined;
      return;
    }
    if (before === undefined)
      observer.observe(document.body, {
        subtree: true,
        childList: true,
        characterData: true,
        attributeFilter: ["class", "style", "hidden"],
      });
    follow();
  }

  createEffect(on(area, () => front !== undefined && follow()));
  onCleanup(
    shell.onPressed(() => {
      if (front !== undefined) pressOutside();
    }),
  );
  onCleanup(() => turnTo(undefined));

  return {
    /** The picture that stands in for the page, a data: URL. */
    still,
    /** Whether the page has to be out of view. */
    hides,
    /** Whether a menu or dialog of Feresa's has the keyboard. */
    keyboard,
    turnTo,
    /** For a call that puts the page in view; what it returns is for when that call has answered. */
    placing() {
      const mine = (placing = {});
      return () => {
        if (placing !== mine) return;
        placing = undefined;
        if (dialogs === undefined) setStill(undefined);
      };
    },
  };
}
