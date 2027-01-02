import { type Accessor, createEffect, createMemo, createSignal, onCleanup, onMount, type Setter, Show } from "solid-js";
import type { Compacted } from "../protocol/Compacted";
import type { Compacting } from "../protocol/Compacting";
import { prefersReducedMotion } from "../shell/panelMotion";
import { COLLAPSE_MS, drawHole, drawMark, FALL_MS, smooth } from "./blackHole";
import "./CompactCard.css";
import { clock } from "./clock";
import { estimate, shortTokens } from "./compacting";
import type { ThreadStore } from "./threadStore";

/** How long the hole takes to come up. */
const COMING_MS = 800;
/** The lines fall slowly, so a picture this often is as smooth and costs a fraction. */
const FRAME_MS = 32;
/** While nobody is there to see it, only the progress goes on. */
const REST_MS = 1000;
const END_MS = FALL_MS + COLLAPSE_MS;
/** How much has fallen in on the still picture, where only the count tells the progress. */
const STILL_SHARE = 0.4;
/** Between the words and the lines. */
const GAP = 24;

/** How the card stood as its compaction ended, `at` on the page's clock. */
type Left = { at: number; elapsed: number; fraction: number; tokens?: number };

/** A finished line that took a live card's place in this view; `left` until it has turned into the line. */
export type Landed = { left?: Left };

/** Kept in the store, so it outlives the row leaving the window. */
export function landedState(
  store: ThreadStore,
  itemId: string,
): [Accessor<Landed | undefined>, Setter<Landed | undefined>] {
  return store.local<Landed | undefined>(itemId, "compactLanded", undefined);
}

export function leave(compacting: Compacting): Left {
  const elapsed = Math.max(0, Date.now() - compacting.started_ms);
  return { at: performance.now(), elapsed, ...estimate(compacting, elapsed) };
}

/** Calls `draw` while `canvas` is in sight; it answers in how many ms it wants the next, or `undefined` for no more. */
function keepDrawn(canvas: HTMLCanvasElement, draw: () => number | undefined) {
  let frame: number | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let inView = true;
  const tick = () => {
    frame = undefined;
    const next = inView ? draw() : undefined;
    if (next !== undefined) timer = setTimeout(wake, next);
  };
  const wake = () => {
    clearTimeout(timer);
    frame ??= requestAnimationFrame(tick);
  };
  let sight: IntersectionObserver | undefined;
  if (canvas.getContext("2d")) {
    sight = new IntersectionObserver((entries) => {
      inView = entries.at(-1)!.isIntersecting;
      if (inView) wake();
    });
    sight.observe(canvas);
  }
  wake();
  onCleanup(() => {
    clearTimeout(timer);
    if (frame !== undefined) cancelAnimationFrame(frame);
    sight?.disconnect();
  });
  return wake;
}

/** The count, "Compacting" and the time, beside the hole. */
function Words(props: { ref: (side: HTMLElement) => void; tokens?: number; elapsed: number; seen?: number }) {
  const count = createMemo(() => (props.tokens === undefined ? undefined : shortTokens(Math.floor(props.tokens))));
  const time = createMemo(() => clock(props.elapsed));
  return (
    <span class="compact-words in-row" aria-hidden="true" style={{ opacity: props.seen }}>
      <Show when={count()}>{(text) => <span class="compact-count">{text()}</span>}</Show>
      <span class="compact-side in-stack" ref={props.ref}>
        <span>Compacting</span>
        <span class="compact-time">{time()}</span>
      </span>
    </span>
  );
}

const endOf = (side: HTMLElement) => side.offsetLeft + side.offsetWidth + GAP;

