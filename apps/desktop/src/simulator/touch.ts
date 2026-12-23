import type { SimulatorOrder } from "./shell";

type Box = { left: number; top: number; width: number; height: number };
type Place = { x: number; y: number };

/** Where a point of the window is on the upright screen. `box` is the screen as it shows, `turned` a quarter to the left or not. */
export function placeOn(box: Box, turned: boolean, clientX: number, clientY: number): Place {
  const within = (part: number) => Math.min(1, Math.max(0, part));
  const across = within((clientX - box.left) / box.width);
  const down = within((clientY - box.top) / box.height);
  return turned ? { x: 1 - down, y: across } : { x: across, y: down };
}

/** A swipe that begins this near the bottom, as the owner sees it, is the way home. */
const BOTTOM = 0.97;
/** SimulatorKit names the edges of the upright phone. */
const FROM_LEFT = 2;
const FROM_BOTTOM = 3;
const WHEEL_ENDS_MS = 120;
/** A finger put here has room to move either way. */
const ROOM = 0.1;

/** One finger, moved by the mouse, or by its wheel. */
export function createFinger(send: (order: SimulatorOrder) => void) {
  let edge = 0;
  let wheel: (Place & { ends: ReturnType<typeof setTimeout> }) | undefined;
  let last: Place | undefined;
  const touch = (phase: "down" | "move" | "up", at: Place) => {
    last = phase === "up" ? undefined : at;
    send({ do: "touch", phase, x: at.x, y: at.y, edge });
  };
  const lift = () => {
    if (wheel !== undefined) clearTimeout(wheel.ends);
    wheel = undefined;
    if (last !== undefined) touch("up", last);
  };
  return {
    down(at: Place, turned = false) {
      lift();
      if (turned) edge = at.x < 1 - BOTTOM ? FROM_LEFT : 0;
      else edge = at.y > BOTTOM ? FROM_BOTTOM : 0;
      touch("down", at);
    },
    move(at: Place) {
      if (last !== undefined && wheel === undefined) touch("move", at);
    },
    lift,
    /** `by` is how far the content goes, in parts of the screen. */
    wheel(at: Place, by: Place) {
      if (last !== undefined && wheel === undefined) return;
      const inside = (part: number) => Math.min(1 - ROOM, Math.max(ROOM, part));
      const next = wheel && { x: wheel.x + by.x, y: wheel.y + by.y };
      if (next === undefined || Math.min(next.x, next.y) < 0.02 || Math.max(next.x, next.y) > 0.98) {
        lift();
        edge = 0;
        const from = { x: inside(at.x), y: inside(at.y) };
        touch("down", from);
        wheel = { x: from.x + by.x, y: from.y + by.y, ends: setTimeout(lift, WHEEL_ENDS_MS) };
      } else {
        clearTimeout(wheel!.ends);
        wheel = { ...next, ends: setTimeout(lift, WHEEL_ENDS_MS) };
      }
      touch("move", { x: wheel.x, y: wheel.y });
    },
  };
}
