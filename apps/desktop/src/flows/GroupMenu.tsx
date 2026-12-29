import { createSignal, createUniqueId, For, onCleanup, onMount, Show } from "solid-js";
import { Icon, type IconName } from "../ui/Icon";
import { createOpenMenu, Entries, itemsIn, type MenuEntry, moveFocus, type Point } from "./Menu";

export type MenuGroup = { label: string; icon: IconName; entries: MenuEntry[] };

/** On the way to the entries beside them the pointer may cross other groups. */
const CROSSING_MS = 200;
/** How far right a hand drifts that only goes up or down. */
const DRIFT = 8;

/** A menu in two columns: the groups, and beside them the entries of the one pointed at or focused. */
export function GroupMenu(props: { at: Point; label: string; groups: MenuGroup[]; onClose(): void }) {
  let menu!: HTMLDivElement;
  let column!: HTMLDivElement;
  let pane!: HTMLDivElement;
  let crossing: number | undefined;
  /** The furthest left the pointer has been on the group shown. */
  let leftmost = Infinity;
  const paneId = createUniqueId();
  const [shown, setShown] = createSignal(props.groups[0]!);
  const close = createOpenMenu(() => menu, props);
  const enterPane = () => itemsIn(pane)[0]?.focus();

  onMount(enterPane);
  onCleanup(() => clearTimeout(crossing));

  function show(group: MenuGroup, row: HTMLElement) {
    clearTimeout(crossing);
    leftmost = Infinity;
    row.focus();
    // While a web page has the keyboard, the focus moves in the window without a focus event.
    setShown(group);
  }

  function point(group: MenuGroup, event: PointerEvent & { currentTarget: HTMLElement }) {
    clearTimeout(crossing);
    if (group === shown()) return;
    const row = event.currentTarget;
    if (event.clientX <= leftmost + DRIFT) show(group, row);
    else crossing = window.setTimeout(() => show(group, row), CROSSING_MS);
  }

  function leaveColumn() {
    clearTimeout(crossing);
    leftmost = Infinity;
  }

  function onKeyDown(event: KeyboardEvent) {
    const inPane = pane.contains(document.activeElement);
    if (event.key === "Escape") close(true);
    else if (event.key === "Tab") close(false);
    else if (event.key === "ArrowRight" && !inPane) enterPane();
    else if (event.key === "ArrowLeft" && inPane) itemsIn(column)[props.groups.indexOf(shown())]?.focus();
    else if (!moveFocus(event, itemsIn(inPane ? pane : column))) return;
    event.preventDefault();
    event.stopPropagation();
  }

  return (
    <div
      ref={menu}
      class="menu menu-groups ui-stack"
      role="menu"
      aria-label={props.label}
      style={{ left: `${props.at.x}px`, top: `${props.at.y}px` }}
      onKeyDown={onKeyDown}
      onContextMenu={(event) => event.preventDefault()}
    >
      <div ref={column} class="menu-column ui-stack" role="presentation" onPointerLeave={leaveColumn}>
        <For each={props.groups}>
          {(group) => (
            <button
              type="button"
              class="menu-item ui-row"
              role="menuitem"
              aria-expanded={shown() === group}
              aria-controls={shown() === group ? paneId : undefined}
              tabIndex={-1}
              onPointerEnter={(event) => point(group, event)}
              onPointerMove={(event) => {
                if (group === shown()) leftmost = Math.min(leftmost, event.clientX);
              }}
              onFocus={() => setShown(group)}
              onClick={(event) => {
                show(group, event.currentTarget);
                // A press by key has no detail, and goes on into the entries.
                if (event.detail === 0) enterPane();
              }}
            >
              <span class="menu-icon">
                <Icon name={group.icon} />
              </span>
              <span data-truncate>{group.label}</span>
            </button>
          )}
        </For>
      </div>
      <Show when={shown()} keyed>
        {(group) => (
          <div ref={pane} id={paneId} class="menu-pane ui-stack" role="group" aria-label={group.label}>
            <Entries entries={group.entries} onPick={() => close(true)} />
          </div>
        )}
      </Show>
    </div>
  );
}
