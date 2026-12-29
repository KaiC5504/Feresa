import { For, Show } from "solid-js";

export type Suggestion = { value: string; label: string; detail?: string };

/** The files after an `@` or the commands after a `/`; the composer's text box keeps focus and drives it. */
export function Suggestions(props: {
  label: string;
  items: Suggestion[];
  active: number;
  empty: string;
  onPick(item: Suggestion): void;
  onHover(index: number): void;
}) {
  return (
    <div class="popover suggestions" role="listbox" aria-label={props.label}>
      <Show when={props.items.length > 0} fallback={<p class="popover-empty">{props.empty}</p>}>
        <For each={props.items}>
          {(item, index) => (
            <button
              type="button"
              class="popover-item in-row"
              role="option"
              tabIndex={-1}
              aria-selected={index() === props.active}
              onPointerDown={(event) => event.preventDefault()}
              onPointerMove={() => props.onHover(index())}
              onClick={() => props.onPick(item)}
            >
              <span class="popover-item-label">{item.label}</span>
              <Show when={item.detail}>
                <span class="popover-item-detail one-line" data-truncate>
                  {item.detail}
                </span>
              </Show>
            </button>
          )}
        </For>
      </Show>
    </div>
  );
}
