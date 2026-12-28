import { type Accessor, createSignal } from "solid-js";
import { finishCodeBlocks } from "../chat/CodeBlock";
import { type Piece, previewPieces } from "./previewHtml";

/** How long the window's other work waits at most, unless a single piece takes longer. */
const TURN_MS = 8;

export interface Drawing {
  /** What is in the page, one element for each piece. */
  readonly root: HTMLElement;
  /** The pictures that did not load, with the words that stand in for each. */
  readonly lost: Map<HTMLImageElement, ChildNode>;
  /** Whether more of the text is still to come. */
  growing: Accessor<boolean>;
  /** Draws the first screens of `text` at once and the rest in turns, each handed to `onDrawn`; what is there already stays. */
  show(text: string, onDrawn: (pieces: Element[]) => void): void;
  /** Until the next `show`. */
  pause(): void;
}

type Drawn = { key: string; hasLinks: boolean; element: HTMLElement };

function draw({ key, hasLinks, goesOn, height, html }: Piece): Drawn {
  const element = document.createElement("div");
  element.className = "file-preview-piece";
  element.classList.toggle("file-preview-goes-on", goesOn);
  element.style.setProperty("contain-intrinsic-block-size", `auto ${height}px`);
  element.innerHTML = html();
  finishCodeBlocks(element);
  return { key, hasLinks, element };
}

/** A Markdown file as it reads, made piece by piece so that the window never waits for the whole of it. */
export function createDrawing(): Drawing {
  const root = document.createElement("div");
  root.className = "md file-preview-text";
  const lost: Drawing["lost"] = new Map();
  const [growing, setGrowing] = createSignal(false);
  let shown: string | undefined;
  let links = "";
  let wanted: Piece[] = [];
  let keys = new Set<string>();
  /** The first pieces of `wanted`, then what is left of the text before. */
  let drawn: Drawn[] = [];
  let old: Drawn[] = [];
  let timer: ReturnType<typeof setTimeout> | undefined;

  function drawNext(): Element | undefined {
    const piece = wanted[drawn.length]!;
    const same = old.findIndex(({ key }) => key === piece.key);
    if (same !== -1) {
      for (const { element } of old.splice(0, same)) element.remove();
      drawn.push(old.shift()!);
      return undefined;
    }
    const made = draw(piece);
    root.insertBefore(made.element, old[0]?.element ?? null);
    drawn.push(made);
    if (old[0] !== undefined && !keys.has(old[0].key)) old.shift()!.element.remove();
    return made.element;
  }

  function turn(onDrawn: (pieces: Element[]) => void) {
    const until = performance.now() + TURN_MS;
    const fresh: Element[] = [];
    while (drawn.length < wanted.length) {
      const element = drawNext();
      if (element) fresh.push(element);
      if (performance.now() >= until) break;
    }
    const isWhole = drawn.length === wanted.length;
    if (isWhole) {
      for (const { element } of old.splice(0)) element.remove();
      for (const [img, words] of lost) if (!root.contains(words)) lost.delete(img);
    }
    if (fresh.length > 0) onDrawn(fresh);
    setGrowing(!isWhole);
    timer = isWhole ? undefined : setTimeout(turn, 0, onDrawn);
  }

  return {
    root,
    lost,
    growing,
    show(text, onDrawn) {
      clearTimeout(timer);
      if (text !== shown) {
        const next = previewPieces(text);
        old = [...drawn, ...old];
        // A new address turns `[names]` far from it into links.
        if (next.links !== links) old = old.map((one) => (one.hasLinks ? { ...one, key: "" } : one));
        drawn = [];
        wanted = next.pieces;
        keys = new Set(wanted.map(({ key }) => key));
        links = next.links;
        shown = text;
      }
      turn(onDrawn);
    },
    pause: () => clearTimeout(timer),
  };
}
