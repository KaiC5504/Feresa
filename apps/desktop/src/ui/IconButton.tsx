import { type JSX, Show, splitProps } from "solid-js";
import { Icon, type IconName } from "./Icon";

type Attributes = Omit<JSX.ButtonHTMLAttributes<HTMLButtonElement>, "aria-label">;

/** A button that is only an icon; `title` is its hint, where that says something else than `label`. */
export function IconButton(props: Attributes & { label: string; icon?: IconName }) {
  const [own, rest] = splitProps(props, ["label", "icon", "class", "children"]);
  return (
    <button type="button" class={`icon-button ${own.class ?? ""}`} aria-label={own.label} title={own.label} {...rest}>
      <Show when={own.icon}>{(name) => <Icon name={name()} />}</Show>
      {own.children}
    </button>
  );
}
