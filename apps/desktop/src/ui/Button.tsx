import type { JSX } from "solid-js";
import "./Button.css";

export function Button(props: {
  kind?: "tone" | "primary" | "ghost";
  size?: "md" | "sm";
  onClick?(): void;
  disabled?: boolean;
  children: JSX.Element;
}) {
  return (
    <button
      type="button"
      class={`btn btn-${props.kind ?? "tone"} btn-${props.size ?? "md"}`}
      disabled={props.disabled}
      onClick={() => props.onClick?.()}
    >
      {props.children}
    </button>
  );
}
