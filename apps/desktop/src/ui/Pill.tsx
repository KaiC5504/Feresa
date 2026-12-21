import type { JSX } from "solid-js";
import "./Pill.css";

export function Pill(props: { selected?: boolean; onClick?(): void; children: JSX.Element }) {
  return (
    <button
      type="button"
      class="pill"
      classList={{ "pill-selected": props.selected === true }}
      aria-pressed={props.selected}
      onClick={() => props.onClick?.()}
    >
      {props.children}
    </button>
  );
}
