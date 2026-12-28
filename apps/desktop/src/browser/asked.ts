import type { AppDeed } from "../protocol/AppDeed";
import type { PageDeed } from "../protocol/PageDeed";
import type { ScreenDeed } from "../protocol/ScreenDeed";
import type { SimulatorDeed } from "../protocol/SimulatorDeed";
import { later } from "../simulator/buttons";

type Deed = PageDeed | SimulatorDeed | ScreenDeed | AppDeed;
type Size = { width: number; height: number };
type Place = { x: number; y: number };

const USUAL_NOTCHES = 3;
const MOST_NOTCHES = 50;

const DOING: Record<Exclude<Deed, "press" | "select" | "wait">, string> = {
  click: "Clicking",
  double_click: "Clicking",
  right_click: "Clicking",
  tap: "Tapping",
  swipe: "Swiping",
  drag: "Dragging",
  hover: "Pointing",
  scroll: "Scrolling",
  type: "Typing",
  turn: "Turning it",
  back: "Going back",
  forward: "Going forward",
  reload: "Reloading",
  close: "Closing it",
};

/** What Claude does, as the owner reads it. */
export function doing(deed: Deed, text?: string): string {
  if (deed === "press") return `Pressing ${text ?? "a key"}`;
  if (deed === "select") return `Choosing ${text ?? "an option"}`;
  if (deed === "wait") return `Waiting for “${text ?? ""}”`;
  return DOING[deed];
}

/** The point that Claude gave as `what`, in a picture of this size. */
export function pointIn({ width, height }: Size, said: string | undefined, what: string): Place {
  const [, x, y] = /^\s*(\d+(?:\.\d+)?)\s*,\s*(\d+(?:\.\d+)?)\s*$/.exec(said ?? "") ?? [];
  if (x === undefined || Number(x) > width || Number(y) > height) {
    throw new Error(`Give ${what} as x,y in the picture, which is ${width} by ${height}. Nothing was done.`);
  }
  return { x: Number(x), y: Number(y) };
}

/** Which of `ways` to scroll and how far, from something like `down 5`. */
export function scrollOf(said: string | undefined, ways: string[]): { way: string; notches: number } {
  const [, word = "", count] = /^\s*([a-z]+)(?:\s+(\d+))?\s*$/i.exec(said ?? "") ?? [];
  const way = word.toLowerCase();
  if (!ways.includes(way)) {
    throw new Error(`Give text as ${ways.slice(0, -1).join(", ")} or ${ways.at(-1)}, with how many notches after it, such as down 5. Nothing was done.`);
  }
  return { way, notches: Math.min(Number(count ?? USUAL_NOTCHES), MOST_NOTCHES) };
}

/** Waits until a screen has answered and is still; whether it changed since `before`, a count of its changes. */
export async function settled(
  screen: { changes(): number; stillFor(): number | undefined },
  before: number,
  { look, answers, still, moves }: { look: number; answers: number; still: number; moves: number },
) {
  const began = performance.now();
  const passed = () => performance.now() - began;
  while (screen.changes() === before && passed() < answers) await later(look);
  while ((screen.stillFor() ?? 0) < still && passed() < moves) await later(look);
  return screen.changes() !== before;
}

/** Why Claude's `what` did not come in the session's tab, where `open` is another. */
export const notPut = (what: string, open: string | undefined) =>
  new Error(
    open === undefined
      ? `This session can take no ${what} now.`
      : `The owner has ${open} open in this session's tab. Use that one, by leaving the name out, or ask them.`,
  );
