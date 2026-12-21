import { createSignal, onCleanup, Show } from "solid-js";
import type { RemoteControl } from "../../protocol/RemoteControl";
import { ChatIcon } from "../icons";

/** Turns Remote Control on and off for the chat; right-click offers its link. A dot shows the link is live. */
export function RemoteButton(props: {
  /** The chat's choice. */
  on: boolean;
  /** Present while the link is live. */
  remote: RemoteControl | undefined;
  onToggle(): void;
  onOpenLink(url: string): void;
}) {
  const [menu, setMenu] = createSignal(false);
  let root!: HTMLDivElement;
  let list: HTMLDivElement | undefined;
  const items = () => [...(list?.querySelectorAll<HTMLElement>('[role="menuitem"]') ?? [])];
  function open() {
    setMenu(true);
    document.addEventListener("pointerdown", onOutside);
    items()[0]?.focus();
  }
  const onOutside = (event: PointerEvent) => {
    if (!root.contains(event.target as Node)) close();
  };
  function close() {
    setMenu(false);
    document.removeEventListener("pointerdown", onOutside);
  }
  onCleanup(() => document.removeEventListener("pointerdown", onOutside));
  const url = () => props.remote?.url ?? undefined;

  return (
    <div
      class="picker picker-end"
      ref={root}
      onKeyDown={(event) => {
        if (event.key === "Escape" && menu()) {
          event.stopPropagation();
          close();
          root.querySelector("button")?.focus();
          return;
        }
        if (!menu() || (event.key !== "ArrowDown" && event.key !== "ArrowUp")) return;
        event.preventDefault();
        const all = items();
        const at = all.indexOf(document.activeElement as HTMLElement);
        const step = event.key === "ArrowDown" ? 1 : -1;
        all[(at + step + all.length) % all.length]?.focus();
      }}
    >
      <button
        type="button"
        class="composer-quiet composer-remote"
        aria-label="Remote Control"
        title="Remote Control"
        aria-pressed={props.on}
        aria-description={props.remote !== undefined ? "Connected" : undefined}
        data-live={props.remote !== undefined ? "" : undefined}
        onClick={props.onToggle}
        onContextMenu={(event) => {
          event.preventDefault();
          open();
        }}
      >
        <ChatIcon name="phone" />
        <span>Remote</span>
      </button>
      <Show when={menu()}>
        <div class="popover" role="menu" aria-label="Remote Control" ref={list}>
          <Show when={url()}>
            {(link) => (
              <button
                type="button"
                class="popover-item"
                role="menuitem"
                onClick={() => {
                  close();
                  props.onOpenLink(link());
                }}
              >
                <span class="popover-item-label">Open link</span>
              </button>
            )}
          </Show>
          <button
            type="button"
            class="popover-item"
            role="menuitem"
            onClick={() => {
              close();
              props.onToggle();
            }}
          >
            <span class="popover-item-label">{props.on ? "Turn off" : "Turn on"}</span>
          </button>
        </div>
      </Show>
    </div>
  );
}
