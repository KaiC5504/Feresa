import { createEffect, For, type JSX, Match, on, onCleanup, onMount, Show, Switch } from "solid-js";
import "./flows.css";

/** `above` is where a menu with no room under the point ends instead, so it does not cover what opened it. */
export type Point = { x: number; y: number; above?: number };
/**
 * `checked` makes the entry one of a set of choices, ticked when true; `detail` is said quietly after the label;
 * `icon` stands before the label; `line` parts the entries above it from those below; `bad` is red, for what
 * takes something away. `stays` keeps the menu open: its `checked` must be a getter and the entry the same
 * object while the menu is open, or a pick draws the entry anew.
 */
export type MenuItem = { label: string; detail?: string; checked?: boolean; bad?: boolean; stays?: boolean; icon?(): JSX.Element; onSelect(): void };
export type MenuEntry = MenuItem | { heading: string } | { line: true };
export type MenuSearch = { label: string; onInput(words: string): void; first?(): MenuItem | undefined };

const EDGE = 8;

export const itemsIn = (list: HTMLElement) => [...list.querySelectorAll<HTMLButtonElement>('[role^="menuitem"]')];

/** Puts a menu at a point, moved back inside the window near its right or bottom edge. */
function place(list: HTMLElement, { x, y, above }: Point) {
  const box = list.getBoundingClientRect();
  const fits = y + box.height <= innerHeight - EDGE;
  list.style.left = `${Math.max(EDGE, Math.min(x, innerWidth - box.width - EDGE))}px`;
  list.style.top = `${Math.max(EDGE, !fits && above !== undefined ? above - box.height : Math.min(y, innerHeight - box.height - EDGE))}px`;
}

/** Where a menu opens for a button: under it, or over it near the window's bottom. */
export function pointAt(button: HTMLElement): Point {
  const box = button.getBoundingClientRect();
  return { x: box.left, y: box.bottom + 6, above: box.top - 6 };
}

/** Moves the focus among `items` for an arrow key, Home or End. Returns whether the key was one of them. */
export function moveFocus(event: Pick<KeyboardEvent, "key">, items: HTMLElement[]): boolean {
  const at = items.indexOf(document.activeElement as HTMLElement);
  if (event.key === "ArrowDown") items[(at + 1) % items.length]?.focus();
  else if (event.key === "ArrowUp") items[(at - 1 + items.length) % items.length]?.focus();
  else if (event.key === "Home") items[0]?.focus();
  else if (event.key === "End") items[items.length - 1]?.focus();
  else return false;
  return true;
}

/**
 * Keeps a menu at a point on screen until a press outside it. Returns what closes it, with the focus back where it was
 * if `refocus`.
 */
export function createOpenMenu(menu: () => HTMLElement, props: { at: Point; onClose(): void }) {
  const opener = document.activeElement instanceof HTMLElement ? document.activeElement : undefined;
  function close(refocus: boolean) {
    props.onClose();
    if (refocus) opener?.focus();
  }
  const outside = (event: PointerEvent) => {
    if (!menu().contains(event.target as Node)) close(false);
  };
  onMount(() => {
    place(menu(), props.at);
    document.addEventListener("pointerdown", outside, true);
  });
  onCleanup(() => document.removeEventListener("pointerdown", outside, true));
  return close;
}

/** The entries of a menu; `onPick` closes it before the picked one acts, unless that one stays. */
export function Entries(props: { entries: MenuEntry[]; many?: boolean; onPick(): void }) {
  return (
    <For each={props.entries}>
      {(entry) => (
        <Switch>
          <Match when={"heading" in entry && entry}>
            {(heading) => (
              <p class="menu-heading" role="presentation">
                {heading().heading}
              </p>
            )}
          </Match>
          <Match when={"line" in entry}>
            <div class="menu-line" role="separator" />
          </Match>
          <Match when={"onSelect" in entry && entry}>
            {(item) => (
              <button
                type="button"
                class="menu-item"
                classList={{ "menu-bad": item().bad === true }}
                role={item().checked === undefined ? "menuitem" : props.many ? "menuitemcheckbox" : "menuitemradio"}
                aria-checked={item().checked}
                tabIndex={-1}
                onClick={() => {
                  if (item().stays !== true) props.onPick();
                  item().onSelect();
                }}
              >
                <Show when={item().checked !== undefined}>
                  <span class="menu-check" aria-hidden="true">
                    <Show when={item().checked}>
                      <svg class="icon" viewBox="0 0 24 24">
                        <path d="M5 12l4 4 10-10" />
                      </svg>
                    </Show>
                  </span>
                </Show>
                <Show when={item().icon}>
                  <span class="menu-icon">{item().icon?.()}</span>
                </Show>
                <span data-truncate>{item().label}</span>
                <Show when={item().detail}>{(detail) => <span class="menu-detail">{detail()}</span>}</Show>
              </button>
            )}
          </Match>
        </Switch>
      )}
    </For>
  );
}

