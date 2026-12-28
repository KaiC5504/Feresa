import { createMemo, For, type JSX, Show } from "solid-js";
import type { GithubKind } from "../protocol/GithubKind";
import type { GithubLabel } from "../protocol/GithubLabel";
import { Skeleton } from "../ui/Skeleton";
import { kindWords } from "./format";
import { GhIcon } from "./icons";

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
      <button type="button" class="gh-pill" onClick={() => props.onRetry()}>
        Retry
      </button>
    </div>
  );
}
