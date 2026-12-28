import type { JSX } from "solid-js";
import "./Button.css";

export function Button(props: {
  kind?: "tone" | "primary" | "ghost";
  size?: "md" | "sm";
  onClick?(): void;
  disabled?: boolean;
  /** Its spoken name, where the words on it need the row they are in. */
  label?: string;
  /** Whether what it opens under itself is open. */
  expanded?: boolean;
  ref?: HTMLButtonElement | ((button: HTMLButtonElement) => void);
  children: JSX.Element;
}) {
  return (
    <button
      ref={props.ref as (button: HTMLButtonElement) => void}
      type="button"
      class={`btn btn-${props.kind ?? "tone"} btn-${props.size ?? "md"}`}
      aria-label={props.label}
      aria-expanded={props.expanded}
      disabled={props.disabled}
      onClick={() => props.onClick?.()}
    >
      {props.children}
    </button>
  );
}
