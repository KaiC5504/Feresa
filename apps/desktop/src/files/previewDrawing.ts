import { createSignal } from "solid-js";
import { finishCodeBlocks } from "../chat/CodeBlock";
import { type Piece, previewPieces } from "./previewHtml";
import { swap, type View, viewOf } from "./previewPlace";

/** How long the window's other work waits at most, unless a single piece takes longer. */
const TURN_MS = 8;

type Drawn = {
  key: string;
  hasLinks: boolean;
  /** It stands for old ones that are still there. */
  standsIn: boolean;
  element: HTMLElement;
};

function draw({ goesOn, height, html }: Piece): HTMLElement {
  const element = document.createElement("div");
  element.className = "file-preview-piece";
  element.classList.toggle("file-preview-goes-on", goesOn);
  element.style.setProperty("contain-intrinsic-block-size", `auto ${height}px`);
  element.innerHTML = html();
  finishCodeBlocks(element);
  return element;
}

const summaryOf = (fold: Element) => fold.querySelector(":scope > summary")?.textContent.trim() ?? "";

export type Drawing = ReturnType<typeof createDrawing>;

/** A Markdown file as it reads, made piece by piece so that the window never waits for the whole of it. */
export function createDrawing() {
  const root = document.createElement("div");
  root.className = "md file-preview-text";
  const lost = new Map<HTMLImageElement, ChildNode>();
  const [growing, setGrowing] = createSignal(false);
  let shown: string | undefined;
  let links = "";
  let wanted: Piece[] = [];
  let keys = new Set<string>();
  /** The first pieces of `wanted`, then what is left of the text before. */
  let drawn: Drawn[] = [];
  let old: Drawn[] = [];
  /** From here on `drawn` stands for the first of `old`. */
  let kept = 0;
  /** Whether each `<details>` was open before the change, by its summary; not those that share one and differ. */
  let folds = new Map<string, boolean | undefined>();
  let timer: ReturnType<typeof setTimeout> | undefined;

  /** Takes out the first `count` of `old`: all that stands for them is drawn. */
  function takeOut(count: number, view: View | undefined) {
    const elements = (some: Drawn[]) => some.map(({ element }) => element);
    if (count > 0) swap(elements(old.splice(0, count)), elements(drawn.slice(kept)), view);
  }

  function drawNext(view: View | undefined): Element | undefined {
    const piece = wanted[drawn.length]!;
    const same = old.findIndex(({ key }) => key === piece.key);
    if (same !== -1) {
      takeOut(same, view);
      const stays = old.shift()!;
      drawn.push(stays);
      if (stays.standsIn) return undefined;
      for (const one of drawn.slice(kept)) one.standsIn = false;
      kept = drawn.length;
      return undefined;
    }
    const element = draw(piece);
    for (const fold of element.querySelectorAll("details")) fold.open = folds.get(summaryOf(fold)) ?? fold.open;
    root.insertBefore(element, old[0]?.element ?? null);
    drawn.push({ key: piece.key, hasLinks: piece.hasLinks, standsIn: old.length > 0, element });
    // What is being read stays until all that stands for it is there.
    if (old[0] !== undefined && old[0].element !== view?.piece && !keys.has(old[0].key)) old.shift()!.element.remove();
    return element;
  }

  function turn(onDrawn: (pieces: Element[]) => void) {
    const until = performance.now() + TURN_MS;
    const fresh: Element[] = [];
    const view = old.length > 0 ? viewOf(root) : undefined;
    while (drawn.length < wanted.length) {
      const element = drawNext(view);
      if (element) fresh.push(element);
      if (performance.now() >= until) break;
    }
    const isWhole = drawn.length === wanted.length;
    if (isWhole) {
      takeOut(old.length, view);
      for (const one of drawn) one.standsIn = false;
      for (const [img, words] of lost) if (!root.contains(words)) lost.delete(img);
    }
    if (fresh.length > 0) onDrawn(fresh);
    setGrowing(!isWhole);
    timer = isWhole ? undefined : setTimeout(turn, 0, onDrawn);
  }

  return {
    /** What is in the page, one element for each piece. */
    root,
    /** The pictures that did not load, with the words that stand in for each. */
    lost,
    /** Whether more of the text is still to come. */
    growing,
    /** Draws the first screens of `text` at once and the rest in turns, each handed to `onDrawn`; what is there already stays. */
    show(text: string, onDrawn: (pieces: Element[]) => void) {
      clearTimeout(timer);
      if (text !== shown) {
        old = [...drawn, ...old];
        const next = previewPieces(
          text,
          old.map(({ key }) => key),
        );
        // A new address turns `[names]` far from it into links.
        if (next.links !== links) old = old.map((one) => (one.hasLinks ? { ...one, key: "" } : one));
        drawn = [];
        kept = 0;
        folds = new Map();
        for (const fold of root.querySelectorAll("details")) {
          const summary = summaryOf(fold);
          folds.set(summary, folds.has(summary) && folds.get(summary) !== fold.open ? undefined : fold.open);
        }
        wanted = next.pieces;
        keys = new Set(wanted.map(({ key }) => key));
        links = next.links;
        shown = text;
      }
      turn(onDrawn);
    },
    /** Until the next `show`. */
    pause: () => clearTimeout(timer),
  };
}
