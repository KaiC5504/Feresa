import { createSignal, For, type JSX, Match, onCleanup, onMount, Show, Switch } from "solid-js";
import { Icon } from "../ui/Icon";
import "./flows.css";

export type Point = { x: number; y: number };
/**
 * `checked` makes the entry one of a set of choices, ticked when true; `detail` is said quietly after the label;
 * `icon` stands before the label; `entries` open in a list beside the entry; `line` parts the entries above it from
 * those below.
 */
export type MenuEntry =
  | { label: string; detail?: string; checked?: boolean; icon?(): JSX.Element; onSelect(): void }
  | { label: string; icon?(): JSX.Element; entries: MenuEntry[] }
  | { heading: string } | { line: true };

const EDGE = 8;
const BESIDE = 4;
/** On the way to the list beside it the pointer may cross other entries. */
const CROSSING_MS = 200;

const itemsIn = (list: HTMLElement) => [...list.querySelectorAll<HTMLButtonElement>('[role^="menuitem"]')];

/** Puts a menu at a point, moved back inside the window near its right or bottom edge. */
function place(list: HTMLElement, x: number, y: number) {
  const box = list.getBoundingClientRect();
  list.style.left = `${Math.max(EDGE, Math.min(x, innerWidth - box.width - EDGE))}px`;
  list.style.top = `${Math.max(EDGE, Math.min(y, innerHeight - box.height - EDGE))}px`;
}

/** Moves the focus among `items` for an arrow key, Home or End. Returns whether the key was one of them. */
export function moveFocus(event: KeyboardEvent, items: HTMLElement[]): boolean {
  const at = items.indexOf(document.activeElement as HTMLElement);
  if (event.key === "ArrowDown") items[(at + 1) % items.length]?.focus();
  else if (event.key === "ArrowUp") items[(at - 1 + items.length) % items.length]?.focus();
  else if (event.key === "Home") items[0]?.focus();
  else if (event.key === "End") items[items.length - 1]?.focus();
  else return false;
  return true;
}

/**
 * A list of actions at a point on screen, closed by a pick, Escape, Tab or a press outside it.
 * `many` makes the ticked entries a set any number of which can be on, rather than one choice.
 */
export function Menu(props: { at: Point; label: string; entries: MenuEntry[]; many?: boolean; onClose(): void }) {
  let list!: HTMLDivElement;
  let beside: HTMLDivElement | undefined;
  let leaving: number | undefined;
  const opener = document.activeElement instanceof HTMLElement ? document.activeElement : undefined;
  const [side, setSide] = createSignal<{ row: HTMLElement; label: string; entries: MenuEntry[] }>();

  function close(refocus: boolean) {
    props.onClose();
    if (refocus) opener?.focus();
  }

  const outside = (event: PointerEvent) => {
    const at = event.target as Node;
    if (!list.contains(at) && beside?.contains(at) !== true) close(false);
  };

  onMount(() => {
    place(list, props.at.x, props.at.y);
    itemsIn(list)[0]?.focus();
    document.addEventListener("pointerdown", outside, true);
  });
  onCleanup(() => {
    clearTimeout(leaving);
    document.removeEventListener("pointerdown", outside, true);
  });

  function openSide(row: HTMLElement, label: string, entries: MenuEntry[], focus: boolean) {
    clearTimeout(leaving);
    if (side()?.row !== row) setSide({ row, label, entries });
    (focus && beside !== undefined ? itemsIn(beside)[0] : row)?.focus();
  }
  function leaveSide() {
    clearTimeout(leaving);
    leaving = window.setTimeout(setSide, CROSSING_MS);
  }

  function onKeyDown(event: KeyboardEvent) {
    const row = side()?.row;
    const inSide = beside?.contains(document.activeElement) === true;
    if (event.key === "Escape") close(true);
    else if (event.key === "Tab") close(false);
    else if (event.key === "ArrowRight" && !inSide && document.activeElement?.hasAttribute("aria-haspopup")) {
      (document.activeElement as HTMLElement).click();
    } else if (event.key === "ArrowLeft" && inSide) {
      row?.focus();
      setSide();
    } else if (!moveFocus(event, itemsIn(inSide ? beside! : list))) return;
    event.preventDefault();
    event.stopPropagation();
  }

  const Entries = (own: { entries: MenuEntry[]; onLeaveSide?(): void }) => (
    <For each={own.entries}>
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
          <Match when={"entries" in entry && entry}>
            {(more) => (
              <button
                type="button"
                class="menu-item"
                role="menuitem"
                aria-haspopup="menu"
                aria-expanded={side()?.entries === more().entries}
                tabIndex={-1}
                onPointerEnter={(event) => openSide(event.currentTarget, more().label, more().entries, false)}
                // A press by key has no detail, and goes on into the list it opens.
                onClick={(event) => openSide(event.currentTarget, more().label, more().entries, event.detail === 0)}
              >
                <Show when={more().icon}>
                  <span class="menu-icon">{more().icon?.()}</span>
                </Show>
                <span data-truncate>{more().label}</span>
                <span class="menu-more">
                  <Icon name="right" />
                </span>
              </button>
            )}
          </Match>
          <Match when={"onSelect" in entry && entry}>
            {(item) => (
              <button
                type="button"
                class="menu-item"
                role={item().checked === undefined ? "menuitem" : props.many ? "menuitemcheckbox" : "menuitemradio"}
                aria-checked={item().checked}
                tabIndex={-1}
                onPointerEnter={() => own.onLeaveSide?.()}
                onClick={() => {
                  close(true);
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

  return (
    <>
      <div
        ref={list}
        class="menu"
        classList={{ "menu-many": props.many === true }}
        role="menu"
        aria-label={props.label}
        style={{ left: `${props.at.x}px`, top: `${props.at.y}px` }}
        onKeyDown={onKeyDown}
        onContextMenu={(event) => event.preventDefault()}
      >
        <Entries entries={props.entries} onLeaveSide={leaveSide} />
      </div>
      <Show when={side()} keyed>
        {(open) => {
          onMount(() => {
            const from = list.getBoundingClientRect();
            const width = beside!.getBoundingClientRect().width;
            const fits = from.right + BESIDE + width + EDGE <= innerWidth;
            const first = open.row.getBoundingClientRect().top - (itemsIn(list)[0]!.getBoundingClientRect().top - from.top);
            place(beside!, fits ? from.right + BESIDE : from.left - BESIDE - width, first);
          });
          onCleanup(() => (beside = undefined));
          return (
            <div
              ref={beside}
              class="menu"
              role="menu"
              aria-label={open.label}
              onKeyDown={onKeyDown}
              onPointerEnter={() => clearTimeout(leaving)}
              onContextMenu={(event) => event.preventDefault()}
            >
              <Entries entries={open.entries} />
            </div>
          );
        }}
      </Show>
    </>
  );
}
