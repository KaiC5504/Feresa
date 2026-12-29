import { children, type JSX, Show } from "solid-js";
import { Constellation } from "../ui/Constellation";
import { Skeleton } from "../ui/Skeleton";
import "./flows.css";

/** What the island shows when there is nothing to chat in yet: one line, a few words, one way on. */
export function EmptyState(props: { title: string; text?: string; children?: JSX.Element }) {
  const actions = children(() => props.children);
  return (
    <div class="empty ui-center">
      <div class="empty-box ui-stack">
        <Constellation
          class="empty-sky"
          width={150}
          height={56}
          points={[[14, 36], [44, 14], [80, 30], [112, 12], [136, 40]]}
          links={[[0, 1], [1, 2], [2, 3], [3, 4]]}
        />
        <h2 class="empty-title">{props.title}</h2>
        <Show when={props.text}>
          <p class="empty-text">{props.text}</p>
        </Show>
        <Show when={actions()}>
          <div class="empty-actions ui-stack">{actions()}</div>
        </Show>
      </div>
    </div>
  );
}

export function LoadingState() {
  return (
    <div class="empty ui-center" aria-busy="true">
      <div class="empty-box empty-loading ui-stack">
        <Skeleton width="45%" height="20px" />
        <Skeleton />
        <Skeleton width="80%" />
      </div>
    </div>
  );
}