/**
 * A list of actions at a point on screen, closed by a pick, Escape, Tab or a press outside it.
 * `many` makes the ticked entries a set any number of which can be on, rather than one choice.
 * `search` puts a field on top that has the keyboard first; whoever opens the menu finds the entries for its words.
 * Enter in it picks the first entry, or what `first` answers.
 */
export function Menu(props: {
  at: Point;
  label: string;
  entries: MenuEntry[];
  many?: boolean;
  wide?: boolean;
  search?: MenuSearch;
  /** Said under the entries: why there are none, or what they wait for. */
  note?: string;
  /** Said under the entries: what went wrong. */
  problem?: string;
  onClose(): void;
}) {
  let list!: HTMLDivElement;
  let field: HTMLInputElement | undefined;
  /** The entry that had the focus last, to find it again when the entries are drawn anew. */
  let last: { at: number; text: string | null } | undefined;
  const close = createOpenMenu(() => list, props);

  /** Puts the keyboard in the menu when it is not there: before the entries came, or since its entry was drawn anew. */
  function takeFocus() {
    if (document.activeElement !== list && list.contains(document.activeElement)) return;
    const items = itemsIn(list);
    const again = last && (items.find((item) => item.textContent === last!.text) ?? items[Math.min(last.at, items.length - 1)]);
    (again ?? field ?? items[0] ?? list).focus();
  }
  createEffect(
    on([() => props.entries, () => props.search !== undefined, () => props.note, () => props.problem], () => {
      // Fewer entries must not pull the field away from under the pointer.
      if (field !== undefined && field.value === "") {
        list.style.minHeight = "";
        list.style.minHeight = `${list.getBoundingClientRect().height}px`;
      }
      place(list, props.at);
      takeFocus();
    }),
  );

  function onFocusIn(event: FocusEvent) {
    const items = itemsIn(list);
    const at = items.indexOf(event.target as HTMLButtonElement);
    if (event.target !== list) last = at < 0 ? undefined : { at, text: items[at]!.textContent };
  }

  function pickFirst(items: HTMLElement[]) {
    if (props.search?.first === undefined) return items[0]?.click();
    const entry = props.search.first();
    if (entry === undefined) return;
    if (entry.stays !== true) close(true);
    entry.onSelect();
  }

  function onKeyDown(event: KeyboardEvent) {
    const items = itemsIn(list);
    const inField = field !== undefined && document.activeElement === field;
    if (event.key === "Escape") close(true);
    else if (event.key === "Tab") close(false);
    else if (inField && event.key === "Enter" && !event.isComposing) {
      if (field!.value.trim() !== "") pickFirst(items);
    } else if (inField && event.key === "ArrowUp") items.at(-1)?.focus();
    else if (inField && event.key !== "ArrowDown") return void event.stopPropagation();
    else if (field !== undefined && event.key === "ArrowUp" && document.activeElement === items[0]) field.focus();
    else if (!moveFocus(event, items)) return;
    event.preventDefault();
    event.stopPropagation();
  }

  return (
    <div
      ref={list}
      class="menu"
      classList={{ "menu-many": props.many === true || props.search !== undefined, "menu-wide": props.wide === true }}
      role="menu"
      tabIndex={-1}
      aria-label={props.label}
      style={{ left: `${props.at.x}px`, top: `${props.at.y}px` }}
      onKeyDown={onKeyDown}
      onFocusIn={onFocusIn}
      onContextMenu={(event) => event.preventDefault()}
    >
      <Show when={props.search}>
        {(search) => (
          <input
            ref={field}
            class="menu-search"
            type="text"
            aria-label={search().label}
            placeholder={search().label}
            spellcheck={false}
            onInput={(event) => search().onInput(event.currentTarget.value)}
          />
        )}
      </Show>
      <Entries entries={props.entries} many={props.many} onPick={() => close(true)} />
      <Show when={props.note}>{(note) => <p class="menu-heading">{note()}</p>}</Show>
      <Show when={props.problem}>
        {(problem) => (
          <p class="menu-problem" role="alert">
            {problem()}
          </p>
        )}
      </Show>
    </div>
  );
}
