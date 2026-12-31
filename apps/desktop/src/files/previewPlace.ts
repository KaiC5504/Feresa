import { getOrMake } from "../state/collections";

export const topOf = (element: Element | undefined) => element?.getBoundingClientRect().top ?? 0;

/** What is on top of the view: a block of a piece, and where it began. */
export interface View {
  box: Element;
  piece: Element;
  block: Element;
  top: number;
}

/** At the very start there is nothing to keep in place: what comes in there is to be seen. */
export function viewOf(root: Element): View | undefined {
  const box = root.parentElement;
  if (box === null || box.scrollTop === 0) return undefined;
  const top = topOf(box);
  const under = (parent: Element) => [...parent.children].find((one) => one.getBoundingClientRect().bottom > top);
  const piece = under(root);
  if (piece === undefined) return undefined;
  const block = under(piece) ?? piece.lastElementChild ?? piece;
  return { box, piece, block, top: topOf(block) };
}

/** Something to tell a place by. */
export interface Mark {
  piece: HTMLElement;
  text: string;
  place(): DOMRect;
}

/** Each line of code that says something. Its colours cut it into many text nodes. */
function linesOf(code: Element, piece: HTMLElement): Mark[] {
  const lines: { text: string; from: [Node, number]; to: [Node, number] }[] = [];
  const walker = document.createTreeWalker(code, NodeFilter.SHOW_TEXT);
  let goesOn = false;
  while (walker.nextNode()) {
    const node = walker.currentNode as Text;
    let at = 0;
    for (const [i, part] of node.data.split("\n").entries()) {
      if (i > 0) goesOn = false;
      const end = at + part.length;
      if (part !== "" && goesOn) {
        const line = lines.at(-1)!;
        line.text += part;
        line.to = [node, end];
      } else if (part !== "") lines.push({ text: part, from: [node, at], to: [node, end] });
      goesOn ||= part !== "";
      at = end + 1;
    }
  }
  return lines.map(({ text, from, to }) => ({
    piece,
    text,
    place() {
      const range = document.createRange();
      range.setStart(...from);
      range.setEnd(...to);
      return range.getBoundingClientRect();
    },
  }));
}

/** The blocks in `pieces` and what they are made of: a list, a quote or code can be longer than the view. */
export const marksIn = (pieces: HTMLElement[]): Mark[] =>
  pieces.flatMap((piece) =>
    [...piece.querySelectorAll(":scope > *, p, li, tr, summary, pre, h1, h2, h3, h4, h5, h6")]
      .filter((block) => block.closest("details:not([open]) > :not(summary)") === null)
      .flatMap((block) => [
        { piece, text: block.textContent, place: () => block.getBoundingClientRect() },
        ...(block.matches("pre") ? linesOf(block, piece) : []),
      ]),
  );

/** How many marks on either side tell two that read the same apart. */
const NEAR = 10;

/**
 * The first of `was`, in the given order, that is in `now` too, as its number in each. One with a neighbour that is
 * there as well goes before one without, as a few words alone can be anywhere.
 */
export function sameMark(was: string[], now: string[], order: Iterable<number>): [number, number] | undefined {
  const places = new Map<string, number[]>();
  for (const [at, text] of now.entries()) getOrMake(places, text, () => []).push(at);
  let alone: [number, number] | undefined;
  for (const at of order) {
    const found = was[at]!.trim() === "" ? undefined : places.get(was[at]!);
    if (found === undefined) continue;
    let best = { place: 0, alike: 0 };
    for (const place of found) {
      let alike = 0;
      for (let i = -NEAR; i <= NEAR; i++) if (was[at + i] !== undefined && was[at + i] === now[place + i]) alike++;
      if (alike > best.alike) best = { place, alike };
    }
    if (best.alike > 1) return [at, best.place];
    alone ??= [at, best.place];
  }
  return alone;
}

/** Gives the pieces that will fill `view` the height they have, not the one they were taken for: it could end too soon. */
function fit(pieces: HTMLElement[], view: View) {
  let room = view.box.clientHeight;
  for (const piece of pieces) {
    if (room <= 0) return;
    piece.style.contentVisibility = "visible";
    const { height } = piece.getBoundingClientRect();
    piece.style.contentVisibility = "";
    piece.style.setProperty("contain-intrinsic-block-size", `auto ${height}px`);
    room -= height;
  }
}

/** Takes `gone` out of the page once `come` is there in its place, and leaves what was read in `view` where it was. */
export function swap(gone: HTMLElement[], come: HTMLElement[], view: View | undefined) {
  const at = view ? gone.findIndex((piece) => piece === view.piece) : -1;
  let held: { mark: Mark; top: number } | undefined;
  if (view && at !== -1) {
    // What came in above may have moved it since.
    const moved = view.top - topOf(view.block);
    const { top, bottom } = view.box.getBoundingClientRect();
    const was = marksIn(gone.slice(at));
    const now = marksIn(come);
    const seen: number[] = [];
    const above: number[] = [];
    let below = 0;
    for (; below < was.length; below++) {
      const place = was[below]!.place();
      if (place.top + moved >= bottom) break;
      if (place.bottom + moved > top) seen.push(below);
      else above.unshift(below);
    }
    const rest = Array.from({ length: was.length - below }, (_, i) => below + i);
    const texts = (marks: Mark[]) => marks.map(({ text }) => text);
    const same = sameMark(texts(was), texts(now), [...seen, ...above, ...rest]);
    held = same && { mark: now[same[1]]!, top: was[same[0]]!.place().top + moved };
  }
  for (const element of gone) element.remove();
  if (!held) return;
  fit(come.slice(come.indexOf(held.mark.piece)), view!);
  view!.box.scrollTop += held.mark.place().top - held.top;
}
