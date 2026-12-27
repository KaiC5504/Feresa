import { For, type JSX, Match, onCleanup, onMount, Show, Switch } from "solid-js";
import "./flows.css";

export type Point = { x: number; y: number };
/**
 * `checked` makes the entry one of a set of choices, ticked when true; `detail` is said quietly after the label;
 * `icon` stands before the label; `line` parts the entries above it from those below.
 */
export type MenuEntry =
  | { label: string; detail?: string; checked?: boolean; icon?(): JSX.Element; onSelect(): void }
  | { heading: string } | { line: true };

const EDGE = 8;

export const itemsIn = (list: HTMLElement) => [...list.querySelectorAll<HTMLButtonElement>('[role^="menuitem"]')];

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
    place(menu(), props.at.x, props.at.y);
    document.addEventListener("pointerdown", outside, true);
  });
  onCleanup(() => document.removeEventListener("pointerdown", outside, true));
  return close;
}

/** The entries of a menu; `onPick` closes it before the picked one acts. */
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
                role={item().checked === undefined ? "menuitem" : props.many ? "menuitemcheckbox" : "menuitemradio"}
                aria-checked={item().checked}
                tabIndex={-1}
                onClick={() => {
                  props.onPick();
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
 */
export function Menu(props: { at: Point; label: string; entries: MenuEntry[]; many?: boolean; onClose(): void }) {
  let list!: HTMLDivElement;
  const close = createOpenMenu(() => list, props);
  onMount(() => itemsIn(list)[0]?.focus());

  function onKeyDown(event: KeyboardEvent) {
    if (event.key === "Escape") close(true);
    else if (event.key === "Tab") close(false);
    else if (!moveFocus(event, itemsIn(list))) return;
    event.preventDefault();
    event.stopPropagation();
  }

  return (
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
      <Entries entries={props.entries} many={props.many} onPick={() => close(true)} />
    </div>
  );
}
