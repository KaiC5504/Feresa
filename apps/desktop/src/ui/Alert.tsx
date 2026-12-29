import { Show } from "solid-js";
import { Dynamic } from "solid-js/web";

/** What went wrong, which a screen reader says at once; nothing while there is nothing to say. */
export function Alert(props: { as?: "span"; class: string; text?: string | false }) {
  return (
    <Show when={props.text}>
      {(text) => (
        <Dynamic component={props.as ?? "p"} class={props.class} role="alert">
          {text()}
        </Dynamic>
      )}
    </Show>
  );
}
