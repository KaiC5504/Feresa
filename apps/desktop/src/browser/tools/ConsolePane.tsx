import { createEffect, createMemo, createSignal, For, on, onMount, Show } from "solid-js";
import { IconButton } from "../IconButton";
import { plain } from "../site";
import { type Console, type Entry, type Kind, plainEntry } from "./console";
import type { RemoteObject } from "./protocol";
import { FilterBox } from "./ToolsPanel";
import { shownValue } from "./values";

const LEVELS = { all: "All", error: "Errors", warning: "Warnings" } as const;
type Level = keyof typeof LEVELS;
/** Within this of the end the newest message stays in view. */
const NEAR_END = 24;
const past: string[] = [];

export function ConsolePane(props: { console: Console }) {
  const [filter, setFilter] = createSignal("");
  const [level, setLevel] = createSignal<Level>("all");
  let list!: HTMLDivElement;
  let atEnd = true;
  const shown = createMemo(() => {
    const words = filter().trim().toLowerCase();
    return props.console
      .entries()
      .filter(({ kind }) => level() === "all" || kind === level())
      .filter((entry) => words === "" || `${plainEntry(entry)} ${entry.place?.short ?? ""}`.toLowerCase().includes(words));
  });
  const toEnd = () => atEnd && (list.scrollTop = list.scrollHeight);
  createEffect(on(shown, () => queueMicrotask(toEnd)));
  onMount(toEnd);

  return (
    <div class="tools-pane">
      <div class="tools-bar">
        <IconButton icon="clear" label="Clear the console" onClick={() => props.console.clear()} />
        <FilterBox label="Filter messages" value={filter()} onInput={setFilter} />
        <div class="tools-levels" role="group" aria-label="Messages shown">
          <For each={Object.entries(LEVELS) as [Level, string][]}>
            {([which, name]) => (
              <button type="button" class="tools-level" aria-pressed={level() === which} onClick={() => setLevel(which)}>
                {name}
              </button>
            )}
          </For>
        </div>
      </div>
      <div
        ref={list}
        class="tools-list console-list"
        role="log"
        aria-label="Console"
        onScroll={() => (atEnd = list.scrollHeight - list.scrollTop - list.clientHeight < NEAR_END)}
      >
        <For each={shown()} fallback={<p class="tools-empty">No messages.</p>}>
          {(entry) => <Message entry={entry} console={props.console} />}
        </For>
      </div>
      <Prompt console={props.console} onRun={() => (atEnd = true)} />
    </div>
  );
}

const MARKS: Partial<Record<Kind, string>> = { input: "›", result: "‹" };

function Message(props: { entry: Entry; console: Console }) {
  return (
    <div class="console-entry" data-kind={props.entry.kind}>
      <span class="console-mark" aria-hidden="true">
        {MARKS[props.entry.kind]}
      </span>
      <div class="console-words">
        <Show when={props.entry.text !== ""}>
          <span>{plainLines(props.entry.text)} </span>
        </Show>
        <For each={props.entry.values}>
          {(value) => <Value value={value} console={props.console} inside={props.entry.kind === "result"} />}
        </For>
      </div>
      <Show when={props.entry.place}>
        {(place) => (
          <span class="console-place" title={plain(place().whole)}>
            {plain(place().short)}
          </span>
        )}
      </Show>
    </div>
  );
}

/** Keeps the line breaks that `plain` would take out. */
const plainLines = (text: string) => text.split("\n").map(plain).join("\n");

/** One value, that opens when there is something inside it. */
function Value(props: { value: RemoteObject; name?: string; console: Console; inside: boolean }) {
  const [parts, setParts] = createSignal<{ name: string; value: RemoteObject }[]>();
  const [open, setOpen] = createSignal(false);
  const opens = () => props.value.objectId !== undefined && props.value.type !== "symbol";
  const text = () => plainLines(shownValue(props.value, props.inside || props.name !== undefined));
  // A message's own words keep the message's colour.
  const kind = () => {
    if (props.value.subtype === "null") return "undefined";
    return props.value.type === "string" && !props.inside ? undefined : props.value.type;
  };
  async function toggle() {
    setOpen(!open());
    if (open() && parts() === undefined) setParts(await props.console.inside(props.value).catch(() => []));
  }
  const Words = () => (
    <>
      <Show when={props.name}>
        <span class="value-name">{plain(props.name!)}: </span>
      </Show>
      <span data-value={kind()}>{text()}</span>
    </>
  );
  return (
    <span class="value" classList={{ "value-part": props.name !== undefined }}>
      <Show when={opens()} fallback={<Words />}>
        <button type="button" class="value-open" aria-expanded={open()} onClick={() => void toggle()}>
          <Words />
        </button>
      </Show>
      <Show when={open() && parts()}>
        {(all) => (
          <span class="value-parts">
            <For each={all()} fallback={<span class="value-none">nothing inside</span>}>
              {(part) => <Value name={part.name} value={part.value} console={props.console} inside />}
            </For>
          </span>
        )}
      </Show>
    </span>
  );
}

function Prompt(props: { console: Console; onRun(): void }) {
  let box!: HTMLTextAreaElement;
  let at = past.length;
  const grow = () => {
    box.style.height = "auto";
    box.style.height = `${Math.min(box.scrollHeight, 140)}px`;
  };
  const show = (text: string) => {
    box.value = text;
    grow();
  };
  function onKeyDown(event: KeyboardEvent) {
    if (event.isComposing) return;
    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      const script = box.value.trim();
      if (script === "") return;
      if (past.at(-1) !== script) past.push(script);
      at = past.length;
      show("");
      props.onRun();
      void props.console.run(script);
    } else if ((event.key === "ArrowUp" && !box.value.slice(0, box.selectionStart).includes("\n")) ||
      (event.key === "ArrowDown" && !box.value.slice(box.selectionEnd).includes("\n"))) {
      const to = at + (event.key === "ArrowUp" ? -1 : 1);
      if (to < 0 || to > past.length) return;
      event.preventDefault();
      at = to;
      show(past[at] ?? "");
    }
  }
  return (
    <label class="console-prompt">
      <span aria-hidden="true">›</span>
      <textarea
        ref={box}
        rows="1"
        aria-label="Run JavaScript"
        placeholder="Run JavaScript on the page"
        autocomplete="off"
        spellcheck={false}
        onInput={grow}
        onKeyDown={onKeyDown}
      />
    </label>
  );
}
