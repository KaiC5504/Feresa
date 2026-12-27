import { createMemo, For, Show } from "solid-js";
import type { PageSound } from "../browser/shell";
import { TabSpeaker } from "../browser/TabSpeaker";
import { ClaudeMark } from "../chat/ClaudeMark";
import type { DeviceKind } from "../protocol/DeviceKind";
import { Icon, type IconName } from "../ui/Icon";
import { StatusMark } from "../ui/StatusMark";
import "./TabStrip.css";

export type TabStatus = "running" | "needs_you" | "failed";

export function TabStrip(props: {
  tabs: {
    id: string;
    label: string;
    badge?: number;
    status?: TabStatus;
    unread?: boolean;
    /** Claude's own chat, or a page it is at work in. */
    claude?: boolean;
    /** The device its session has moved to, in place of the status. */
    device?: DeviceKind;
    /** A web page, with its site's icon once that is known. */
    page?: { icon?: string; sound?: PageSound; /** Its speaker shows. */ heard?: boolean };
    icon?: IconName;
    /** A name of any length, cut off as a page's title is. */
    cut?: boolean;
    /** Text typed in it is not saved. */
    unsaved?: boolean;
    title?: string;
  }[];
  selected?: string;
  onSelect(id: string): void;
  onClose(id: string): void;
  onSound?(id: string, sound: PageSound): void;
  onRename?(id: string): void;
  onMenu?(id: string, at: { x: number; y: number }): void;
  /** Given the add button, for anything that opens beside it; without it there is no button. */
  onAdd?(button: HTMLElement): void;
}) {
  let list!: HTMLDivElement;
  let add: HTMLButtonElement | undefined;
  // Keyed by id, so a tab keeps its element, and the focus, while others come, go or change.
  const ids = createMemo(() => props.tabs.map((tab) => tab.id));
  const tabOf = (id: string) => props.tabs.find((tab) => tab.id === id);

  function close(id: string) {
    const at = ids().indexOf(id);
    props.onClose(id);
    // It stays while it asks what to do with unsaved text.
    if (ids().includes(id)) return;
    // The close button that had the focus is gone with its tab; the tab now in its place takes it.
    const tabs = list.querySelectorAll<HTMLElement>('[role="tab"]');
    (tabs[Math.min(at, tabs.length - 1)] ?? add)?.focus();
  }

  return (
    <nav class="tabstrip" aria-label="Tabs" data-drag-region>
      <div class="tabstrip-tabs" role="tablist" data-drag-region ref={list} onWheel={scrollSideways}>
        <For each={ids()}>
          {(id) => {
            const selected = () => id === props.selected;
            const label = () => tabOf(id)?.label ?? "";
            const badge = () => tabOf(id)?.badge;
            const status = () => tabOf(id)?.status;
            const page = () => tabOf(id)?.page;
            return (
              <div class="tab" classList={{ "tab-selected": selected() }}>
                <button
                  type="button"
                  role="tab"
                  class="tab-label"
                  aria-selected={selected()}
                  title={tabOf(id)?.title ?? (page() || tabOf(id)?.cut ? label() : undefined)}
                  onClick={() => props.onSelect(id)}
                  onDblClick={() => props.onRename?.(id)}
                  onContextMenu={(event) => {
                    if (props.onMenu === undefined) return;
                    event.preventDefault();
                    // The context-menu key gives no pointer position, so the menu opens under the tab.
                    const box = event.currentTarget.getBoundingClientRect();
                    const fromKey = event.clientX === 0 && event.clientY === 0;
                    props.onMenu(id, fromKey ? { x: box.left, y: box.bottom + 4 } : { x: event.clientX, y: event.clientY });
                  }}
                >
                  <Show
                    when={tabOf(id)?.claude}
                    fallback={<Show when={tabOf(id)?.icon}>{(icon) => <Icon name={icon()} />}</Show>}
                  >
                    <ClaudeMark />
                  </Show>
                  <Show
                    when={tabOf(id)?.device}
                    fallback={
                      <Show when={status() !== undefined || tabOf(id)?.unread}>
                        <StatusMark status={status() ?? "idle"} unread={tabOf(id)?.unread} />
                      </Show>
                    }
                  >
                    {(kind) => <Icon name={kind()} />}
                  </Show>
                  <Show when={page() || tabOf(id)?.cut} fallback={label()}>
                    <Show when={page()}>
                      <Show when={page()?.icon} fallback={<Icon name="globe" />}>
                        {(icon) => <img class="tab-icon" src={icon()} alt="" />}
                      </Show>
                    </Show>
                    <span class="tab-page-title" data-truncate>
                      {label()}
                    </span>
                  </Show>
                  <Show when={badge() !== undefined}>
                    {" "}
                    <span class="tab-badge">{badge()}</span>
                  </Show>
                </button>
                <Show when={page()?.sound}>
                  {(sound) => <TabSpeaker name={label()} sound={sound()} shown={page()?.heard === true} onChange={(next) => props.onSound?.(id, next)} />}
                </Show>
                <button
                  type="button"
                  class="tab-close"
                  classList={{ "tab-close-unsaved": tabOf(id)?.unsaved }}
                  aria-label={`Close ${label()}${tabOf(id)?.unsaved ? ", not saved" : ""}`}
                  onClick={() => close(id)}
                >
                  <Icon name="close" small />
                </button>
              </div>
            );
          }}
        </For>
      </div>
      <Show when={props.onAdd}>
        <button
          type="button"
          class="tabstrip-add"
          aria-label="New tab"
          ref={add}
          onClick={(event) => props.onAdd?.(event.currentTarget)}
        >
          <Icon name="plus" />
        </button>
      </Show>
    </nav>
  );
}

/** A mouse wheel only turns up and down; the strip has no scrollbar, so that turn scrolls it sideways. */
function scrollSideways(event: WheelEvent & { currentTarget: HTMLDivElement }) {
  if (event.deltaX === 0) event.currentTarget.scrollLeft += event.deltaY;
}
