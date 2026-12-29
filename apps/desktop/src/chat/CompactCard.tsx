import {
  type Accessor,
  createComputed,
  createEffect,
  createMemo,
  createSignal,
  on,
  onCleanup,
  type Setter,
  Show,
} from "solid-js";
import type { Compacted } from "../protocol/Compacted";
import type { Compacting } from "../protocol/Compacting";
import "./CompactCard.css";
import { clock } from "./clock";
import { estimate, shortTokens } from "./compacting";
import { ChatIcon } from "./icons";
import type { ThreadStore } from "./threadStore";

/** How long the finished figure takes to reach the real one from the count the card last showed. */
const EASE_UP_MS = 200;
const EASE_DOWN_MS = 300;

/** A finished line that took a live card's place in this view, with the count the card last showed. */
export type Landed = { shown?: number };

/** Kept in the store, so it outlives the row leaving the window. */
export function landedState(
  store: ThreadStore,
  itemId: string,
): [Accessor<Landed | undefined>, Setter<Landed | undefined>] {
  return store.local<Landed | undefined>(itemId, "compactLanded", undefined);
}

/** A compaction under way, where its finished line will land: the count falls and the bar fills as it runs. */
export function CompactCard(props: { compacting: Compacting; onShown?: (tokens: number) => void }) {
  const [now, setNow] = createSignal(Date.now());
  let frame = requestAnimationFrame(function tick() {
    setNow(Date.now());
    frame = requestAnimationFrame(tick);
  });
  onCleanup(() => cancelAnimationFrame(frame));

  const elapsed = () => Math.max(0, now() - props.compacting.started_ms);
  const progress = createMemo(() => estimate(props.compacting, elapsed()));
  const count = createMemo(() => {
    const tokens = progress().tokens;
    return tokens === undefined ? undefined : shortTokens(Math.floor(tokens));
  });
  createComputed(() => {
    const tokens = progress().tokens;
    if (tokens !== undefined) props.onShown?.(Math.floor(tokens));
  });
  const time = createMemo(() => clock(elapsed()));

  return (
    <div class="compact in-row compact-live">
      {/* The count and time change every frame; a live region of them would never stop talking. */}
      <span class="sr-only" role="status">
        Compacting the conversation
      </span>
      <Show when={count()}>
        {(text) => (
          <span class="compact-count" aria-hidden="true">
            {text()}
          </span>
        )}
      </Show>
      <span class="compact-side in-stack" aria-hidden="true">
        <span>Compacting</span>
        <span class="compact-time">{time()}</span>
      </span>
      <span class="compact-bar" aria-hidden="true">
        <i style={{ width: `${progress().fraction * 100}%` }} />
      </span>
    </div>
  );
}

/**
 * "Compacted 522k → 35k tokens · 14s". `landed` when it replaced a live card in this view: then it keeps the
 * card's height, and the figure eases from the count the card last showed to the real end instead of jumping.
 * `onSettled` is told once it has, so the ease is not played again.
 */
export function CompactLine(props: { compacted: Compacted; landed?: Landed; onSettled?: () => void }) {
  const [after, setAfter] = createSignal(props.compacted.after);
  createEffect(
    on(
      () => props.landed?.shown,
      (shown) => {
        const target = props.compacted.after;
        if (shown === undefined || shown === target) return;
        const duration = shown < target ? EASE_UP_MS : EASE_DOWN_MS;
        setAfter(shown);
        const start = performance.now();
        let frame = requestAnimationFrame(function step() {
          const t = Math.min(1, (performance.now() - start) / duration);
          setAfter(shown + (target - shown) * (1 - (1 - t) ** 3));
          if (t < 1) frame = requestAnimationFrame(step);
          else props.onSettled?.();
        });
        onCleanup(() => cancelAnimationFrame(frame));
      },
    ),
  );
  return (
    <p class="compact in-row compact-done" classList={{ "compact-landed": props.landed !== undefined }}>
      <ChatIcon name="fold" />
      <span>
        Compacted <b>{shortTokens(props.compacted.before)}</b> → <b>{shortTokens(Math.floor(after()))}</b> tokens
        <Show when={props.compacted.duration_ms}>{(ms) => ` · ${clock(ms())}`}</Show>
      </span>
    </p>
  );
}