/** A compaction under way, where its finished line will land: the count falls as the chat's lines fall into the hole. */
export function CompactCard(props: { compacting: Compacting; present: () => boolean }) {
  let canvas!: HTMLCanvasElement;
  let side!: HTMLElement;
  const since = () => Math.max(0, Date.now() - props.compacting.started_ms);
  const [elapsed, setElapsed] = createSignal(since());
  const progress = createMemo(() => estimate(props.compacting, elapsed()));

  onMount(() => {
    const still = prefersReducedMotion();
    const wake = keepDrawn(canvas, () => {
      const now = setElapsed(since());
      drawHole(canvas, {
        left: endOf(side),
        seconds: still ? 0 : now / 1000,
        share: still ? STILL_SHARE : progress().fraction,
        came: still ? 1 : now / COMING_MS,
        end: 0,
      });
      return props.present() ? FRAME_MS : REST_MS;
    });
    createEffect(() => {
      if (props.present()) wake();
    });
  });

  return (
    <div class="compact in-row compact-live">
      {/* The count and time change all the time; a live region of them would never stop talking. */}
      <span class="sr-only" role="status">
        Compacting the conversation
      </span>
      <canvas class="compact-sky" ref={canvas} aria-hidden="true" />
      <Words ref={(el) => (side = el)} tokens={progress().tokens} elapsed={elapsed()} />
    </div>
  );
}

/** The end of the live card, over the line it turns into: `onShare` is told how much of that line is to be seen. */
function Ending(props: { left: Left; compacted: Compacted; onShare: (seen: number) => void; onSettled: () => void }) {
  let canvas!: HTMLCanvasElement;
  let side!: HTMLElement;
  const [fallen, setFallen] = createSignal(0);
  const [seen, setSeen] = createSignal(1);
  const tokens = () => {
    const from = props.left.tokens;
    return from === undefined ? undefined : from + (props.compacted.after - from) * fallen();
  };
  onMount(() => {
    const left = props.left;
    keepDrawn(canvas, () => {
      const since = performance.now() - left.at;
      if (since >= END_MS) {
        props.onSettled();
        return undefined;
      }
      const end = Math.max(0, (since - FALL_MS) / COLLAPSE_MS);
      setFallen(smooth(since / FALL_MS));
      setSeen(1 - smooth(end / 0.4));
      props.onShare(smooth((end - 0.58) / 0.4));
      drawHole(canvas, {
        left: endOf(side),
        seconds: (left.elapsed + since) / 1000,
        share: left.fraction + (1 - left.fraction) * fallen(),
        came: (left.elapsed + since) / COMING_MS,
        end,
      });
      return 0;
    });
  });
  return (
    <span class="compact-ending in-row" aria-hidden="true">
      <canvas class="compact-sky" ref={canvas} />
      <Words ref={(el) => (side = el)} tokens={tokens()} elapsed={props.compacted.duration_ms ?? props.left.elapsed} seen={seen()} />
    </span>
  );
}

function Mark() {
  let canvas!: HTMLCanvasElement;
  onMount(() => {
    drawMark(canvas);
    // The window's zoom and another monitor change how many pixels it has.
    const size = new ResizeObserver(() => drawMark(canvas));
    size.observe(canvas, { box: "device-pixel-content-box" });
    onCleanup(() => size.disconnect());
  });
  return (
    <span class="compact-mark" aria-hidden="true">
      <canvas ref={canvas} />
    </span>
  );
}

/**
 * "Compacted 522k → 35k tokens · 14s". `landed` when it replaced a live card in this view: then it keeps the
 * card's height, and the card's hole collapses into the line's mark first. `onSettled` is told once it has, so
 * that is not played again.
 */
export function CompactLine(props: { compacted: Compacted; landed?: Landed; onSettled?: () => void }) {
  const ending = createMemo(() => {
    const left = props.landed?.left;
    return left !== undefined && performance.now() - left.at < END_MS && !prefersReducedMotion() ? left : undefined;
  });
  const [share, setShare] = createSignal(0);
  return (
    <div class="compact" classList={{ "compact-landed": props.landed !== undefined }}>
      <p class="in-row compact-done" style={{ opacity: ending() && share() }}>
        <Mark />
        <span>
          Compacted <b>{shortTokens(props.compacted.before)}</b> → <b>{shortTokens(props.compacted.after)}</b> tokens
          <Show when={props.compacted.duration_ms}>{(ms) => ` · ${clock(ms())}`}</Show>
        </span>
      </p>
      <Show when={ending()}>
        {(left) => (
          <Ending left={left()} compacted={props.compacted} onShare={setShare} onSettled={() => props.onSettled?.()} />
        )}
      </Show>
    </div>
  );
}
