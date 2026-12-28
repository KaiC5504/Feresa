import type { JSX } from "solid-js";
import { Icon, type IconName } from "../ui/Icon";
import "./IconButton.css";

export type IconButtonProps = {
  class?: string;
  icon: IconName;
  label: string;
  /** The hint, where it says something else than `label`. */
  title?: string;
  keys?: string;
  pressed?: boolean;
  /** Whether the menu it opens is open. */
  expanded?: boolean;
  disabled?: boolean;
  onClick(): void;
  children?: JSX.Element;
};

/** The round button of the tabs, their cards and their tools. */
export function IconButton(props: IconButtonProps) {
  return (
    <button
      type="button"
      class={`icon-button ${props.class ?? ""}`}
      aria-label={props.label}
      aria-keyshortcuts={props.keys}
      aria-pressed={props.pressed}
      aria-haspopup={props.expanded === undefined ? undefined : "menu"}
      aria-expanded={props.expanded}
      title={props.title ?? props.label}
      disabled={props.disabled}
      onClick={() => props.onClick()}
    >
      <Icon name={props.icon} />
      {props.children}
    </button>
  );
}
