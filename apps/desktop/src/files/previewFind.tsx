import { createMemo, createSignal, onCleanup, onMount } from "solid-js";
import { FindBar, MOST_MATCHES } from "./FindBar";

/** Between two blocks, so that no match runs from one into the next. */
const BETWEEN = "\0";
const BLOCK = "p, li, pre, td, th, h1, h2, h3, h4, h5, h6, blockquote, summary, div";

/** Every place under `root` that says `word`, whatever its case and however its lines are broken. */
function placesOf(root: HTMLElement, word: string): Range[] {
  if (word.trim() === "") return [];
  const nodes: { node: Text; from: number }[] = [];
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

/** Find in the preview: `box` scrolls and `root` holds the text. */
export function PreviewFind(props: { box: HTMLElement; root: HTMLElement; onReady(focus: () => void): void; onClose(): void }) {
  const [word, setWord] = createSignal("");
  const [found, setFound] = createSignal<Range[]>([]);
  const [at, setAt] = createSignal(0);
  let input!: HTMLInputElement;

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
    setFound(placesOf(props.root, word()));
    const top = props.box.getBoundingClientRect().top;
    // From what is on screen on, so the page stays where it is while the word grows.
    goTo(Math.max(0, found().findIndex((range) => range.getBoundingClientRect().bottom > top)));
  };
  const step = (by: number) => found().length > 0 && goTo((at() + by + found().length) % found().length);

  // Colours that load, pictures and changes to the file replace the text the marks are on.
  const changes = new MutationObserver(() => {
    setFound(placesOf(props.root, word()));
    setAt((place) => Math.max(0, Math.min(place, found().length - 1)));
    mark();
  });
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
    if (word().trim() === "") return "";
    const { length } = found();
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
