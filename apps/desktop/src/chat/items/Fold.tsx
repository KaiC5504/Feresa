import type { Accessor, JSX, Setter } from "solid-js";
import { Show } from "solid-js";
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
  children: JSX.Element;
}) {
  const [open, setOpen] = props.open;
  return (
    <div class={`fold ${props.class ?? ""}`} classList={{ "fold-open": open() }}>
      <button
        type="button"
        class="fold-line"
        title={props.title}
        aria-expanded={props.disabled ? undefined : open()}
        disabled={props.disabled}
        onClick={() => setOpen((now) => !now)}
      >
        {props.icon}
        <span class="fold-label" data-truncate>
          {props.label}
        </span>
        <Show when={props.end}>
          <span class="fold-end">{props.end}</span>
        </Show>
        <Show when={!props.disabled}>
          <ChatIcon name="chevron" class="fold-chevron" />
        </Show>
      </button>
      <Show when={open() && !props.disabled}>
        <div class="fold-body">{props.children}</div>
      </Show>
    </div>
  );
}
