import {
  closeSearchPanel,
  findNext,
  findPrevious,
  getSearchQuery,
  SearchQuery,
  setSearchQuery,
} from "@codemirror/search";
import type { EditorView, Panel } from "@codemirror/view";
import { createSignal } from "solid-js";
import { render } from "solid-js/web";
import { Icon, type IconName } from "../ui/Icon";

/** Counting goes no further than this in a file full of matches. */
export const MOST_MATCHES = 1000;

function count(view: EditorView): string {
  const query = getSearchQuery(view.state);
  if (query.search === "") return "";
  const { from, to } = view.state.selection.main;
  let at = 0;
  let of = 0;
  const cursor = query.getCursor(view.state);
  for (let next = cursor.next(); !next.done && of < MOST_MATCHES; next = cursor.next()) {
    of++;
    if (next.value.from === from && next.value.to === to) at = of;
  }
  if (of === 0) return "No match";
  const all = of === MOST_MATCHES ? `${of}+` : `${of}`;
  return at === 0 ? all : `${at} of ${all}`;
}

/** Find in a file, drawn as the browser's. */
export function FindBar(props: {
  ref(box: HTMLInputElement): void;
  value: string;
  count: string;
  onInput(): void;
  onNext(): void;
  onPrevious(): void;
  onClose(): void;
}) {
  let box!: HTMLInputElement;
  const button = (icon: IconName, label: string, onClick: () => void) => (
    <button type="button" class="page-note-button" aria-label={label} title={label} onClick={onClick}>
      <Icon name={icon} />
    </button>
  );
  return (
    <div
      class="popover page-note"
      role="search"
      onKeyDown={(event) => {
        if (event.isComposing) return;
        if (event.key === "Escape") props.onClose();
        else if (event.key === "Enter" && event.target === box) event.shiftKey ? props.onPrevious() : props.onNext();
        else return;
        event.preventDefault();
        event.stopPropagation();
      }}
    >
      <label class="page-search">
        <Icon name="find" />
        <input
          ref={(made) => {
            box = made;
            props.ref(made);
          }}
          class="page-find-box"
          main-field="true"
          type="text"
          aria-label="Find in file"
          autocomplete="off"
          spellcheck={false}
          value={props.value}
          onInput={() => props.onInput()}
        />
      </label>
      <span class="page-find-count" role="status">
        {props.count}
      </span>
      {button("up", "Previous", () => props.onPrevious())}
      {button("down", "Next", () => props.onNext())}
      {button("close", "Close Find", () => props.onClose())}
    </div>
  );
}

/** The editor's own find in that bar. */
export function findPanel(view: EditorView): Panel {
  const dom = document.createElement("div");
  dom.className = "file-find";
  const [counted, setCounted] = createSignal(count(view));
  let box!: HTMLInputElement;

  const look = () => {
    view.dispatch({ effects: setSearchQuery.of(new SearchQuery({ search: box.value, literal: true })) });
    // From the start of the match in view, so it stays while the word grows.
    view.dispatch({ selection: { anchor: view.state.selection.main.from } });
    if (box.value === "") return;
    // The library selects the whole word again with each match, and the next letter would replace it.
    const { selectionStart, selectionEnd } = box;
    findNext(view);
    box.setSelectionRange(selectionStart, selectionEnd);
  };
  const dispose = render(
    () => (
      <FindBar
        ref={(made) => (box = made)}
        value={getSearchQuery(view.state).search}
        count={counted()}
        onInput={look}
        onNext={() => findNext(view)}
        onPrevious={() => findPrevious(view)}
        onClose={() => closeSearchPanel(view)}
      />
    ),
    dom,
  );
  return {
    dom,
    top: true,
    mount() {
      box.focus();
      box.select();
    },
    update(update) {
      const asked = update.transactions.some((change) => change.effects.some((effect) => effect.is(setSearchQuery)));
      if (asked && document.activeElement !== box) box.value = getSearchQuery(update.state).search;
      if (asked || update.docChanged || update.selectionSet) setCounted(count(view));
    },
    destroy: dispose,
  };
}
