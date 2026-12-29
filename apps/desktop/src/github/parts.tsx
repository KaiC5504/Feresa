import { createMemo, For, type JSX, Show } from "solid-js";
import type { GithubKind } from "../protocol/GithubKind";
import type { GithubLabel } from "../protocol/GithubLabel";
import { Skeleton } from "../ui/Skeleton";
import { kindWords } from "./format";
import { GhIcon, type GhIconName } from "./icons";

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
  return <For each={props.labels}>{(label) => <Label label={label} />}</For>;
}

export function GhButton(props: {
  kind?: "primary" | "ghost";
  icon?: GhIconName;
  disabled?: boolean;
  title?: string;
  /** Whether what it folds out is shown. */
  expanded?: boolean;
  onClick(): void;
  children: JSX.Element;
}) {
  return (
    <button
      type="button"
      class={props.kind === undefined ? "gh-pill" : `gh-pill gh-${props.kind}`}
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
  return (
    <button
      ref={props.ref as (button: HTMLButtonElement) => void}
      type="button"
      class={props.class === undefined ? "gh-icon-button" : `gh-icon-button ${props.class}`}
      aria-label={props.label}
      title={props.title ?? props.label}
      aria-haspopup={props.open === undefined ? undefined : "menu"}
      aria-expanded={props.open}
      disabled={props.disabled}
      onClick={(event) => props.onClick(event)}
    >
      <GhIcon name={props.icon} />
    </button>
  );
}

export function Crumb(props: { kind: GithubKind; project: string; onBack(): void }) {
  return (
    <div class="gh-crumb">
      <button type="button" class="gh-back" onClick={() => props.onBack()}>
        <GhIcon name="back" />
        {kindWords[props.kind].many}
      </button>
      <span aria-hidden="true">·</span>
      <span>{props.project}</span>
    </div>
  );
}

/** A list whose rows stay the same elements, by `key`, when what they show changes: the focus in one survives a fresh answer. */
export function Each<T>(props: { of: T[]; key(item: T): string; children(item: () => T): JSX.Element }) {
  const byKey = createMemo(() => {
    const all = new Map<string, T>();
    for (const item of props.of) {
      let key = props.key(item);
      while (all.has(key)) key += "+";
      all.set(key, item);
    }
    return all;
  });
  return <For each={[...byKey().keys()]}>{(key) => <Show when={byKey().get(key)}>{(item) => props.children(item as () => T)}</Show>}</For>;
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
    <div class="gh-problem" role="alert">
      <span>{props.message}</span>
      <GhButton onClick={() => props.onRetry()}>Retry</GhButton>
    </div>
  );
}
