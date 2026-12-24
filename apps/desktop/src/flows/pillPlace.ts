import { createSignal, onCleanup } from "solid-js";

const KEY = "feresa.update-pill";
/** Before this much a press is still a click. */
const SLOP = 4;
const ENDS = ["pointerup", "pointercancel", "lostpointercapture"] as const;
/** Always between the pill and the window's edges, as in `UpdatePill.css`. */
export const GAP = 8;

/** From the nearer side on each axis, so it stays there when the window changes its size. */
type Place = { side: "left" | "right"; x: number; end: "top" | "bottom"; y: number };

function stored(): Place | undefined {
  try {
    const { side, x, end, y } = JSON.parse(localStorage.getItem(KEY) ?? "{}") as Partial<Place>;
    const isPlace = (side === "left" || side === "right") && (end === "top" || end === "bottom") && Number.isFinite(x) && Number.isFinite(y);
    return isPlace ? { side, x: x!, end, y: y! } : undefined;
  } catch {
    return undefined;
  }
}

function remember(place: Place | undefined) {
  try {
    if (place === undefined) localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, JSON.stringify(place));
  } catch {
    // A full or blocked storage only forgets the place for the next start.
  }
}

/** Where the owner dragged the update pill, for good; undefined leaves it over the content. */
export function createPillPlace() {
  onCleanup(() => drop());
  const [place, setPlace] = createSignal(stored());
  const [held, setHeld] = createSignal(false);
  let drag: { pill: HTMLElement; pointer: number; atX: number; atY: number; fromX: number; fromY: number } | undefined;
  let wasDragged = false;

  function onMove(event: PointerEvent) {
    if (drag?.pointer !== event.pointerId) return;
    if (event.buttons === 0) return drop();
    if (!held()) {
      if (Math.hypot(event.clientX - drag.fromX, event.clientY - drag.fromY) < SLOP) return;
      wasDragged = true;
      setHeld(true);
      // Only now: with it from the start, a click would go to the pill and not to its button.
      drag.pill.setPointerCapture(event.pointerId);
    }
    follow(drag.pill, event);
  }

  function follow(pill: HTMLElement, event: PointerEvent) {
    const { width, height } = pill.getBoundingClientRect();
    const [roomX, roomY] = [Math.max(0, innerWidth - width - 2 * GAP), Math.max(0, innerHeight - height - 2 * GAP)];
    const left = Math.min(Math.max(event.clientX - drag!.atX - GAP, 0), roomX);
    const top = Math.min(Math.max(event.clientY - drag!.atY - GAP, 0), roomY);
    const [right, bottom] = [roomX - left, roomY - top];
    setPlace({
      ...(left <= right ? { side: "left", x: Math.round(left) } : { side: "right", x: Math.round(right) }),
      ...(top <= bottom ? { end: "top", y: Math.round(top) } : { end: "bottom", y: Math.round(bottom) }),
    } as Place);
  }

  function drop() {
    if (held()) remember(place());
    drag = undefined;
    setHeld(false);
    for (const type of ENDS) window.removeEventListener(type, drop);
    window.removeEventListener("pointermove", onMove);
  }

  return {
    place,
    held,
    /** For the pill's element. A drag may start on its button too, and never presses it. */
    handlers: {
      onPointerDown(event: PointerEvent & { currentTarget: HTMLElement }) {
        wasDragged = false;
        if (event.button !== 0) return;
        const pill = event.currentTarget;
        const { left, top } = pill.getBoundingClientRect();
        // By the window, as a quick hand is past the pill before it has moved at all.
        for (const type of ENDS) window.addEventListener(type, drop);
        window.addEventListener("pointermove", onMove);
        drag = { pill, pointer: event.pointerId, atX: event.clientX - left, atY: event.clientY - top, fromX: event.clientX, fromY: event.clientY };
      },
      onDblClick(event: MouseEvent) {
        if ((event.target as Element).closest("button") !== null) return;
        setPlace(undefined);
        remember(undefined);
      },
    },
    /** Takes the click that ends a drag, before the button hears of it. */
    takesClick(event: MouseEvent) {
      if (!wasDragged) return;
      wasDragged = false;
      event.stopPropagation();
      event.preventDefault();
    },
  };
}

export type PillPlace = ReturnType<typeof createPillPlace>;
