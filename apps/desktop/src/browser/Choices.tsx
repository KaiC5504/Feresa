import { For, type JSX } from "solid-js";

/** Buttons of which the one that is chosen stays pressed. */
export function Choices<T>(props: {
  class: string;
  /** Of each button. */
  one?: string;
  label: string;
  all: readonly (readonly [T, string])[];
  chosen?: T;
  onChoose(one: T): void;
  children?: JSX.Element;
}) {
  return (
    <div class={props.class} role="group" aria-label={props.label}>
      {props.children}
      <For each={props.all}>
        {([which, name]) => (
          <button type="button" class={props.one} aria-pressed={props.chosen === which} onClick={() => props.onChoose(which)}>
            {name}
          </button>
        )}
      </For>
    </div>
  );
}
