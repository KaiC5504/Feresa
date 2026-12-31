import { For, type JSX, Show, splitProps } from "solid-js";
import type { GithubKind } from "../protocol/GithubKind";
import type { GithubLabel } from "../protocol/GithubLabel";
import { IconButton } from "../ui/IconButton";
import { Skeleton } from "../ui/Skeleton";
import { kindWords } from "./format";
import { GhIcon, type GhIconName } from "./icons";
import { inOrder } from "./lists";

/** A label's own colour when GitHub gave a proper one; GitHub keeps it as six hex digits. */
export const labelColor = (color: string) => (/^[0-9a-f]{6}$/i.test(color) ? `#${color}` : undefined);

export function Label(props: { label: GithubLabel }) {
  return (
    <span class="gh-label">
      <i style={{ background: labelColor(props.label.color) }} />
      {props.label.name}
    </span>
  );
}

export function Labels(props: { labels: GithubLabel[] }) {
  return <For each={inOrder(props.labels)}>{(label) => <Label label={label} />}</For>;
}

export function GhButton(props: {
  kind?: "primary" | "ghost";
  icon?: GhIconName;
  disabled?: boolean;
  title?: string;
  /** Whether what it folds out is shown. */
  expanded?: boolean;
  ref?(button: HTMLButtonElement): void;
  onClick(): void;
  children: JSX.Element;
}) {
  return (
    <button
      ref={(button) => props.ref?.(button)}
      type="button"
      class={`gh-pill ui-inline gh-${props.kind ?? "tone"}`}
      aria-expanded={props.expanded}
      disabled={props.disabled}
      title={props.title}
      onClick={() => props.onClick()}
    >
      <Show when={props.icon}>{(name) => <GhIcon name={name()} />}</Show>
      {props.children}
    </button>
  );
}

export function GhIconButton(props: {
  icon: GhIconName;
  label: string;
  /** The tooltip, where it says less than the spoken name. */
  title?: string;
  class?: string;
  ref?: HTMLButtonElement | ((button: HTMLButtonElement) => void);
  disabled?: boolean;
  /** Whether the menu it opens is open; a button without one leaves it out. */
  open?: boolean;
  onClick: JSX.EventHandler<HTMLButtonElement, MouseEvent>;
}) {
  const [own, rest] = splitProps(props, ["icon", "class", "open"]);
  return (
    <IconButton
      class={`gh-icon-button ${own.class ?? ""}`}
      aria-haspopup={own.open === undefined ? undefined : "menu"}
      aria-expanded={own.open}
      {...rest}
    >
      <GhIcon name={own.icon} />
    </IconButton>
  );
}

/** `backTo` names where Back leads when that is not the list. */
export function Crumb(props: { kind: GithubKind; project: string; backTo?: string; onBack(): void }) {
  return (
    <div class="gh-crumb ui-row">
      <button type="button" class="gh-back ui-inline" onClick={() => props.onBack()}>
        <GhIcon name="back" />
        <span class="gh-back-to">{props.backTo ?? kindWords[props.kind].many}</span>
      </button>
      <span aria-hidden="true">·</span>
      <span>{props.project}</span>
    </div>
  );
}

export function SkeletonRows(props: { count: number }) {
  return (
    <For each={Array.from({ length: props.count })}>
      {() => (
        <div class="gh-skeleton-row" aria-hidden="true">
          <Skeleton width="16px" height="16px" />
          <Skeleton width="55%" height="14px" />
          <Skeleton width="35%" height="11px" />
        </div>
      )}
    </For>
  );
}

/** Something that did not load, said where it would have shown, with a way to ask again. */
export function Problem(props: { message: string; onRetry(): void }) {
  return (
    <div class="gh-problem ui-row" role="alert">
      <span>{props.message}</span>
      <GhButton onClick={() => props.onRetry()}>Retry</GhButton>
    </div>
  );
}
