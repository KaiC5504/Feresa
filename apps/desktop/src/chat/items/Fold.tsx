import type { Accessor, JSX, Setter } from "solid-js";
import { createUniqueId, Show } from "solid-js";
import { ChatIcon } from "../icons";

/** One quiet line that opens to what is under it; `open` is kept by the caller so it outlives the row. */
export function Fold(props: {
  open: [Accessor<boolean>, Setter<boolean>];
  icon: JSX.Element;
  label: JSX.Element;
  end?: JSX.Element;
  class?: string;
  /** The line's tooltip. */
  title?: string;
  disabled?: boolean;
  /** The label may hold a link, so the button lies under the line instead of around it. */
  mayHoldLink?: boolean;
  children: JSX.Element;
}) {
  const [open, setOpen] = props.open;
  const labelId = createUniqueId();
  const endId = createUniqueId();
  const toggle = () => setOpen((now) => !now);
  const expanded = () => (props.disabled ? undefined : open());
  const line = () => (
    <>
      {props.icon}
      <span id={labelId} class="fold-label one-line" data-truncate>
        {props.label}
      </span>
      <Show when={props.end}>
        <span id={endId} class="fold-end">{props.end}</span>
      </Show>
      <Show when={!props.disabled}>
        <ChatIcon name="chevron" class="fold-chevron" />
      </Show>
    </>
  );
  return (
    <div class={`fold ${props.class ?? ""}`} classList={{ "fold-open": open() }}>
      <Show
        when={props.mayHoldLink}
        fallback={
          <button
            type="button"
            class="fold-line in-row"
            title={props.title}
            aria-expanded={expanded()}
            disabled={props.disabled}
            onClick={toggle}
          >
            {line()}
          </button>
        }
      >
        <div class="fold-line in-row" title={props.title}>
          <button
            type="button"
            class="fold-button"
            title={props.title}
            aria-labelledby={`${labelId} ${endId}`}
            aria-expanded={expanded()}
            disabled={props.disabled}
            onClick={toggle}
          />
          {line()}
        </div>
      </Show>
      <Show when={open() && !props.disabled}>
        <div class="fold-body">{props.children}</div>
      </Show>
    </div>
  );
}
