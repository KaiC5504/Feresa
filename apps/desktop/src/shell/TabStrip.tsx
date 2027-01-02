import { Show, untrack } from "solid-js";
import type { PageSound } from "../browser/shell";
import { TabSpeaker } from "../browser/TabSpeaker";
import { ClaudeMark } from "../chat/ClaudeMark";
import type { DeviceKind } from "../protocol/DeviceKind";
import { Each, idOf } from "../ui/Each";
import { Icon, type IconName } from "../ui/Icon";
import { IconButton } from "../ui/IconButton";
import { StatusMark } from "../ui/StatusMark";
import { menuPoint } from "./menuPoint";
import "./TabStrip.css";

export type TabStatus = "running" | "waiting" | "needs_you" | "failed";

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
  const placeOf = (id: string) => props.tabs.findIndex((tab) => tab.id === id);

  function close(id: string) {
    const at = placeOf(id);
    props.onClose(id);
    // It stays while it asks what to do with unsaved text.
    if (placeOf(id) >= 0) return;
    // The close button that had the focus is gone with its tab; the tab now in its place takes it.
    const tabs = list.querySelectorAll<HTMLElement>('[role="tab"]');
    (tabs[Math.min(at, tabs.length - 1)] ?? add)?.focus();
  }

  return (
    <nav class="tabstrip ui-row" aria-label="Tabs" data-drag-region>
      <div class="tabstrip-tabs ui-row" role="tablist" data-drag-region ref={list} onWheel={scrollSideways}>
        <Each of={props.tabs} key={idOf}>
          {(tab) => {
            const { id } = untrack(tab);
            const selected = () => id === props.selected;
            const label = () => tab().label;
            const page = () => tab().page;
            return (
              <div class="tab ui-row" classList={{ "tab-selected": selected() }}>
                <button
                  type="button"
                  role="tab"
                  class="tab-label ui-row"
                  aria-selected={selected()}
                  title={tab().title ?? (page() || tab().cut ? label() : undefined)}
                  onClick={() => props.onSelect(id)}
                  onDblClick={() => props.onRename?.(id)}
                  onContextMenu={(event) => {
                    if (props.onMenu === undefined) return;
                    event.preventDefault();
                    props.onMenu(id, menuPoint(event, 0, 4));
                  }}
                >
                  <Show
                    when={tab().claude}
                    fallback={<Show when={tab().icon}>{(icon) => <Icon name={icon()} />}</Show>}
                  >
                    <ClaudeMark />
                  </Show>
                  <Show
                    when={tab().device}
                    fallback={
                      <Show when={tab().status !== undefined || tab().unread}>
                        <StatusMark status={tab().status ?? "idle"} unread={tab().unread} />
                      </Show>
                    }
                  >
                    {(kind) => <Icon name={kind()} />}
                  </Show>
                  <Show when={page() || tab().cut} fallback={label()}>
                    <Show when={page()}>
                      <Show when={page()?.icon} fallback={<Icon name="globe" />}>
                        {(icon) => <img class="tab-icon" src={icon()} alt="" />}
                      </Show>
                    </Show>
                    <span class="tab-page-title" data-truncate>
                      {label()}
                    </span>
                  </Show>
                  <Show when={tab().badge !== undefined}>
                    {" "}
                    <span class="tab-badge">{tab().badge}</span>
                  </Show>
                </button>
                <Show when={page()?.sound}>
                  {(sound) => <TabSpeaker name={label()} sound={sound()} shown={page()?.heard === true} onChange={(next) => props.onSound?.(id, next)} />}
                </Show>
                <button
                  type="button"
                  class="tab-close ui-center"
                  classList={{ "tab-close-unsaved": tab().unsaved }}
                  aria-label={`Close ${label()}${tab().unsaved ? ", not saved" : ""}`}
                  onClick={() => close(id)}
                >
                  <Icon name="close" small />
                </button>
              </div>
            );
          }}
        </Each>
      </div>
      <Show when={props.onAdd}>
        <IconButton
          unhinted
          class="tabstrip-add"
          icon="plus"
          label="New tab"
          ref={add}
          onClick={(event) => props.onAdd?.(event.currentTarget)}
        />
      </Show>
    </nav>
  );
}

/** A mouse wheel only turns up and down; the strip has no scrollbar, so that turn scrolls it sideways. */
function scrollSideways(event: WheelEvent & { currentTarget: HTMLDivElement }) {
  if (event.deltaX === 0) event.currentTarget.scrollLeft += event.deltaY;
}
