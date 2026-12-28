import { createEffect, createMemo, createSignal, on, onCleanup, onMount } from "solid-js";
import { FindBar, MOST_MATCHES } from "./FindBar";

/** Between two blocks, so that no match runs from one into the next. */
const BETWEEN = "\0";
const BLOCK = "p, li, pre, td, th, h1, h2, h3, h4, h5, h6, blockquote, summary, div";

/** The text in the page as one, and where in it each text node starts. */
type Read = { nodes: { node: Text; from: number }[]; text: string };

function readAll(root: HTMLElement): Read {
  const nodes: Read["nodes"] = [];
  let text = "";
  let block: Element | null = null;
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT);
  while (walker.nextNode()) {
    const node = walker.currentNode;
    if (node.nodeName === "BR") text += "\n";
    if (!(node instanceof Text)) continue;
    if (node.parentElement?.closest(".code-head")) continue;
    const own = node.parentElement!.closest(BLOCK);
    if (own !== block) text += BETWEEN;
    block = own;
    nodes.push({ node, from: text.length });
    text += node.data;
  }
  return { nodes, text };
}

/** Every place that says `word`, whatever its case and however its lines are broken. */
function placesOf({ nodes, text }: Read, word: string): Range[] {
  const wanted = word.replace(/[.*+?^${}()|[\]\\]/g, "\\$&").replace(/\s+/g, "\\s+");
  const found: Range[] = [];
  let at = 0;
  for (const match of text.matchAll(new RegExp(wanted, "giu"))) {
    if (found.length === MOST_MATCHES) break;
    const end = match.index + match[0].length;
    const holds = (place: number) => place <= nodes[at]!.from + nodes[at]!.node.length;
    while (!holds(match.index + 1)) at++;
    const range = document.createRange();
    range.setStart(nodes[at]!.node, Math.max(0, match.index - nodes[at]!.from));
    while (!holds(end)) at++;
    range.setEnd(nodes[at]!.node, Math.max(0, end - nodes[at]!.from));
    found.push(range);
  }
  return found;
}

/** Find in the preview: `box` scrolls and `root` holds the text, which more still comes to while it is `growing`. */
export function PreviewFind(props: { box: HTMLElement; root: HTMLElement; growing: boolean; onReady(focus: () => void): void; onClose(): void }) {
  const [word, setWord] = createSignal("");
  const [found, setFound] = createSignal<Range[]>([]);
  const [at, setAt] = createSignal(0);
  let input!: HTMLInputElement;
  /** Kept from one key to the next: in a long file it takes far longer to read than to search. */
  let read: Read | undefined;
  const places = () => (word().trim() === "" ? [] : placesOf((read ??= readAll(props.root)), word()));

  const mark = () => {
    const now = found()[at()];
    CSS.highlights.set("file-found", new Highlight(...found()));
    const front = new Highlight(...(now === undefined ? [] : [now]));
    front.priority = 1;
    CSS.highlights.set("file-found-now", front);
  };
  function goTo(place: number) {
    setAt(place);
    mark();
    const now = found()[place];
    if (now === undefined) return;
    for (let fold = now.startContainer.parentElement?.closest("details"); fold; fold = fold.parentElement?.closest("details"))
      fold.open = true;
    const room = props.box.getBoundingClientRect();
    const own = now.getBoundingClientRect();
    if (own.top < room.top + 60 || own.bottom > room.bottom - 20)
      props.box.scrollTop += own.top - room.top - room.height / 2;
    const wide = now.startContainer.parentElement?.closest<HTMLElement>("pre, table");
    if (!wide) return;
    const frame = wide.getBoundingClientRect();
    if (own.left < frame.left || own.right > frame.right) wide.scrollLeft += own.left - frame.left - frame.width / 2;
  }
  const look = () => {
    setWord(input.value);
    setFound(places());
    const top = props.box.getBoundingClientRect().top;
    // From what is on screen on, so the page stays where it is while the word grows.
    goTo(Math.max(0, found().findIndex((range) => range.getBoundingClientRect().bottom > top)));
  };
  const step = (by: number) => found().length > 0 && goTo((at() + by + found().length) % found().length);

  // Colours that load, pictures and changes to the file replace the text the marks are on.
  const lookAgain = () => {
    setFound(places());
    setAt((place) => Math.max(0, Math.min(place, found().length - 1)));
    mark();
  };
  const changes = new MutationObserver(() => {
    read = undefined;
    if (!props.growing) lookAgain();
  });
  createEffect(on(() => props.growing, (growing) => growing || lookAgain(), { defer: true }));
  onMount(() => {
    changes.observe(props.root, { childList: true, subtree: true });
    const focus = () => {
      input.focus();
      input.select();
    };
    props.onReady(focus);
    focus();
  });
  onCleanup(() => {
    changes.disconnect();
    CSS.highlights.delete("file-found");
    CSS.highlights.delete("file-found-now");
  });

  const counted = createMemo(() => {
    const { length } = found();
    if (word().trim() === "" || (length === 0 && props.growing)) return "";
    return length === 0 ? "No match" : `${at() + 1} of ${length === MOST_MATCHES ? `${length}+` : length}`;
  });
  return (
    <div class="file-find file-preview-find">
      <FindBar
        ref={(made) => (input = made)}
        value=""
        count={counted()}
        onInput={look}
        onNext={() => step(1)}
        onPrevious={() => step(-1)}
        onClose={() => props.onClose()}
      />
    </div>
  );
}
