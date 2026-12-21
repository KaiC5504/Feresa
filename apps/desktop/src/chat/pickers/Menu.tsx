import { createEffect, createSignal, For, type JSX, onCleanup, Show } from "solid-js";
import type { Choice } from "../../protocol/Choice";
import { ChatIcon } from "../icons";
import "./Menu.css";

/** A second list that opens to the side of one row, such as a model's effort levels. */
export type Submenu = {
  name: string;
  choices: Choice[];
  current?: string;
  onPick(id: string): void;
};

export type MenuGroup = {
  label?: string;
  choices: Choice[];
  current?: string;
  /** Shown but not pickable. */
  disabled?: string[];
  onPick(id: string): void;
  /** The side list a row opens, if any. */
  submenu?(id: string): Submenu | undefined;
};

const EDGE = 8;
const GAP = 4;

/** A chip that opens a list of choices above it. */
export function Menu(props: {
  label: string;
  name: string;
  icon?: JSX.Element;
  end?: boolean;
  /** The quiet look of the line under the message box, instead of a chip. */
  quiet?: boolean;
  groups: MenuGroup[];
}) {
  const [open, setOpen] = createSignal(false);
  // The row under the pointer or holding focus.
  const [active, setActive] = createSignal<string>();
  // The side list is kept by its row's choice: the groups are rebuilt whenever the chat's meta changes.
  const [sideFor, setSideFor] = createSignal<string>();
  const [place, setPlace] = createSignal({ left: 0, top: 0 });
  let root!: HTMLDivElement;
  let trigger!: HTMLButtonElement;
  let list: HTMLDivElement | undefined;
  let sideList: HTMLDivElement | undefined;
  let focusSide = false;

  const submenuOf = (group: MenuGroup, id: string) => {
    const sub = group.submenu?.(id);
    return sub !== undefined && sub.choices.length > 0 ? sub : undefined;
  };
  const side = () => {
    const id = sideFor();
    if (id === undefined) return undefined;
    for (const group of props.groups) {
      const sub = submenuOf(group, id);
      if (sub !== undefined) return sub;
    }
    return undefined;
  };
  // One row is lit, and only it shows its chevron: the active row, else the one whose list is open.
  const lit = (id: string) => (active() ?? sideFor()) === id;
  const sideRow = () => [...(list?.querySelectorAll<HTMLElement>(".popover-row") ?? [])].find((row) => row.dataset.id === sideFor());

  const onOutside = (event: PointerEvent) => {
    if (!root.contains(event.target as Node)) close();
  };
  function close() {
    setOpen(false);
    setActive(undefined);
    setSideFor(undefined);
    document.removeEventListener("pointerdown", onOutside);
  }
  function toggle() {
    if (open()) return close();
    setOpen(true);
    document.addEventListener("pointerdown", onOutside);
  }
  onCleanup(() => document.removeEventListener("pointerdown", onOutside));

  function openSide(id: string, focus: boolean) {
    focusSide = focus;
    if (sideFor() === id) {
      if (focus) focusCurrent();
    } else setSideFor(id);
  }
  function closeSide(refocus = false) {
    if (sideFor() === undefined) return;
    if (refocus) sideRow()?.querySelector<HTMLButtonElement>(".popover-item")?.focus();
    setSideFor(undefined);
  }
  /** A hovered row's side list replaces any other at once; a row without one closes it. */
  function hoverRow(id: string, hasSide: boolean) {
    setActive(id);
    if (hasSide) openSide(id, false);
    else closeSide();
  }
  const sideItems = () => [...(sideList?.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]') ?? [])];
  function focusCurrent() {
    const items = sideItems();
    (items.find((item) => item.getAttribute("aria-checked") === "true") ?? items[0])?.focus({ preventScroll: true });
  }

  // Beside the list on the right, or on the left when the window has no room there, its first choice
  // level with the row that opened it.
  createEffect(() => {
    const opener = sideRow();
    if (side() === undefined || sideList === undefined || opener === undefined || list === undefined) return;
    const box = root.getBoundingClientRect();
    const beside = list.getBoundingClientRect();
    const row = opener.getBoundingClientRect();
    const own = sideList.getBoundingClientRect();
    const lead = (sideItems()[0]?.getBoundingClientRect().top ?? own.top) - own.top;
    let left = beside.right + GAP;
    if (left + own.width > innerWidth - EDGE) left = beside.left - GAP - own.width;
    left = Math.max(EDGE, left);
    const top = Math.max(EDGE, Math.min(row.top - lead, innerHeight - EDGE - own.height));
    setPlace({ left: Math.round(left - box.left), top: Math.round(top - box.top) });
    if (focusSide) focusCurrent();
    focusSide = false;
  });

  function onSideKeyDown(event: KeyboardEvent) {
    const items = sideItems();
    const at = items.indexOf(document.activeElement as HTMLButtonElement);
    if (event.key === "ArrowLeft" || event.key === "Escape") closeSide(true);
    else if (event.key === "ArrowDown") items[(at + 1) % items.length]?.focus();
    else if (event.key === "ArrowUp") items[(at - 1 + items.length) % items.length]?.focus();
    else return;
    event.preventDefault();
    event.stopPropagation();
  }

  return (
    <div
      class="picker"
      classList={{ "picker-end": props.end }}
      ref={root}
      onKeyDown={(event) => {
        if (event.key === "Escape" && open()) {
          event.stopPropagation();
          close();
          trigger.focus();
        }
      }}
    >
      <button
        ref={trigger}
        type="button"
        class={props.quiet ? "composer-quiet" : "composer-chip"}
        aria-label={`${props.name}: ${props.label}`}
        aria-haspopup="menu"
        aria-expanded={open()}
        onClick={toggle}
      >
        {props.icon}
        <span>{props.label}</span>
      </button>
      <Show when={open()}>
        <div
          class="popover"
          role="menu"
          aria-label={props.name}
          ref={list}
          onScroll={() => closeSide()}
          onPointerLeave={() => setActive(undefined)}
        >
          <For each={props.groups}>
            {(group) => (
              <div class="picker-group" role="group" aria-label={group.label}>
                <Show when={group.label}>
                  <p class="popover-header">{group.label}</p>
                </Show>
                <For each={group.choices}>
                  {(choice) => {
                    const submenu = () => submenuOf(group, choice.id);
                    const toSide = (event: KeyboardEvent) => {
                      if (event.key !== "ArrowRight" || submenu() === undefined) return;
                      event.preventDefault();
                      openSide(choice.id, true);
                    };
                    return (
                      <div
                        class="popover-row"
                        data-id={choice.id}
                        onPointerEnter={() => hoverRow(choice.id, submenu() !== undefined)}
                        onFocusIn={() => setActive(choice.id)}
                      >
                        <button
                          type="button"
                          class="popover-item"
                          role="menuitemradio"
                          aria-checked={choice.id === group.current}
                          disabled={group.disabled?.includes(choice.id)}
                          onKeyDown={toSide}
                          onClick={() => {
                            group.onPick(choice.id);
                            close();
                          }}
                        >
                          <span class="popover-item-label">{choice.label}</span>
                          <Show when={choice.id === group.current}>
                            <ChatIcon name="check" />
                          </Show>
                        </button>
                        {/* Kept on every row that has a side list, so the menu is as wide whichever row is lit. */}
                        <Show when={submenu()}>
                          {(sub) => (
                            <button
                              type="button"
                              class="popover-sub"
                              style={{ visibility: lit(choice.id) ? undefined : "hidden" }}
                              role="menuitem"
                              aria-label={sub().name}
                              aria-haspopup="menu"
                              tabIndex={-1}
                              aria-expanded={sideFor() === choice.id}
                              onKeyDown={toSide}
                              // Hovering the row has already opened the list, so a press keeps it open; one
                              // from the keyboard (detail 0) moves focus into it.
                              onClick={(event) => openSide(choice.id, event.detail === 0)}
                            >
                              <ChatIcon name="chevron" />
                            </button>
                          )}
                        </Show>
                      </div>
                    );
                  }}
                </For>
              </div>
            )}
          </For>
        </div>
        <Show when={side()}>
          {(sub) => (
            <div
              ref={sideList}
              class="popover popover-side"
              role="menu"
              onPointerEnter={() => setActive(sideFor())}
              aria-label={sub().name}
              style={{ left: `${place().left}px`, top: `${place().top}px`, right: "auto", bottom: "auto" }}
              onKeyDown={onSideKeyDown}
            >
              <p class="popover-header">{sub().name}</p>
              <For each={sub().choices}>
                {(choice) => (
                  <button
                    type="button"
                    class="popover-item"
                    role="menuitemradio"
                    aria-checked={choice.id === sub().current}
                    onClick={() => {
                      sub().onPick(choice.id);
                      close();
                    }}
                  >
                    <span class="popover-item-label">{choice.label}</span>
                    <Show when={choice.id === sub().current}>
                      <ChatIcon name="check" />
                    </Show>
                  </button>
                )}
              </For>
            </div>
          )}
        </Show>
      </Show>
    </div>
  );
}
