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
  /** For a label that may hold a link: the button gets this name and lies under the link instead of around it. */
  buttonName?: string;
  children: JSX.Element;
}) {
  const [open, setOpen] = props.open;
  const toggle = () => setOpen((now) => !now);
  const expanded = () => (props.disabled ? undefined : open());
  const line = () => (
    <>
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
    </>
  );
  return (
    <div class={`fold ${props.class ?? ""}`} classList={{ "fold-open": open() }}>
      <Show
        when={props.buttonName !== undefined}
        fallback={
          <button
            type="button"
            class="fold-line"
            title={props.title}
            aria-expanded={expanded()}
            disabled={props.disabled}
            onClick={toggle}
          >
            {line()}
          </button>
        }
      >
        <div class="fold-line" title={props.title}>
          <button
            type="button"
            class="fold-button"
            aria-label={props.buttonName}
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
