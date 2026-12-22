import { batch, createEffect, createSignal, on, onCleanup } from "solid-js";
import type { BrowserShell, Hole, Rect } from "./shell";

const DIALOG = '[role="dialog"]';
/** What Feresa lays over a page. The sidebar's own lists are not: they pass under the island as it folds. */
const SURFACE = '[role="menu"], [role="listbox"]:not(.sidebar-rows), [role="tooltip"], .popover, .banner';
const KEYBOARD = `[role="menu"], ${DIALOG}`;
/** How long a dialog waits for the page's picture; the shell itself gives up on one after 300 ms. */
const PICTURE_MS = 400;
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

function holesIn(page: Rect): Hole[] {
  return [...document.querySelectorAll(SURFACE)].flatMap((surface) => {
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

const painted = () => new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));

/** Closes what a press outside closes; the release keeps the press from reading as a drag. */
function pressOutside() {
  for (const type of ["pointerdown", "pointerup"]) document.body.dispatchEvent(new PointerEvent(type, { bubbles: true }));
}

/**
 * A page is a native window on top of the interface, so what Feresa shows over the page `front`
 * gets a hole in it, and a dialog swaps it for its picture. Call inside a reactive root, and before
 * whatever places the pages: a hole has to go before its page does.
 */
export function createCover(shell: BrowserShell, front: () => string | undefined, area: () => Rect | undefined) {
  const [still, setStill] = createSignal<string>();
  const [hides, setHides] = createSignal(false);
  const [keyboard, setKeyboard] = createSignal(false);
  let holes: Hole[] = [];
  /** The open dialogs, however many; a new one each time the first opens. */
  let dialogs: object | undefined;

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
      if (!waiting()) return;
      setStill(src);
      await painted();
    };
    await Promise.race([picture().catch(() => {}), new Promise((resolve) => setTimeout(resolve, PICTURE_MS))]);
    if (waiting()) setHides(true);
  }

  /** Whether a hole changed. */
  function look(id: string): boolean {
    const dialog = document.querySelector(DIALOG) !== null;
    const page = area();
    const changed = cut(dialog || page === undefined ? [] : holesIn(page));
    if (!dialog && dialogs !== undefined) {
      dialogs = undefined;
      // Closed before the page went, so nothing will say that the page is back.
      if (!hides()) setStill(undefined);
      setHides(false);
    }
    // Only a page back in view can take the keyboard, so this comes after `setHides`.
    setKeyboard(keyboard() ? document.querySelector(KEYBOARD) !== null : borrowsKeyboard(document.activeElement));
    if (dialog && dialogs === undefined) void swap(id);
    return changed;
  }

  createEffect(
    on(front, (id) => {
      if (id === undefined) return;
      // Not in view yet, and a page out of view never answers with a picture.
      if (document.querySelector(DIALOG) !== null) {
        dialogs = {};
        setHides(true);
      }

      let frame: number | undefined;
      let changedAt = 0;
      const step = () => {
        frame = undefined;
        if (look(id)) changedAt = performance.now();
        if (performance.now() - changedAt < SETTLED_MS) frame = requestAnimationFrame(step);
      };
      const follow = () => {
        changedAt = performance.now();
        frame ??= requestAnimationFrame(step);
      };
      const observer = new MutationObserver(() => {
        look(id);
        follow();
      });
      observer.observe(document.body, {
        subtree: true,
        childList: true,
        characterData: true,
        attributeFilter: ["class", "style", "hidden"],
      });
      createEffect(on(area, follow));
      onCleanup(shell.onPressed(pressOutside));
      onCleanup(() => {
        observer.disconnect();
        if (frame !== undefined) cancelAnimationFrame(frame);
        cut([]);
        dialogs = undefined;
        batch(() => {
          setStill(undefined);
          setHides(false);
          setKeyboard(false);
        });
      });
    }),
  );

  return {
    /** The picture that stands in for the page, a data: URL. */
    still,
    /** Whether the page has to be out of view. */
    hides,
    /** Whether a menu or dialog of Feresa's has the keyboard. */
    keyboard,
    /** The page is in view again, so its picture can go. */
    returned() {
      if (dialogs === undefined) setStill(undefined);
    },
  };
}
